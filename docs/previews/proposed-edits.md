[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Proposed changes

A preview never writes a file itself. When it has something to save (a line you played on a
board, a game review, a value changed in a table), it *proposes* it: a change to the file it
shows, or a new file beside it. Coxswain fetches the new content, keeps it aside, shows you the
difference in [Compare](../files/compare-files.md), and writes only when you choose **Save**.
**Undo** takes a saved change back. Both apps work the same way.

## Contents

- [What a preview may propose](#what-a-preview-may-propose)
- [Save or Discard](#save-or-discard)
- [A file inside an archive](#a-file-inside-an-archive)
- [What Save checks](#what-save-checks)
- [Undo](#undo)
- [When a change is refused](#when-a-change-is-refused)
- [Questions](#questions)

## What a preview may propose

| Change | What it is | Saved as |
|---|---|---|
| A new file | A file beside the one previewed: a saved line, an annotated game, an export | A new file under a free name: when the name is taken, `name (2).ext`, `name (3).ext`, … Nothing is written over (where the disk makes no hard links, as FAT and Windows, Coxswain looks and then renames: a file made at that name in that very instant could be replaced) |
| Added at the end | Bytes added after the file's end | The file written anew, whole |
| A part replaced | A range of the file replaced by new bytes | The file written anew, whole |
| The whole file | The file's whole new content | The file written anew, whole |

A change is at most 64 MiB, or four times the file's size when that is more. Previews made of
[blocks](blocks.md) use this way: Coxswain's own, bragd's games and,
in a build with them, [plugins](../plugins/README.md) whose manifest says they may propose changes
(Settings → Plugins says *May propose changes to files* for such a plugin).

## Save or Discard

When a preview proposes a change, **Compare** opens over the preview, read only:

![the terminal app (Classic blue): Compare over a games preview, a.pgn on the left and the saved line on the right marked (new file), the line Rocket: Save the line played. Save this change? and the key line F2 save · Esc discard](../screenshots/tui-proposed-edit.png)

![the desktop app (Nord): Compare over the preview pane with a proposed change, the Save and Discard buttons in the header and the question bar at the bottom](../screenshots/proposed-edit.png)

- The left side is the file as it is; the right side is the file as it would be, its name
  marked **✎**. A new file is compared with nothing: every line is added, its name marked
  *(new file)*.
- The line above the key line names who proposes it and says what changes:
  *Rocket: Save the line played. Save this change?*
- **n** and **p** go to the next and the previous change, **v** shows the sides side by side or
  one under the other, as in Compare.

| | Terminal app | Desktop app |
|---|---|---|
| Save | **F2** or **Ctrl+S** | **F2**, **Ctrl+S**, or the **Save** button |
| Discard | **Esc** | **Esc**, or the **Discard** button |

Save takes a press of its own: a key held down since before the change was shown does nothing,
nor, in the desktop app, does the second click of a double click on the button that proposed it.
Most terminals send a key held down as presses of it again and again, so in the terminal app
**F2** or **Ctrl+S** within a second and a half of the last, with no other key between, counts as
held, also when that last one saved the change before: the info line says *Let go of the key, then
press it again to save*.

In the terminal app, while a proposed change is still being fetched and the copy of a large file is made, the app keeps drawing, the status line says *Fetching …'s change… Esc: stop*, and **Esc** leaves it at once: nothing is written, and what was copied so far is removed.

Save of a large file takes a while too: the file as it is gets copied for Undo, and the new one is
written. The terminal app does this in the background, and the preview's status line says *Working on
a.pgn… · Esc stops*:

| Key while it saves | What happens |
|---|---|
| **Esc** | Stops it, as long as the new file has not taken the old one's place: the file stays as it was, what was written is removed, the change is gone as after Discard, and the line says *Discarded: nothing changed*. Pressed later than that, the change is saved, and **Ctrl+Z** undoes it |
| Any other key, **F2** and a second **Esc** too | Waits, and goes to the preview when the save has ended, in the order typed. When one of them makes the preview ask something (another change, a link, a line to type, a question of its own), the rest are dropped: they were typed before it was shown, so they cannot answer it |
| **F10** | Waits as well: the preview closes after the save. A second **F10** then leaves Coxswain, and the line says so. A third leaves at once, for a disk that no longer answers: the file is whole, either as it was or as saved |

The desktop app saves in the background too, so its window goes on; there **Esc** does not stop it.

Copying a change from one side to the other, its undo and Compare's own saving are off here: the
change is the preview's, whole or not at all. After Save the status line says *Saved a.pgn* or
*Made line.pgn*, with the key that undoes it; after Discard it says *Discarded: nothing
changed*. Either way the preview hears what you chose and goes on.

While a change waits for Save or Discard, the preview can do nothing else: no second change can
take the place of the one you are reading.

## A file inside an archive

A file shown from inside an archive (a `.zip`, a `.7z`, …) is never changed: a change to it is
refused before anything is fetched. A new file made from it (a line saved from a games file in a
zip) is saved where you say, as saving a game's line always was:

| Where | Terminal app | Desktop app |
|---|---|---|
| Beside the archive (the default) | **F2**, then **b** or **Enter** | *Beside games.zip*, then **Save** |
| Another folder | **F2**, then **f**, type the folder (`~` is your home folder), **Enter** | *Another folder*, type it, then **Save** |
| Inside the archive, next to the file | **F2**, then **i** (only when the archive can be written) | *Inside games.zip* (only then), then **Save** |

**Esc** while it asks goes back to the difference. A file saved beside the archive or in a folder
goes into Undo; one saved inside the archive does not (text only, as the archive's other
changes). A taken name gets the next free one, inside the archive too.

## What Save checks

- **The file is the one the preview read.** Save writes only over the very file the preview
  read when it opened, with the same size and the same time of last change. A file changed
  meanwhile by another program (an editor, a sync) is left as it is now, and the status line
  says *The file changed since the preview read it: nothing saved*. Save looks again right before
  the new file takes the old one's place, so a write made while a large file is being saved is
  kept too ([what is not caught](#what-if-another-program-writes-the-file-while-save-is-at-work)).
  After a Save, the file it wrote is the one the next Save goes over; when the system would not
  describe that file right after writing it (a network share that dropped), Coxswain knows it by
  its content: a file of that name and size with the very content Save wrote.
- **All or nothing.** The new content is kept aside while you read it in `proposed/` in
  Coxswain's cache folder (`~/.cache/coxswain/` on the BSDs, illumos and Linux), on disk and
  readable by you alone, never in your folder. On Save it is written beside your file under a passing name, synced,
  and only then renamed over it, so the file is always either as it was or the new one, whole,
  even if the computer stops part way. A passing name a crash leaves is removed at the next
  start.
- **Permissions stay.** The file written anew has the old file's permissions and group.
- **No link is followed.** A file that is a link, has a second name (a hard link), is not
  yours, is read only, or has set-user or set-group ID bits is refused before anything is
  fetched.
- **Room on the disk.** A change that does not fit on the disk is refused before it is fetched;
  a disk that fills up part way leaves the file as it was.

## Undo

A saved change goes into [Undo](../files/undo.md) like a copy or a move: press **Ctrl+Z** once
the preview is closed, or choose *Undo: change a.pgn* in the command list (**F9**).

- A changed file is written back as it was, through the same checks: only while it is still the
  file Save wrote, unchanged since, up to the moment it is replaced.
- Refused for a reason that can pass (another program has the file open on Windows, its disk was
  taken out), it keeps its copy, and **Ctrl+Z** tries it again
  ([what is tried again](../files/undo.md#what-is-tried-again)).
- A new file goes to the bin, only while it is unchanged since.

The copy of the file as it was is kept in the same `proposed/` folder until Undo can no longer
reach it (it is pushed out of the history, or the app ends).

## When a change is refused

| The status line says | Why |
|---|---|
| *The file changed since the preview read it: nothing saved* | Another program wrote the file while you read the difference, or while Save was writing the new one |
| On Windows, that another process is using the file (Windows' own words) | Another program holds the file open to write: close it there, then make the change again |
| *Not a name a new file may have* | The preview named a folder, `..`, or a name with control characters |
| *No file can be made in this folder* | You may not write in the file's folder |
| *Not enough room on the disk for the change* | The change does not fit, on the file's disk or where it is kept aside |
| *The change is larger than a preview may propose* | Over 64 MiB, or four times the file's size |
| *A link*, *Not yours*, *Read only* | The file cannot be written anew here (above) |
| *A file inside an archive cannot be changed here* | Only a new file can be made from a file inside an archive ([above](#a-file-inside-an-archive)) |

## Questions

#### Can a preview change my file without asking?

No. A preview only proposes a change: Coxswain keeps it aside, shows the difference with Compare
and writes only when you press **F2** or choose **Save**. **Esc** or **Discard** leaves the file
as it was.

#### What if the file changed while I read the difference?

Save is refused and the file stays as it is now. Coxswain saves only over the very file the
preview read, with the same size and time of last change; the status line says so. Open the
preview again to see the file as it is now.

#### What if another program writes the file while Save is at work?

Its write is kept: Save looks at the file once more when the new one is whole and only has to take
its place, and leaves the file as it is when its size, time of last write, permissions,
ACL, extended attributes or owner are not what they were. Undo, and [Find and replace](../files/find-and-replace.md#how-a-file-is-written),
do the same. Not caught:

- a write in the very moment between that last look and the rename. No system offers a rename that
  happens only if the file is unchanged, so this moment can be made short, not closed;
- a write that leaves both the size and the time of last write as they were: the program put the old
  time back, or the disk keeps coarse times (a FAT stick: two seconds) and the file was written just
  before too;
- a program that writes through the file mapped into its memory, whose time of last write the system
  may bring up to date only later; and on a network folder, a write from another machine this one
  has not heard of yet.

Windows brings the time of last write up to date late while a program has the file open, so there
Save also asks that no program has it open to write: one that does stops it, and none can open it
to write until the new file is in place (where Windows or the disk cannot replace an open file, Save
looks once more and lets go of it, which leaves the same short moment as above).

#### How do I undo a saved change?

Close the preview and press **Ctrl+Z**: a changed file goes back to how it was, and a new file
goes to the bin. Undo refuses, with a reason, when the file changed after Save.

#### Where is the change kept while I read it?

In `proposed/` in Coxswain's cache folder, readable by you alone, never beside your file. It is
on disk, not in the temporary folder, which is often a small RAM disk: a large change still has
room there. Its disk must have room for the change and the file as it was. Discard, closing the
preview or quitting the app removes it; one left by a crash, or by quitting while it was still being
fetched, is removed at the next start or the next proposal.

#### Why does saving a game line make a new file?

A games file can hold millions of games; a line you played is saved as a small file of its own
beside it, so the file you opened is never written. When the name is taken, the next free one
(`line (2).pgn`) is used.

#### Can I edit the change before saving it?

No. Compare is read only for a proposed change: the change is the preview's, whole or not at
all. Save it and then edit the file, or Discard it.

---
[← Previous: Previews in blocks](blocks.md) · [Next: Files →](../files/README.md)
