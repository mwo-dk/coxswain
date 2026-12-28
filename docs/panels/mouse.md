[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# The mouse

Coxswain is made for the keyboard, but the mouse works in both apps: click to move, double-click
to open, right-click for the action menu (desktop app) or to mark (terminal app). The desktop app adds dragging, the path bar, the F-key buttons
and bars to resize.

![The desktop app: panes, sidebar, path bars, F-key buttons and the bars between them](../screenshots/gui-details.png)
*Everything here can be clicked: the tabs, the path bar parts, the column headers, the sidebar, the F-key buttons.*

## How to use it

| Mouse | Terminal app | Desktop app |
|---|---|---|
| Click | Moves the cursor there and makes the panel active | The same |
| Double-click | Opens (a folder or archive in the panel, a file in its program) | The same |
| Right-click | Marks or unmarks, and makes the panel active; with *Right-click* set to the menu, opens the [action menu](action-menu.md) | Puts the cursor on the row and opens the [action menu](action-menu.md); with *Right-click* set to marking, marks or unmarks (details and thumbnails views) |
| Ctrl+right-click | – | The other of the two: marking, or the action menu when *Right-click* is set to marking |
| **⋯** at the end of a row (the corner of a thumbnail) | – | Opens the [action menu](action-menu.md) on that row; shown on the row under the mouse and the cursor's |
| Wheel | Moves the cursor of the panel under the mouse by three | Scrolls the list |
| Ctrl-click (Cmd-click on a Mac) | – | Marks or unmarks, in every view |
| Shift-click | – | Marks the range from the cursor to the click (details view) |
| Drag | – | Copies or moves to the other pane, onto a folder's row or a sidebar entry, or to another application; **Ctrl** at the drop copies, **Shift** moves. See [Drag and drop](../files/drag-and-drop.md) |
| Column header (Name, Size, Modified) | Sorts by it; a second click reverses; `▼` or `▲` marks the sorted column | Sorts; a second click reverses. Right-click opens the [columns menu](views.md#the-columns-menu) |
| Path bar | – | A part goes to that folder; empty space turns it into a text field. The `←`, `→` and `↑` buttons go back, forward and up |
| Tabs | – | A click shows the tab, a middle click or the `×` closes it, the `+` opens a new one. The tab's tooltip is its folder and *Middle-click or Ctrl+W closes the tab* |
| Sidebar group header | – | A click folds it; the **⋯** opens *Add current folder*, *Rename group*, *Delete group* ([Favourites](../organise/favourites.md)); right-click does the same |
| Preview pane `×` | – | Closes the preview, as **Esc** does ([Previews](../previews/README.md)) |
| View and pane buttons (right of the path bar) | – | Details / columns / thumbnails; one pane or two |
| F-key bar | – | Runs that key's action |
| *Settings* (cog, right of the command line) | – | Opens Settings |
| Bars between the sidebar, the panes and the preview pane | – | Drag to resize: the sidebar 150 to 480 pixels, the preview pane from 240 up to all the window but the sidebar and 320 for the panes, the split between the panes 20% to 80% |

In the desktop app's columns view, a click in a parent column or in the peek column goes to
that folder with the cursor on the entry you clicked ([Views](views.md)).

Help (**F1**) in the desktop app has the mouse in one line: *Mouse: double-click opens ·
Ctrl-click marks · right-click opens the action menu or marks (Settings → Behaviour →
Right-click), Ctrl+right-click does the other · Shift-click marks a range · middle-click on a
tab closes it · drag to a pane or another app to copy or move · click the path bar to type a
path.* The terminal app's F1 has *mouse: click, double-click, right-click marks, wheel
scrolls.*

## What you see

- The panel you click becomes active: its frame (desktop app) or its path (terminal app)
  lights up.
- While you drag files over a pane, the pane gets a dashed outline, or the folder's row or the
  sidebar entry under the pointer does; dropping opens a menu with *Copy here* (`c`) and
  *Move here* (`m`), or copies (**Ctrl**) or moves (**Shift**) at once.
- A double-click is two clicks on the same spot within 0.4 seconds in the terminal app, and the
  system's own double-click time in the desktop app.

## Settings and config.toml

None. The widths you drag to are kept in the desktop app's session
([What the apps remember](session.md)).

## In the terminal app

Click, double-click, right-click and the wheel, in the panels only. There is no drag, since a
terminal cannot hand files to other programs; a file dropped on the terminal arrives as its path
and asks *Copy here* or *Move here* ([Drag and drop](../files/drag-and-drop.md#in-the-terminal-app)).
Clicks do nothing while a dialog is open:
use its keys. Some terminals keep the mouse for selecting text; hold **Shift** while you drag
to select text anyway.

## Questions

#### Why does right-click mark in the terminal app but open a menu in the desktop app?

The desktop app opens the action menu, as other file managers do; the terminal app keeps
Norton Commander's way, where a right-click marks. Marking in the desktop app is **Ctrl+click**
(Cmd-click on a Mac), **Insert** or **Ctrl+right-click**. To change either, set *Settings →
Behaviour → Right-click* to *Marks it (Norton Commander)* or *Opens the action menu*
(`right_click = "mark"` or `"menu"`); each app follows it. Until you set it, the desktop app
opens the menu and the terminal app marks. Before 2.36.0 the desktop app marked too; a notice
said so once ([Notices](notices.md)).

#### How do I mark a range with the mouse?

In the desktop app's details view: click the first entry, then Shift-click the last. In the
other views, Ctrl-click (Cmd-click on a Mac) each one, in the terminal app right-click it, or use `+` with a
pattern ([Marking files](marking.md)).

#### Can I copy by dragging in the terminal app?

Not out of it: mark the files and press **F5** (copy) or **F6** (move). Files dropped on the
terminal from another program are asked about: *Copy here* or *Move here*, into the active
panel ([Drag and drop](../files/drag-and-drop.md#in-the-terminal-app)).

#### Mouse clicks in the terminal app select text instead. Why?

The terminal passes the mouse to Coxswain only when it supports mouse reporting and has it on;
some keep it for themselves (or behind a setting). Coxswain turns reporting on at start. With
it on, hold **Shift** to select text.

#### How do I type a path with the mouse?

Click an empty part of the path bar (desktop app): it becomes a text field with the path
selected. **Enter** goes there, **Esc** or a click elsewhere leaves it.

#### How do I close a tab with the mouse?

Middle-click it, or click the `×` on it (shown when there is more than one tab). Hover a tab to
be told: its tooltip ends *Middle-click or Ctrl+W closes the tab*. In the terminal app a click
on a tab in the tab line shows it, a middle click closes it, and the wheel over the line steps
through the tabs ([Tabs and panes](tabs-and-panes.md)).

#### How do I make the panes the same width again?

Drag the bar between them back to the middle. The split is kept between runs, so it will not
reset by itself.

---
[← Previous: CVS working copies](cvs.md) · [Next: The command list (F9) and Help (F1) →](command-list.md)
