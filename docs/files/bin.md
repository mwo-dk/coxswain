[← README](../../README.md) · [Docs index](../README.md) · [Files](README.md)

# The bin

The system's bin (the trash, the Recycle Bin) opens as a panel in both apps. Each file is listed
where it came from: its name, the folder it was deleted from, and when it was deleted. From
there you put files back where they were, delete them for good, or empty the whole bin. The
preview, **F3**, **F5** (copy out) and Find work on the files in it as on any other.

- [How to reach it](#how-to-reach-it)
- [What you see](#what-you-see)
- [Restore, delete for good, empty](#restore-delete-for-good-empty)
- [Which bin, on each system](#which-bin-on-each-system)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

![The desktop app: the sidebar's Bin row, 5 items · 89.4 KB, highlighted; the left pane is the bin, each name followed by the folder it came from (budget 2025.ods /home/demo/Documents) and a Deleted column (2d, 23h); above it the badge 5 items · 89.4 KB and three icon buttons: restore, delete for good, empty](../screenshots/gui-bin.png)
*The bin in the desktop app, opened from the sidebar. The status line's hint names the action menu.*

## How to reach it

| Where | Desktop app | Terminal app |
|---|---|---|
| The sidebar | The *Bin* row, under *Clouds* (and FreeBSD's *Jails*), above the favourites, with what is in it (*3 items · 1.2 MB*). A click opens it in the active tab; a right-click or its **⋯** offers *The bin* and, when it holds something, *Empty the bin* | No sidebar |
| The go-to list | – | **Alt+F1** (left panel) or **Alt+F2** (right panel): *Bin: 3 items · 1.2 MB*, under *Type a path…*, the drives and the clouds |
| The command list | **F9** → *The bin* | **F9** → *The bin* |
| A path | `~/@bin` in the path bar (**Ctrl+L**) | `cd ~/@bin` does not work (it is no folder); use the go-to list |

The bin's own actions have no default key: they are in the action menu (**Shift+F10**, or a
right-click on a row when Settings → Behaviour → Right-click opens the menu), in **F9**, and,
in the desktop app, as buttons above the panel. In the bin, **F8** and **Shift+F8** (Delete,
Delete permanently) delete for good; the terminal app's key line calls **F8** *Erase* there.
Give them keys under `[keys]` as `bin`, `bin_restore`, `bin_delete` and `bin_empty`
([Changing keys](../customise/keys.md)).

![The terminal app in Classic blue: the left panel is the bin, titled Bin [5 items · 106 KB · Shift+F10: restore, delete for good]; each name is followed by ← and the folder it came from, the time column is when it was deleted, and F8 on the key line reads Erase](../screenshots/tui-bin.png)
*The bin in the terminal app, opened with Alt+F1 → Bin.*

## What you see

| Part | Desktop app | Terminal app |
|---|---|---|
| The title | The tab is called *Bin*; the badge above the panel says what it holds (*3 items · 1.2 MB*), then three icon buttons, *Restore from the bin* (not on a Mac), *Delete from the bin for good* and *Empty the bin*: hover one for its name | The panel's title: *Bin [3 items · 1.2 MB · Shift+F10: restore, delete for good]* |
| Each row | The name it had, then the folder it came from, dimmed; hover it for *Deleted from …* | The name, then `← /the/folder/it/came/from` |
| The date | The date column is called *Deleted* and shows when it was deleted; sort by it with **Ctrl+F5** | The time column shows when it was deleted |
| `..` | Back to your home folder | The same |

A folder in the bin opens with **Enter** like any folder; on the BSDs, illumos and Linux its `..` leads back to the bin (on Windows and macOS to the bin's own folder on disk). The
newest deletion is at the top. Hidden files (a name starting with `.`) follow **Alt+.** as
anywhere. A name that is not UTF-8 (a file with a Latin-1 name, put in the bin by another
program) is listed too, shown with `�` for the bytes it cannot show, and is restored (under a
free name too, keeping its bytes), deleted for good and emptied like any other.

The sidebar's row and an open bin follow what goes in and out: on Linux, the BSDs and illumos
the bin's folders are watched; on Windows and macOS the row is read again every 30 seconds
while the window is in view, and whenever it comes back to the front.

**Find** (**Ctrl+F** in the desktop app, **Alt+F7** in the terminal app) limited to the folder
(*In Bin*) looks for names in the bin; each hit says the folder it came from. Find everywhere
does not look in the bin: its files are not indexed.

## Restore, delete for good, empty

All three ask first, naming how many items and their size, and say that it cannot be undone.
**Ctrl+Z** does not take them back.

| Action | Does |
|---|---|
| *Restore from the bin* | Puts the marked items (or the one under the cursor) back where they were; on the BSDs, illumos and Linux the folder is made again if it is gone. When another file has the place now, nothing is overwritten: Coxswain asks *Restore under a free name*, which puts it beside that file as `name (2)`; Esc leaves it in the bin. On Windows, a name taken in the instant before the move gives the item a name of Windows' own, `name (2)`, which Coxswain names and counts as not restored ([below](#what-if-a-file-of-that-name-is-there-again)). A file that came into your home's bin from another disk goes back across, copied and then removed from the bin, as **F6** moves between disks |
| *Delete from the bin for good* | Deletes the marked items, folders with all in them. Also **F8** and **Shift+F8** in the bin |
| *Empty the bin* | Deletes everything in the bin for good: what it held when it started. On the BSDs, illumos and Linux a file put in the bin while it empties (from the other app, a browser, the desktop) stays there. Also from the sidebar row's menu, from anywhere |

The status line then says *Restored 3 items*, *Deleted 2 items for good* or *The bin is empty*.
What could not be done (a file in use, no permission) is listed in a dialog with its name.

On the BSDs, illumos and Linux each of the three acts only on the bins its question counted: a
network share that did not answer when you were asked is not emptied when it answers a moment later
(the question names it), and a bin counted then that does not answer now, or is gone, is named
in that dialog and left as it is ([below](#why-is-a-network-shares-bin-not-listed)).

In the bin nothing is moved, renamed or made: **F6**, **Shift+F6** and **F7** say *Nothing is
moved, renamed or made in the bin: restore it, or copy it out*. **F5** copies files out of it. Nothing goes in: **F5**, **F6**, *Extract*, *Pack* or a drop onto the bin's panel say the same, and nothing is made. To put files in the bin, delete them with **F8**.

## Which bin, on each system

| System | Which bin | What works |
|---|---|---|
| FreeBSD, the other BSDs, illumos, Linux | The freedesktop.org bin: the one in your home (`~/.local/share/Trash`, or `$XDG_DATA_HOME/Trash`) and each disk's own (`.Trash/<uid>` or `.Trash-<uid>` at the disk's top) | Everything. In Termux only the home bin; on illumos the home bin and those at mounted disks' tops |
| Linux, the Flatpak | The app's own bin only, not the system's | Everything, on what is in that bin; the notice *In the Flatpak, Coxswain sees only its own bin…* says so once. Files you delete in the Flatpak go to the system's bin, which the Flatpak cannot list |
| macOS | `~/.Trash` | Listing it needs Full Disk Access (System Settings → Privacy & Security → Full Disk Access → Coxswain). Without it the row says *in Finder* and opens the bin in Finder. There is no restore: macOS gives apps no way to put a file back (use *Put Back* in Finder). **F8** hands Finder up to 200 items at a time; when it refuses one, the rest still go and the refused one is named; when it does not answer in time, nothing more is sent, and each file not in the Trash by then is named (Finder may still move some of those it already has), and **Esc** (terminal app) or *Stop* ends the wait; what Finder already has in hand (up to 200 items) may still go to the Trash after that, and is not in the count. Delete for good works; *Empty the bin* asks Finder, so macOS asks once whether Coxswain may control Finder; Finder empties the bin of every disk, not only `~/.Trash`, and the question says so. A notice says this once |
| Windows | The Recycle Bin of every drive | Everything. On a drive or share with no Recycle Bin (a network share, a USB stick, a read-only drive) **F8** asks *No bin on this disk: delete … for good?* first, as on the other systems, and undo of a copy there says it cannot go to the bin. What the Recycle Bin still cannot take (one larger than the bin holds) stays where it is: **F8** says it could not go to the bin, and nothing is deleted for good |

On a disk only real folders count as a bin: a `.Trash-1000` that is a link, or whose `files` or `info` is one (to your home, say), is left out, so emptying can never reach through it. The bin in your home may be [a link of your own](#can-i-keep-the-bin-on-another-disk).

On FreeBSD, the other BSDs, illumos and Linux a disk's bin is listed, restored from and emptied
only when no other user of the machine can have made it or can change it: the same checks
**F8** makes before it puts files there ([Delete](delete.md#why-did-f8-on-a-shared-disk-put-my-files-in-the-home-bin)).
A bin that fails them is left out, and when it holds items, a notice names it once
([Why is a disk's bin left out?](#why-is-a-disks-bin-left-out)). An item whose recorded place
leads out of its disk (through `..`, a whole path elsewhere, or a folder on the way that is a
link or another disk) is listed and goes with *Empty the bin*, but is never restored there. A restore
goes from the disk's top folder by folder, holding each one open and making a missing one
inside the one it holds, so a folder another user swaps for a link meanwhile cannot lead it,
or the folders it makes, anywhere else. A folder on the way must be yours or the system's,
and others may write it only when it has the sticky bit. Its group may write it (`775`) only
when that group is your own: your primary group, named as you are, with no other member (the
group most Linux systems and FreeBSD give each user). An ACL beyond its mode refuses it too (on
Linux on a folder its group may write; on FreeBSD, NetBSD and illumos on any folder). A restore through a folder of someone
else's, or one a shared group such as `users` may write, is refused
([Why does a restore say other users can change a folder?](#why-does-a-restore-say-other-users-can-change-a-folder)).
Folders it makes are writable by you alone. When the disk refuses to move the item into place
although it is the same disk (overlayfs, a bind mount, project quotas), the restore copies it
there instead (a folder with all in it, links as links), and takes it out of the bin only once
the copy is whole and written to the disk; a copy that fails leaves nothing at the place and the
item in the bin. The copy is yours, without the set-user or set-group bit of a file. A folder
inside the item that is someone else's, or that others may change, is not copied: the dialog says
*The disk would not move it into place, and other users can change the folder … in it: not put
back*; copy it out with **F5**, or `chmod go-w` that folder in the bin and restore again.

## Settings and config.toml

No Settings item. The keys are `bin`, `bin_restore`, `bin_delete` and `bin_empty` under
`[keys]`, none by default. Whether **Delete** asks first (`confirm_delete`) does not apply here:
the bin always asks.

## Questions

#### How do I get a deleted file back?

Open the bin (desktop app: the *Bin* row in the sidebar; terminal app: **Alt+F1**, then *Bin*),
put the cursor on the file or mark several with **Insert**, press **Shift+F10** and pick
*Restore from the bin* (desktop app: the button above the panel too). Enter confirms. The file
goes back to the folder it came from; the status line says *Restored 1 item*.

#### What if a file of that name is there again?

Nothing is overwritten. After the others are restored, a second question says *Another file has
the place of report.pdf now. Restore it beside that one, under a free name such as “name (2)”?*
Enter restores it as `report (2).pdf` next to the other; Esc leaves it in the bin.

On Windows another program can take the name in the instant between that check and the move.
Windows then gives the item a new name itself, and nothing is overwritten. Coxswain says so: the
status line names the file with *something else is there now, so nothing was overwritten →
report (2).pdf*. That item counts as not restored, though it has left the bin; find it under the
new name in its folder. Undo (**Ctrl+Z**) after **F8** says the same.

#### Why can I not restore on a Mac?

macOS keeps where a file came from in a form apps cannot use, and gives them no way to put a
file back. With Full Disk Access Coxswain lists the bin and deletes for good; to restore, use
*Put Back* in Finder, or copy the file out with **F5**. The original folder is not shown on a
Mac for the same reason.

#### The Bin row says "in Finder" on my Mac.

Coxswain may not read `~/.Trash` without Full Disk Access. Give it in System Settings → Privacy
& Security → Full Disk Access, then restart Coxswain; until then a click opens the bin in Finder.

#### Does undo bring back what I deleted for good from the bin?

No. *Delete from the bin for good* and *Empty the bin* remove the files as `rm` would; the
question says so first. Only backups or recovery tools can help then.

#### Why does the bin not show what I deleted in the Flatpak?

In the Flatpak, Delete sends files to the system's bin through the desktop, which the Flatpak
cannot list; Coxswain shows the Flatpak's own bin instead, which is usually empty. Open the
system's bin in your file manager, or install Coxswain another way ([Install](../../README.md#install)).

#### A USB stick's deleted files are not listed.

Each disk keeps its own bin at its top, the folder it is mounted at (`.Trash-1000` on a stick).
It is listed while the disk is mounted. The kernel's own file systems (`/proc`, `/sys`, cgroups)
and an automounter's folders are never looked at: no bin can be made there, and a look would
mount what the automounter serves. A file deleted there goes to the home bin. On FreeBSD, the other BSDs and Linux, files deleted on
a disk without a bin of yours went to the bin in your home folder, so look there; elsewhere they were deleted for good
(see [Delete](delete.md#why-did-f8-on-a-shared-disk-put-my-files-in-the-home-bin)).

An item whose note in the bin's `info` folder is not a plain file (a pipe, a link to a device)
or is larger than 64 KB is not listed either: such a note is no bin's, and reading it would
make the listing wait or fill memory. The item stays in the disk's `files` folder.

#### Why is a disk's bin left out?

Another user of the machine could have made a `.Trash-1000` on a shared disk, filled it with
items of their choosing, and named the places they would be restored to. So a disk's bin counts
only when the disk's top folder is yours or the system's (others may write in it only when it has
the sticky bit, as `/tmp` has, and its group only when that group is your own), a shared `.Trash` there has the sticky bit and belongs to the
system or the top's owner, and your `.Trash-1000` (or `.Trash/1000`) and its `files` and `info`
are real folders of yours that no one else may write (your own group may: a bin made under
`umask 002`, which **F8**'s next put there closes to you alone). When one is left out and holds items, the
notice *The bin … is not yours alone* names it once (terminal app: the status line; desktop
app: *Settings → What's new*). Check who owns it with `ls -ld`; when it is yours and only its
mode is wrong, `chmod 700` it and its `files` and `info`, and the notice goes at the next look.
A disk mounted so that everyone may write its top (NTFS or FAT mounted without `dmask=022` or
`umask=022`), or one that shows another owner (sshfs without `idmap=user`), has no bin Coxswain
uses: mount it with those options, and its bin is listed again.

#### Why is a network share's bin not listed?

Its server did not answer in time. On FreeBSD, the other BSDs, illumos and Linux the bins on disks that
answer from another machine (NFS, SMB, and FUSE disks such as sshfs or rclone) are looked at
on a thread of their own, for at most 2 seconds; a share whose server is gone would otherwise
hang the listing, and with it the terminal app. One that has not answered by then is left out,
and the notice *The disk … did not answer in time* names it (terminal app: the status line;
desktop app: *Settings → What's new*), once each time it stops answering; the question before
a restore, delete for good or Empty names it too. Nothing in it is deleted or changed. That look goes on
by itself and no other is started on that share until it ends, so later listings do not wait
again; once the server answers, the next listing shows the share's bin again. **F8** on a file
of that share meanwhile leaves it where it is and says so
([Delete](delete.md#why-does-f8-say-that-the-disk-did-not-answer)). A share that answers, only slowly, is listed with
what its last look found while the next one runs; **Ctrl+Z** after a delete there asks it again when
that look did not see the bin the file went to. The bin in your home is left out the same way when
it is on such a share. A disk mounted inside a share is looked at
the same way, as it is reached through it. A disk that lies under a folder another disk was
mounted over later is out of sight, and so is its bin.

Restore, delete for good and Empty act on the bins their question counted, so Empty never
deletes from a share that came back after you were asked, and an undo puts back only out of
the bins it could lock when it began; an item in a share's bin that did not answer then
stays in the bin, the undo says the disk did not answer, and **Ctrl+Z** tries it again later
(for a sync whose folder set aside is in that bin, the whole undo waits). An undo may wait up to 20
seconds for a slow share; **Esc** (desktop app: *Stop*) ends the wait, nothing is put back, and
**Ctrl+Z** tries again.

An NFS share answers some looks from its cache for a while after its server goes. The look
reads one note in each of its bins, which NFS asks the server for, so a share that is gone is
mostly caught there; one that goes between that look and the listing (or a restore or Empty on
it) makes that one wait for the server, as any other program would.

#### Can I keep the bin on another disk?

Yes, on FreeBSD, the other BSDs, illumos and Linux: make `~/.local/share/Trash` a link to a folder
of your own (on illumos one on the disk your home is on, as only a rename goes into the bin there).
Its `info` alone may be such a link too. **F8**, the bin's list, restore, **Ctrl+Z** and *Empty the
bin* all follow it. The folder must be yours, no other user may be able to change it, any folder on
the way to it or a link between them, and it may not lie in another disk's own bin (`.Trash-1000`).
Through a link that does not pass, nothing is listed or emptied, and **F8** moves nothing there: it
names the link and says so ([Delete](delete.md#why-does-f8-say-that-the-bin-does-not-follow-a-link)).
A notice says the same once when the bin is looked at (terminal app: the status line; desktop app:
*Settings → What's new*), so files deleted before through a link that is not followed are not lost
without a word: they are where the link leads, and listed again when the link is put right.
**Ctrl+Z** of such a delete says the same and stays in the history until then.

`files` alone is never followed: *Empty the bin* could reach through it to a file you saved in the
folder it leads to. For the same reason *Empty the bin*, when the whole bin is a link, deletes only
what the bin lists, and leaves a file in its `files` that has no note in `info`.

#### Why does a restore say the place lies outside its disk?

A disk's bin records each item's place relative to the disk's top. One that leads out of the
disk, through `..`, as a whole path elsewhere, or through a folder on the way that is now a link
or another disk, was not written by a put on that disk, or no longer leads where it did.
Coxswain does not put it back there, and the dialog of what could not be done says *The place
it was deleted from lies outside its disk: not put back*. Copy it out with **F5**, or delete it.

#### Why does a restore say other users can change a folder?

A folder on the way to the place that is someone else's, or that others may write without the
sticky bit, could be swapped for a link while the file moves, so the restore stops there and the
dialog of what could not be done says *Other users can change the folder … on the way: not put
back*, naming the folder. A folder its group may write (`775`) passes only when that group is
your own (named as you are, your primary group, no other member); a shared group such as `users`
does not. (**F8** offers to close such a folder of yours for you: [Delete](delete.md#why-does-f8-say-other-users-can-change-a-folder).) Run as root, a restore also passes a user's folder that only that user may write
(their home, a checkout of theirs: no sticky bit, no group or others writing) when the folder it
is in is closed to others too, but never a second user's folder below it. `chmod g-w,o-w` on
that folder lets the restore through, or copy the item out with **F5**. A folder with an ACL
beyond its mode is refused the same way: `getfacl` shows it, `setfacl -b` takes it away.
**F8** walks the same way before it puts a file in a disk's bin and leaves the file where it is
when a restore could not pass ([Delete](delete.md#why-does-f8-say-other-users-can-change-a-folder)),
so only an item put there by another program or an older Coxswain, or a folder changed since,
meets this. When a file stands where
a folder on the way should be, the dialog says *… on the way is a file, not a folder: not put
back*: move that file aside and restore again.

#### The bin opens a folder called @bin instead.

`~/@bin` is the bin only while no real folder of that name is in your home. When another
program made one, the *Bin* row, **F9** → *The bin* and `~/@bin` open that folder, and a notice
says once *A real folder named @bin in your home (…) hides the bin*. Rename or move that folder
and the bin is back. Coxswain itself never makes it: nothing is copied, moved or made into the
bin, also when your home is reached through a link to it (`/home` a link to `/usr/home`, say).

#### What if the desktop's own trash works on the bin at the same time?

Two Coxswains (the terminal app and the desktop app) take turns: while one restores, deletes
for good or empties, the other says *Another Coxswain is working in the bin* and does nothing. Other programs (the
desktop's file manager, `gio trash`, `trash-cli`) take no turn of ours, as the freedesktop.org
bin has no lock. So on the BSDs, illumos, Linux and Termux Coxswain looks at each item again
just before each removal: the file and its info file must still be the ones listed (the same inode
and change time). One that another program took away meanwhile counts as done; another file put
under its name meanwhile stays in the bin, listed, and the dialog names it *Not in the bin*.
A restore checks once more after it has linked the file back at its place: when that turns out to
be such another file, it stays in the bin, named *Not in the bin* the same way, and its second name
at the place is taken away again, but only while that name is still the same file as the one in the
bin: a file saved at the place since stays. On a disk without hard links (Termux, FAT) the restore
makes an empty file at the place and moves the item over it; it looks at the item just before that
move instead, and when it is such another file, it stays in the bin and the empty file is taken
away again.
What is left is the instant between that last look and the removal itself, a few microseconds,
and, for *Empty the bin*, the time it takes to list the bin before it looks at the first item
(longer in a bin of thousands); no program can close these alone: emptying or deleting from the
bin in two programs at once is not guarded.

#### Can Find search inside the files in the bin?

Only by name, with Find limited to the bin (*In Bin*). Their text is not read, and Find
everywhere leaves the bin out.

---
[← Previous: Undo (Ctrl+Z)](undo.md) · [Next: Clipboard →](clipboard.md)
