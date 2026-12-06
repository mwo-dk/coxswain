[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# The command list (F9) and Help (F1)

**F9** opens a list of every action, with its key, that you filter by typing: you never need
to remember a key. **F1** shows the keys as your config has them, under group headings, with
the search syntax and where the config file is.

![The desktop app's F9 Commands list filtered by theme: Theme: Cyber marked current, then Dark, Light, Tokyo Night, Nord, Amber and the other themes](../screenshots/panels-command-list.png)
![The terminal app's F1 Help at 140 columns, scrolled down to Archives, Search and Git: Git history Ctrl+G, History of all branches Alt+A, Against upstream Alt+Y, Git branches Alt+B, Switch to branch Alt+S, Git worktrees Alt+W, Who changed each line Alt+L, History of this function Alt+J, New branch here, Fetch from the remote Alt+F, Pull (fast-forward only) Alt+D, Open in your git tool Alt+G and Git config Alt+C; at the bottom, Tab: every feature, with its keys and the questions people ask; the F-key bar ends with 12 Settings](../screenshots/panels-help.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

### The command list

1. Press **F9**. The *Commands* list opens.
2. Type part of an action's name: `sort`, `tab`, `size`. The list keeps the entries whose
   name contains it, in any case: the entry named exactly what you typed first, then those that
   start with it, so `the bin` puts *The bin* above *Undo: move "a.txt" to the bin*.
3. **Up** and **Down** move, **Enter** runs the entry, **Esc** closes. In the desktop app a
   click runs an entry too.

| Key | In the list |
|---|---|
| Letters | Filter |
| **Backspace** | Take a letter back (terminal app; in the desktop app the filter is a text field) |
| **Up** / **Down** | Move |
| **Enter** | Run |
| **Esc** | Close (in the terminal app **F10** too) |

### Help

Press **F1**.

| | Terminal app | Desktop app |
|---|---|---|
| Scroll | **Up**, **Down**, **PageUp**, **PageDown** | The mouse wheel |
| [Features and questions](features.md) | **Tab** (the key line at the bottom says so) | The *Features and questions* tab at the top |
| The [first-run guide](first-run.md) again | **G** | The **Show the guide again** button at the top |
| Close | Any other key | **Esc**, **Enter**, **F1**, or a click outside it |

Help has two parts: the keys (below), and [Features and questions](features.md), every
feature with its keys and the questions people ask, filtered as you type.

## What you see

**The groups.** Both lists put the actions in nine groups, in the order a new user needs
them, and in each group the most used action first:

| Group | Holds |
|---|---|
| Moving | Open, Up, Down, Parent folder, Page up, Page down, First, Last, Back, Forward, Left: go to, Right: go to, Edit path |
| Panels and tabs | Other panel, Hidden files, Refresh, Other panel here, Swap panels, Panels on/off, the tabs, the views, the sidebar, sorting, folder sizes, columns, Space view |
| Marking | Mark, Mark all, Mark group, Unmark group, Invert marks |
| Files | What can I do with this? (the [action menu](action-menu.md)), Copy, Move, Rename, Delete, New folder, the clipboard, Delete permanently, Properties, Batch rename, Colour tag, ZFS snapshots, File flags, Files of this package, Make PDF searchable, Convert video or audio, Convert or edit pictures, Convert geodata, Export 3D model, Export from KiCad, Scan for viruses, Convert e-book, Make checksums, Verify checksums, Split file, Join parts, Build PDF of AsciiDoc, Export draw.io diagram |
| Archives | Extract archive, Pack into an archive |
| Search | Find, Find in files, Ask your files, Find duplicates, Transcribe speech |
| Git | Git history, History of all branches, Against upstream, Git branches, Switch to branch, Git worktrees, New branch here, Open in your git tool, Git config |
| Viewing and editing | View, Edit, Preview, Path to command line, Menu (the user menu), Folder notes, Open games |
| App | Help, Features and questions, Commands (this list), Settings, Disk use, Quit |

[Every default key](keys.md) has the same tables, with each key.

**The command list.** Each entry has its name and its first key (in the terminal app the first
one a terminal passes on: *Settings* shows **F12**, not **Ctrl+,**). With the filter empty, the
desktop app shows the group headings above their entries, and the themes come last, under
*App*; once you type, the headings go and the filter searches every entry. The terminal app
keeps the same order without headings. The terminal app lists the
actions it has. The desktop app lists all of them, including those with no key
(*Folder sizes*, *Columns and folder sizes*), plus one entry per built-in theme
(*Theme: Windows 95*); the current theme is marked *current*, and picking one switches to it
and saves it in `config.toml`. *Up*, *Down* and the list itself are left out.

**Help.**

| | Terminal app | Desktop app |
|---|---|---|
| Title | *Help*, then `Coxswain X.Y.Z — the one at the helm who gets the work done.` | `Coxswain X.Y.Z · keyboard shortcuts` |
| Keys | *Keys (from your config):* every action it has, with all its keys, under the group headings; in two columns when the terminal is wide enough (about 100 columns), else in one | Every action with all its keys, written as on the keyboard (`Ctrl+G`), under the group headings |
| Also | Alt+letter quick search, typing goes to the command line (Settings → Typing letters), `cd`, **Ctrl+O** shows the output, the mouse, and *In a prompt Ctrl+U clears the text.*; then a line each on cryptography BOMs (**F3** shows a CBOM as a rated tree), build provenance (**F3**), the git history (**Ctrl+G**), the branches and worktrees (**Alt+B**, **Alt+S**, **Alt+W**) *Open in your git tool* (**Alt+G**) and the git config (**Alt+C**) | Three paragraphs: the mouse (*Mouse: double-click opens · Ctrl-click marks · right-click opens the action menu or marks (Settings → Behaviour → Right-click), Ctrl+right-click does the other · Shift-click marks a range · middle-click on a tab closes it · drag …*), [quick search](quick-search.md) (*Quick search: hold Alt and type a letter …*), and what **Left** and **Right** do in each [view](views.md) (*details, a page up or down · columns, out to the parent folder or into the folder under the cursor · thumbnails, one to the left or right*) |
| Search | *Find (Everything syntax):* with one example per line | *Find uses Everything's syntax:* with the examples |
| Config | `Config: <path>` and *Run `coxswain --dump-config` for every option with its default.* | `Config: <path> · every option: coxswain --dump-config` |
| The guide | *G: the first-run guide again.* at the end | The **Show the guide again** button under the title |

The names are in the language you chose ([Languages](../customise/languages.md)), and the
keys are the ones in force, so a rebinding shows at once.

## Settings and config.toml

| Action | Config name | Default key |
|---|---|---|
| The command list (*Commands*) | `menu` | `F9` |
| Help | `help` | `F1` |
| Features and questions | `features` | none ([Features and questions](features.md)) |
| Disk use | `disk_use` | none ([Disk use](../reference/disk-use.md)) |
| Suggest a better translation | `suggest_translation` | none ([Languages](../customise/languages.md#improving-a-translation)) |
| Show keys as they arrive | `key_test` | none ([Which keys reach Coxswain](../customise/keys.md#which-keys-reach-coxswain)) |

The actions in the list are all the `[keys]` names; see [Every default key](keys.md).

## In the terminal app

The same list and help, drawn as dialogs. It lists only the actions the terminal app has;
the desktop-only ones are left out rather than shown and refused. It has no theme entries:
*Settings* in the list opens [its Settings](../customise/settings.md#in-the-terminal-app), where
*Looks* chooses the theme.

## Questions

#### Where is the pull-down menu?

**F9** opens the searchable command list, *Commands*, instead. It reaches every action that a
menu would. For just the actions that fit the file under the cursor, press **Shift+F10**
([The action menu](action-menu.md)). The terminal app's F-key bar still labels it *PullDn*, for NC's sake; the desktop
app's says *Commands*.

#### How do I see the first-run guide again?

**F1**, then **G** in the terminal app, or **Show the guide again** in the desktop app's Help:
see [The first-run guide](first-run.md#questions).

#### Where did *Reread*, *RenMov* and *Mkdir* go in the list?

2.0 names each action in plain words, the same in both apps: *Refresh* (**Ctrl+R**), *Move*
(**F6**), *New folder* (**F7**), *Commands* (**F9**), *Find* (**Alt+F7**), *Find in files*
(**Shift+F7**), *Parent folder*, *Mark group*. Type the new word in the filter. The terminal
app's F-key bar keeps *RenMov*, *Mkdir* and *PullDn*.

#### How do I run an action that has no key?

Find it in the **F9** list: *Folder sizes* and *Columns and folder sizes* have no key by
default. Or give it one in `[keys]` ([Changing keys](../customise/keys.md)).

#### How do I switch themes quickly?

Desktop app: **F9**, type `theme`, pick one. It is saved at once. Terminal app: **F12** →
*Looks* → *Theme of the terminal app*, **Enter**, pick one: it changes at once and is saved.

#### Why does Help not list Colour tag in the terminal app?

The terminal app's help lists only the actions it has. The desktop app's help lists all of
them.

#### Why are the actions not in alphabetical order?

They are grouped by what they do, so the keys that belong together sit together: moving
first, the app last, and in each group the most used first. To find one by name, type part
of it in **F9**: the filter searches every group.

#### Why is the list's key column empty for some entries?

Those actions have no key, by default or because you unbound them (`= []`).

#### How do I clear what I typed in a prompt?

In the terminal app, **Ctrl+U** clears the field of a prompt (*Rename*, *New folder*, *Copy*'s
target …), as in a shell; F1 says so. In the desktop app the prompt is a text field: select all
with **Ctrl+A** and type.

#### How do I find the config file?

**F1** shows its path at the bottom. `coxswain --config-path` prints it, and
`coxswain --paths` prints where everything is kept ([Where things are kept](../reference/where-things-are-kept.md)).

---
[← Previous: The mouse](mouse.md) · [Next: Features and questions →](features.md)
