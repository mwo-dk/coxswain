[← README](../../README.md) · [Docs index](../README.md) · [Files](README.md)

# Delete: trash (F8) or for good (Shift+F8)

**F8** moves the marked files, or the one under the cursor, to the system's trash, from where
you can restore them. **Shift+F8** deletes them for good. Both ask first, unless you turn the
question off.

![The Delete dialog: Move "old-draft.docx" to the bin?, the buttons Move to bin and Cancel, and the line Enter Move to bin · Esc Cancel](../screenshots/files-delete.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Mark the files, or put the cursor on one.
2. Press the key:

| Key | Does | Asks |
|---|---|---|
| **F8**, **Delete** | Moves to the trash: Coxswain's own on illumos, the desktop's trash on Linux, Coxswain's own in Termux, the Trash on macOS, the Recycle Bin on Windows | *Move "report.pdf" to the bin?* |
| **F8** on illumos, on another ZFS dataset than your home folder's | Deletes for good: Coxswain's own trash takes only files it can rename into `~/.local/share/Trash` | *No bin on this disk: delete "photo.jpg" for good?* |
| **F8** on Windows, on a drive or share with no Recycle Bin (a network share, a USB stick) | Deletes for good: Windows has no bin there | *No bin on this disk: delete "photo.jpg" for good?* |
| **F8** in Termux, on the phone's storage | Deletes for good: its trash takes only Termux's own files | *No bin on the phone's storage: delete "photo.jpg" for good?* |
| **Shift+F8**, **Shift+Delete** | Deletes for good | *Permanently delete "report.pdf"? This cannot be undone.* |
| either, inside an archive | Takes it out of the archive (there is no trash there) | *Take "a.txt" out of tools.zip? The archive is written anew without it; there is no trash inside an archive.* |

Both apps decide the same way. Where the trash cannot take the files (the three rows above), **F8**
deletes them for good and always asks first, even with *Ask before deleting* off; the button
then reads *Delete*, and the status line says *Deleted …* afterwards.

3. Confirm or cancel:

| | Desktop app | Terminal app |
|---|---|---|
| Confirm | **Enter**, **Y**, or the red *Move to bin* / *Delete* button | **Enter** or **Y** |
| Cancel | **Esc**, **N**, or *Cancel* | **Esc** or **N** |

## What you see

The dialog is titled *Delete*. Under the question, both apps show the key line *Enter Move to
bin · Esc Cancel* (*Enter Delete · Esc Cancel* for **Shift+F8** and inside an archive); **Y**
and **N** work too. While it runs, the status line shows the item it is on, with a progress bar
and **Stop** in the desktop app and `· Esc stops` in the terminal app
([Can I stop a delete?](#can-i-stop-a-delete)). Afterwards the status line says
`Moved 3 items to the bin` or `Deleted 3 items`, the marks are cleared and the panels are read again. When something could
not be deleted, a dialog titled with how many went and how many did not (*2 of 3 moved to the
bin; 1 could not be moved to the bin*, or *2 of 3 deleted; 1 could not be deleted*; for one item
*Could not delete "report.pdf"*) gives the cause in one line and each file with its reason under *Details*
([When something goes wrong](copy.md#when-something-goes-wrong)).

Inside an archive the button reads *Delete* for **F8** too, and the status line says
*Deleted …* afterwards: the files are taken out of the archive, not put in the trash. Copy them
out first (**F5**) if you may want them back. A 7z with locked contents asks for its password
([Passwords](archive-passwords.md)).

**Ctrl+Z** puts back what **F8** moved to the trash, on FreeBSD and the other BSDs, illumos,
Linux, in Termux and on Windows ([Undo](undo.md)). On a Mac and in the Flatpak it cannot: the status line says so,
and you restore from the system's trash. Everywhere but a Mac, [the bin](bin.md) also puts files back (*Restore from the bin*), after a restart too. **Shift+F8** is never undone.

## Settings and config.toml

| Settings | config.toml | Type | Default |
|---|---|---|---|
| *Behaviour → Ask before deleting* | `confirm_delete` | true / false | `true` |

With the question off, both keys act at once, **Shift+F8 included**, and so does taking things
out of an archive. Only **F8** where there is no trash (illumos on another ZFS dataset, Termux on
the phone's storage) still asks. The keys are `delete` and `delete_forever` in `[keys]`.

## In the terminal app

The same keys, questions and trash. The terminal app uses the same trash as the desktop app, so
files it moves there show in your file manager's trash, and in Coxswain's [bin](bin.md).

## Questions

#### Where did `[ Yes: Enter/Y ]` go in the terminal app?

2.0 gave both apps one key line: *Enter Move to bin · Esc Cancel*. **Y** and **N** still
confirm and cancel, as before.

#### Moving to the trash fails on a network share or a USB stick.

Not every file system has a trash the system can use. The error names the file. Use
**Shift+F8** to delete it for good, after checking.

On Windows, Coxswain asks the system whether the folder has a Recycle Bin before it asks you.
A network share and a USB stick have none, so **F8** there asks *No bin on this disk: delete …
for good?*: **Yes** deletes for good, **No** leaves it. A folder redirected to a share (your
Documents on a server, say) has a bin and goes there as usual.

On FreeBSD, the other BSDs and Linux, a disk's bin sits at the folder the disk is mounted at,
where the bin's panel finds it. A disk whose top folder you cannot write (a second disk mounted
by the system, another ZFS dataset), or a folder that is a disk of its own without being
mounted there (a nested btrfs subvolume such as `~/images`), has no bin of its own, and **F8**
moves it to the bin in your home folder instead, file by file as **F6** moves between disks:
each file is copied, checked and only then removed, and a link goes as a link, never followed;
dates, permissions, owner, extended attributes and hard links are kept as a rename keeps them,
as far as the disk and your rights allow
([Move and rename](move-and-rename.md#how-does-a-move-across-disks-work)). The bin
lists it from the start. **Esc** or **Stop**, or a file that cannot be moved, brings back what
went over, so it is either in the bin whole or where it was. A pipe, a socket or a device, and
a folder that holds one, cannot be moved there. **F8** on a pipe, a socket or a device asks
*No bin on this disk: delete … for good?* instead: **Yes** deletes it for good. A folder is not
looked into before that question, so **F8** on one that holds a pipe fails with *cannot go to
the bin from here, so it is left as it is*: use **Shift+F8**. Marked among other files, the others go to the bin and
what cannot be moved stays where it is, named in the error. The same holds for a folder
mounted a second time from your home's disk (a container's or toolbox's bind mount), where a
rename into the bin is refused too. A pane folder that is a link to another disk (`~/big`
leading to `/mnt/big`) counts as that disk: **F8** there moves the file into that disk's bin
at once when it has one, as if you had gone to `/mnt/big`. A link you delete is itself moved,
as a link, never what it points at.

#### Why does F8 say that the disk did not answer?

The file is on a disk that answers from another machine (NFS, SMB, or a FUSE disk such as sshfs
or rclone) whose server did not answer when Coxswain last looked for its bin
([The bin](bin.md#why-is-a-network-shares-bin-not-listed)). Moving the file would wait for that
server, also into the bin in your home folder, so on FreeBSD, the other BSDs, illumos and Linux
**F8** does not start: the failure dialog names the file and the disk, *The disk … did not answer
in time (a network share whose server is gone?): left as it was. Try again once the disk
answers.*, and nothing is moved, copied or deleted. Files on other disks marked with it go to the
bin. The same when your home folder is on such a disk, as its bin is there. (In the Flatpak and in
Termux Coxswain does not look at other disks' bins, so **F8** there waits.) Press **F8** again once the server is back. A server that goes after that look, or while a
file is being moved, is not known yet: that move waits for it, and **Esc** or *Stop* takes effect
when the disk answers or gives an error.

#### Why does F8 say that the bin does not follow a link?

`~/.local/share/Trash`, or the `info` in it, is a link that leads nowhere, into another
disk's own bin, or to a folder that is not yours or that other users can change (it, a folder on the
way to it, or a link between). The bin's list and **Ctrl+Z** do not look there, so **F8** moves
nothing: the failure names the link, and your files stay where they are. So it does when `files` in
it is a link, wherever it leads, as *Empty the bin* could reach files there that you never deleted:
link the whole bin instead. Make the link a folder, or link it
to one that only you can change (`chmod go-w`); such a link is followed
([The bin](bin.md#can-i-keep-the-bin-on-another-disk)).

#### Why did F8 on a shared disk put my files in the home bin?

On FreeBSD, the other BSDs and Linux, **F8** uses a disk's own bin only when no other user of
the machine could lead your files somewhere else through it. The disk's top folder must be
yours or the system's, and others may write in it only when it has the sticky bit (as `/tmp`
has); its group may write it only when that group is your own (your primary group, named as you
are, with no other member). An ACL beyond the mode counts as another user writing, as it may
let one: on Linux on a folder its group may write (the group bits are then the ACL's mask), on
FreeBSD, NetBSD and illumos on any folder (ZFS's NFSv4 ACLs give what they say whatever the
mode), a read-only or inherited entry too; the same for the shared `.Trash`, the bin's own
folders and every folder a restore passes. `getfacl` shows one, `setfacl -b` takes it away. A shared `.Trash` there must have the sticky bit and belong to the system or the top's
owner. Your `.Trash-1000` (or `.Trash/1000`) and its `files` and `info` must be real folders of
yours that no one else may write, but for your own group (a bin made under `umask 002`,
without an ACL that lets another user in). When
any of that is not so, the files go to the bin in your home folder, moved file by file as
above. Coxswain makes a disk's bin readable by you alone, and closes one that others could
read or your group write, as it holds the places your files came from.
The bin's panel lists, restores from and empties a disk's bin only under the same checks
([Bin](bin.md#why-is-a-disks-bin-left-out)).

#### Why does F8 say other users can change a folder?

A disk's bin takes only what it can put back. A restore from it goes from the disk's top folder
by folder and stops at one that someone else could swap for a link
([Bin](bin.md#why-does-a-restore-say-other-users-can-change-a-folder)), so **F8** walks the same
way first. When a folder on the way to the file is someone else's, or others may write it
without the sticky bit (`777`), or a shared group such as `users` may write it, the file stays
where it is and the dialog of what could not be done says *Other users can change the folder …
on the way: not moved to the bin, which could not put it back*, naming the folder. Marked among
other files, the others still go to the bin. The file never goes to the bin in your home
folder instead: the disk's own bin is where it belongs.

When every such folder is yours, the dialog offers the fix: *Close the folder to other users and
move to the bin*, a button in the desktop app and **Enter** in the terminal app (its key line says
*Enter Close the folder to other users and move to the bin · Esc Cancel*). It takes write access
away from other users and the group (`chmod go-w`) on each of those folders, checks the way again
by the same rule, and moves the file to the disk's bin. When one of them cannot be closed, the
ones closed before it get their write access back, and nothing moves. On Linux that holds for a folder of yours
you may not read (`333`) too; on the BSDs such a folder gets no fix: give yourself read access
first (`chmod u+r`). **Ctrl+Z** puts the file back where it
was, but the folder stays closed: give the write access back yourself (`chmod g+w` or `o+w`,
or **Alt+M**) if others need it. A folder that is someone else's (or root's), or that an ACL
keeps open (on FreeBSD and NetBSD; on Linux `go-w` closes the ACL's mask too), gets no fix: the
dialog says why, *The folder belongs to … not to you: only they or root can close it to other
users*, or to change its ACL. Then move the file into a folder of yours first (**F6**), or
delete it for good with **Shift+F8**. Run as root, a user's folder that only that user may write
passes when the folder it is in is closed to others too, as for a restore; a user's `775` folder
or one under a sticky top (a `/tmp` on a disk of its own) does not. Coxswain does not change
another user's folder even then: the dialog says *The folder belongs to …: Coxswain does not
change another user's folder, even run as root*, and the same two ways out stay. In the Flatpak
the desktop's own `gio trash` puts the file, without this check. On illumos **F8** puts only
into the bin in your home folder, from the same disk, so this does not come up.

#### Why does F8 say a folder holds the bin itself?

The bin in your home folder is `~/.local/share/Trash` (or under `$XDG_DATA_HOME`). **F8** on
`~/.local/share`, `~/.local` or a folder above it would move the bin into itself, so the file
list stays as it is and the dialog of what could not be done says *… holds the bin itself, so
it cannot be moved to the bin*. Delete what is inside it instead, or **Shift+F8** to delete it
for good (the bin's items with it).

#### Where do deleted files go on Linux?

To the freedesktop trash your desktop uses (`~/.local/share/Trash`, or a `.Trash-1000` folder at
the top of other disks), the same one your file manager shows, and Coxswain's [bin](bin.md).

#### Where do deleted files go in Termux on Android?

To Coxswain's own trash, `~/.local/share/Trash` in Termux's home. From the phone's storage
(`~/storage/…`) nothing is moved: **F8** asks to delete for good, even with the question turned
off ([Termux](../systems/termux.md#deleting-termuxs-trash)).

#### How do I stop Coxswain asking every time?

Untick *Settings → Behaviour → Ask before deleting*, or put `confirm_delete = false` in
`config.toml`. Be careful: **Shift+F8** then deletes for good without a question.

#### Why does F8 still ask with the question turned off?

The trash cannot take those files (illumos on another ZFS dataset than your home folder's, Termux
on the phone's storage), so **F8** would delete them for good. The question says so: *No bin on
this disk: delete "photo.jpg" for good?* Both apps ask this, whatever *Ask before deleting* says.

#### Why does a delete say on Windows that a folder is being used by another process?

Windows neither deletes, bins, renames nor moves a folder while a program has it as its working
folder (a terminal opened there, say), nor a file held open without sharing it. Coxswain waits
for it for just under a second (**F8**, **Shift+F8**, a rename, a move), which is mostly enough
for its own git reading the folder's state or for a virus scanner. In one job with many items it
waits that long for one of them only. If the error still comes, close the program that uses the
folder and try again. After **Shift+F8** the files in it may be gone already, and only the
folder left.

#### Can I get back a file I deleted with Shift+F8?

Not from Coxswain, and **Ctrl+Z** does not either. It is removed as `rm` would remove it. Only
backups or recovery tools can help.

#### Why is there no trash inside an archive?

The trash holds files that are on disk. A file inside a zip is only an entry in the zip, so
taking it out means writing the zip anew without it. Coxswain asks first, and says so in the
question. When the archive is on a network disk that did not answer as you pressed **F8**, the
question is the one for the bin, and nothing is taken out, also when the disk answers before you
confirm: the failure says *cannot go to the bin from here, so it is left as it is*. Press **F8**
again to take it out.

#### Does deleting a symbolic link delete what it points at?

No. The link itself is removed (or moved to the trash); the file or folder it points at stays.
On Windows the same holds for a link to a folder and a junction, with **Shift+F8** too, and a
move to another drive takes the link along instead of leaving it in both places. A junction
arrives as a junction, which needs no Developer Mode and no administrator; a symbolic link
arrives as a symbolic link, which Windows lets you make only with one of those.

#### Can I stop a delete?

Yes, between items: **Esc** on the progress line in the terminal app, **Stop** (or **Esc** on
it) in the desktop app. The item it is on goes to the trash (or is deleted) as a whole, or,
when it was moving file by file from a disk without a bin, comes back whole; the rest stay, and the status line says `Stopped: 2 of 5 moved to the bin`; **Ctrl+Z** brings back
from the trash the ones that went ([Stopping it](copy.md#stopping-it)).

---
[← Previous: New folder (F7)](new-folder.md) · [Next: Undo (Ctrl+Z) →](undo.md)
