[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# What the apps remember

The desktop app comes back the way you left it: its tabs, folders, views and pane widths. The
terminal app starts where you start it, as NC did, with the tabs it had beside that folder.
This page lists what is kept, where, and what is forgotten on purpose.

![The desktop app just after a restart: the left pane with its three tabs back, the src tab in the columns view, and the preview pane open at its saved width](../screenshots/panels-session.png)

## How to use it

There is nothing to do: the desktop app saves its session a moment (about half a second)
after anything in it changes, and restores it at the next start. To start from a clean
session, quit the desktop app and remove the `session` part of `state.json` (or the whole
file, which also forgets favourites, tags and notes).

To start in given folders instead, name them on the command line
([Starting in a folder](the-screen.md#starting-in-a-folder)).

## What you see

### Kept by the desktop app (the session)

| What | Details |
|---|---|
| Tabs | Every pane's tabs with their folders, views (details, columns, thumbnails) and sort orders, and which tab is current |
| Panes | Which pane is active, one pane or two, the split between them |
| Hidden files | Shown or hidden (**Alt+.**) |
| Sidebar and preview pane | Shown or not, and their widths |
| Columns | The columns menu's choices and *Measure folder sizes automatically* |
| Preview choices | *Source* or rendered, *File* or *Diff* |

### Kept by both apps, outside the session

| What | Where |
|---|---|
| The terminal app's tabs, while a panel has more than one: each tab's folder and sort order, and which tab was shown (`terminal_tabs`) | `state.json` ([Tabs and panes](tabs-and-panes.md#in-the-terminal-app)) |
| Favourites, colour tags, folder notes, recent git repositories | `state.json` (desktop app features: [Tags, notes, favourites and the sidebar](../organise/README.md)) |
| Notices dismissed or shown, the version last started, the last update check | `state.json`, shared by both apps ([Notices](notices.md)) |
| The engine picked in a preview's *Render with* for each tool (`preview_engines`) | `state.json`, shared by both apps ([Previews made by tools](../previews/tools.md)) |
| Whether the [first-run guide](first-run.md) was gone through or skipped (`guide_seen`), and which keys 2.0 renamed in `config.toml` (`migrated`, for its notice) | `state.json`, shared by both apps |
| Which actions you have run at least once, by key or from a menu, and how often each hint and when each [feature tip](tips.md) was shown (`hints_shown`) | `state.json`, shared by both apps. *Settings → Behaviour → Show the hints again* or `coxswain --hints reset` clears it ([What is noted](tips.md#what-is-noted)) |
| The theme picked in **F9** or Settings, and every other setting | `config.toml` |

### Forgotten on purpose

| What | Why |
|---|---|
| Marks | They belong to a task, and go when you leave the folder anyway |
| The cursor position in each tab | The folder comes back; the cursor starts at the top |
| Back and forward history | Each tab starts with an empty history |
| The command line's text and the last command's output | They were for that moment |
| Passwords of encrypted archives | Kept in memory for the app run only, never written ([Archive passwords](../files/archive-passwords.md)) |

## Settings and config.toml

The session has no settings. `show_hidden` and `folder_sizes` in `config.toml` are only where
the desktop app starts the first time; after that the session's own choice wins. Where
`state.json` lives on each system: [Where things are kept](../reference/where-things-are-kept.md),
or run `coxswain --paths`.

## In the terminal app

It keeps no session but its tabs: every start opens the folders you name, or the current folder in both
panels, with `show_hidden` from the config. A terminal app is started from a shell in a folder,
so that folder is the natural place to begin. Its tabs are kept in `state.json` under
`terminal_tabs`, while a panel has more than one (their folders and sort orders, not the
cursor, the marks or the history): at the next start they come back around the folder you start it in. A kept tab of that
folder is shown; otherwise the tab that was shown takes that folder, with its sort order, and
the other tabs come back as they were. A tab whose folder is gone shows the folder above it
when you go to it. With one tab
in each panel nothing is kept and a start is as it always was. Two terminal apps running at
once: the one that quits last wins, but one that never had a second tab leaves the other's tabs
alone. It does read and
write `state.json` for the notices, the hints, the tips and the versions read, so a notice shown in one app is not
shown again in the other, and `coxswain --whats-new` counts as reading them in both.

## Questions

#### Where is the session stored?

In `state.json`, in Coxswain's data folder (`~/.local/share/coxswain/state.json` on Linux).
`coxswain --paths` prints the exact path.

#### How do I reset the desktop app's layout?

Quit it, then delete `state.json` or just its `"session"` part. The next start opens both
panes in the current folder with the defaults. Deleting the file also drops favourites, tags
and notes.

#### Why do I get a new tab every time I start the desktop app?

The folder it was started in is not open in any tab of the left pane, so it is added; see
[The screen](the-screen.md#why-is-there-a-new-tab-in-the-left-pane-every-time-i-start-the-desktop-app).

#### How do I get the first-run guide to show by itself again?

It shows on its own only on the very first start: while `guide_seen` is `false` in `state.json`
and no version was started before. To see it, use **F1** → *Show the guide again* (desktop app),
**F1** then **G** (terminal app), or *Settings → Overview*. Deleting `state.json` brings it back
at the next start too, along with everything else `state.json` keeps. See
[First-run guide](first-run.md).

#### What if `state.json` is broken?

It is moved aside to `state.json.bad` (to `state.json.<time>.bad` when an older `.bad` file is
there, so that one is kept too) and the app starts with defaults, so nothing is overwritten.
Fix or delete the `.bad` file. A `state.json` the app is not allowed to read is left alone: the
app starts with defaults and saves nothing over it until it can read it again.

#### Does the terminal app remember the last folder?

Not the folder you start in: it starts where you start it, or in the folder you name
(`coxswain ~/projects/rocket`). Its other tabs come back, while a panel has more than one
([Tabs and panes](tabs-and-panes.md#does-the-terminal-app-remember-its-tabs)).

#### Can two desktop windows share one session?

The session is one per user. The window that saves last wins, so the next start comes back
the way that window was.

---
[← Previous: Feature tips](tips.md) · [Next: Every default key →](keys.md)
