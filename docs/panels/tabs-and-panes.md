[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# Tabs, back and forward, one pane or two

Each pane holds tabs, in both apps: each tab is a folder with its own path, sort order, marks,
cursor and history, so you can keep several places open with only two panes and step back
through where you have been. Tabs open, close, switch and move along their tab line or to the
other pane, and they come back after a restart. **Ctrl+O** shows one pane or two in the desktop
app. A new desktop install starts with one pane (since 3.0.0; a layout you saved is kept); in
the terminal app **Ctrl+O** shows the output of the last command.

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

![The desktop app's left pane with three tabs, rocket, src and Documents (the current one), the Back arrow enabled and the One pane / Two panes and view buttons at the right of the path bar](../screenshots/panels-tabs.png)

## How to use it

### Tabs

| Key | Mouse | Does |
|---|---|---|
| **Ctrl+T** | The `+` after the tabs (desktop app) | New tab, in the same folder and view, after the last one; the cursor stays on the same entry |
| **Ctrl+W** | The `×` on a tab, or a middle click on it | Close the tab. The last tab of a pane stays: the status line says *A panel keeps its last tab* |
| **Ctrl+Tab** / **Ctrl+Shift+Tab**, or **Alt+PageDown** / **Alt+PageUp** | A click on a tab; in the terminal app the mouse wheel over the tab line | Next / previous tab of the active pane, round from the last to the first |
| **Alt+Shift+PageUp** / **Alt+Shift+PageDown** | – | Move the current tab one place left / right along its tab line (not round the ends) |
| – (*Move tab to the other panel* in **F9** and **Shift+F10**) | – | Move the current tab to the end of the other pane's tabs. It is shown there and that pane gets the focus; the desktop app shows both panes. The last tab of a pane stays |

Every tab action is also in **F9** (the command list) and, on `..` with nothing marked, in the
action menu (**Shift+F10**): *New tab* always, the others once the pane has more than one tab.
The first few times you stand on `..`, the status line says which keys open, switch and move
tabs.

In the desktop app, hovering a tab shows its folder and, under it, *Middle-click or Ctrl+W
closes the tab* (with your key for `close_tab`). F1's mouse line says it too.

<picture><source media="(prefers-reduced-motion: reduce)" srcset="../screenshots/panels-tabs-terminal.png"><img src="../screenshots/panels-tabs-terminal.gif" alt="The terminal app: Ctrl+T opens a second tab in the left panel and the tab line 1 rocket │ 2 rocket appears above it; Enter on src makes the second tab src; Alt+PageUp shows the first tab again with the cursor where it was, Alt+PageDown the second; Alt+Shift+PageUp moves it to the front of the line"></picture>

### Back and forward

| Key | Mouse | Does |
|---|---|---|
| **Alt+Left** | The `←` button left of the path bar (desktop app; the terminal app has the keys only) | Back to the folder before, in this tab |
| **Alt+Right** | The `→` button (desktop app) | Forward again |
| **Backspace** | The `↑` button (desktop app) | Up to the parent folder (this is a step in the history too) |

Every change of folder in a tab is a step: **Enter**, **Backspace**, a path typed, the
sidebar, Find, **Alt+O** in the other pane. Going back and then somewhere new drops the forward
steps, as in a web browser. Each tab has a history of its own, of up to a hundred steps in the
terminal app.

### One pane or two

| | Desktop app | Terminal app |
|---|---|---|
| **Ctrl+O** | Switches between two panes and one; also the button at the right of the path bar (*One pane (Ctrl+O)* / *Two panes (Ctrl+O)*) | Hides the panels and shows the terminal with the output of the last command, as NC did, with *Panels hidden · any key brings them back* under it; any key brings the panels back ([more](../commands/command-line.md#the-output-flashed-by-in-the-terminal-app-where-is-it)) |
| Sharing the width | Drag the bar between the panes: from 20% to 80% | Always half and half |

## What you see

- In the desktop app every pane has a tab line, even with one tab. A tab shows the folder's
  name, with the folder's path as its tooltip. A tab whose folder is in a git repository gets
  the git icon instead of the folder icon.
- In the terminal app a panel gets a tab line above its frame once it has two tabs or more:
  ` 1 rocket │ 2 src │ 3 Documents `, each tab numbered, cut to share the panel's width. With
  one tab there is no line and the panel looks as it always did.
- The current tab is drawn in the theme's `tab_active` colours, the others in `tab`, in both
  apps.
- The back and forward buttons are greyed when there is nothing to go to (desktop app); in the
  terminal app **Alt+Left** with no step back does nothing.
- With one pane (desktop app), the active pane fills the width and **Tab**, **Alt+O** and
  swapping have no other pane to act on.
- **Ctrl+U** (*Swap panels*) swaps the panes with all their tabs.

## Settings and config.toml

No settings. The keys:

| Action | Config name | Default keys |
|---|---|---|
| New tab | `new_tab` | `Ctrl+T` |
| Close tab | `close_tab` | `Ctrl+W` |
| Next tab / Previous tab | `next_tab` / `prev_tab` | `Ctrl+Tab`, `Alt+PageDown` / `Ctrl+Shift+Tab`, `Alt+PageUp` |
| Move tab left / Move tab right | `move_tab_left` / `move_tab_right` | `Alt+Shift+PageUp` / `Alt+Shift+PageDown` |
| Move tab to the other panel | `move_tab_other` | none |
| Back / Forward | `back` / `forward` | `Alt+Left` / `Alt+Right` |
| Panels on/off | `toggle_panels` | `Ctrl+O` |

The desktop app keeps its tabs, their folders, views and orders, one or two panes and the split
in its session; the terminal app keeps its tabs, their folders and orders in `state.json` under
`terminal_tabs` ([What the apps remember](session.md)). Neither keeps the history, the marks or
the cursor.

## In the terminal app

The same tabs, keys and history, in a terminal's own way:

![The terminal app with three tabs in the left panel, 1 rocket, 2 src (shown, in the active tab colours) and 3 Documents, on the line above its frame, and two in the right panel, 1 demo and 2 Music (shown)](../screenshots/tui-tabs.png)

- The tab line appears only once a panel has a second tab, so a panel with one tab is the NC
  panel it always was.
- Most terminals send **Ctrl+Tab** as a plain **Tab** (which goes to the other panel), so use
  **Alt+PageDown** and **Alt+PageUp** there. A click on a tab shows it, a middle click closes
  it, and the wheel over the tab line steps through the tabs.
- While a command is typed on the command line, **Ctrl+W** erases its last word, as in a
  shell; it closes the tab only when the line is empty.
- A tab not shown is read again when it is shown: the cursor comes back on the entry it was on.
- Tabs come back after a restart, around the folder you start it in: a kept tab of that folder
  is shown, otherwise the tab that was shown takes that folder (its order kept) and the other
  tabs come back as they were. With one tab in each panel nothing is kept, and the app starts
  where you start it, as before. A picker (`--pick`) neither reads nor writes the tabs.
- Compare folders (**Ctrl+F2**) compares the two panels shown: showing another tab, or moving
  or closing one, stops it.
- **Ctrl+O** shows the terminal behind the panels, where commands you ran from the command line
  left their output ([The command line](../commands/command-line.md#the-output-flashed-by-in-the-terminal-app-where-is-it)).

## Questions

#### How do I move a tab to the other pane?

Choose *Move tab to the other panel* in **F9**, or in the action menu (**Shift+F10**) on `..`
with nothing marked. The tab goes to the end of the other pane's tabs, is shown there, and that
pane gets the focus. It has no default key; give it one in `config.toml` under `[keys]`
(`move_tab_other`). The last tab of a pane does not move: press **Alt+O** to show its folder in
the other pane instead.

#### Ctrl+Tab does nothing in the terminal app. Why?

Most terminals send **Ctrl+Tab** as a plain **Tab**, which goes to the other panel. Use
**Alt+PageDown** and **Alt+PageUp**, which every common terminal passes on. *Show keys as they
arrive* in **F9** shows what your terminal sends.

#### Does the terminal app remember its tabs?

Yes, while a panel has more than one. At the next start they come back around the folder you
start it in, so `coxswain ~/projects/rocket` still opens `rocket`, with the other tabs beside
it. Close the extra tabs (**Ctrl+W**) and nothing is kept.

#### Where do F5 and F6 copy to with one pane?

To the folder of the pane you see: the dialog offers that folder, and you type another one
there. With two panes they offer the other pane's folder, the folder of its current tab.

#### Does a tab keep its place when I switch away and back?

Yes: each tab keeps its cursor and its marks, and in the desktop app's details view how far it
is scrolled. The terminal app reads the folder again as the tab is shown, with the cursor on the
same entry.

#### Is the back history kept after a restart?

No. The tabs and their folders come back, but each tab starts with an empty history.

#### How do I close a tab with the mouse?

Middle-click it, in both apps, or click its `×` in the desktop app: see
[The mouse](mouse.md#how-do-i-close-a-tab-with-the-mouse).

#### Can I drag a tab to move it?

No. Use **Alt+Shift+PageUp** and **Alt+Shift+PageDown** to move it along its tab line, and
*Move tab to the other panel* to move it across.

#### Why does Ctrl+O in the terminal app show an empty screen?

It shows what the terminal had before the panels: the output of commands run from the
command line. Under it a line in reverse video says *Panels hidden · any key brings them back*,
or *No command has run yet · any key brings the panels back* when none ran yet. Any key
brings the panels back ([The command line](../commands/command-line.md#the-output-flashed-by-in-the-terminal-app-where-is-it)).

#### Why does Ctrl+Tab switch tabs only in one pane?

It cycles the tabs of the active pane. Press **Tab** to make the other pane active first.

---
[← Previous: Sorting and hidden files](sorting.md) · [Next: Views: details, columns, thumbnails →](views.md)
