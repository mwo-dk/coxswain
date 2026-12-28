[← README](../../README.md) · [Docs index](../README.md) · [Commands, the user menu and scripts](README.md)

# The command line and its output

Under the panels is a command line, as in Norton Commander. In the terminal app start typing and
your text lands there; in the desktop app press **Ctrl+K** first (typing letters there jumps to a
name, see [Quick search](../panels/quick-search.md); *Settings → Behaviour → Typing letters*
changes it in either app). **Enter** runs the line with the shell in the active panel's folder. Use it for the quick
`git pull`, `make` or `mv *.jpg photos/` without leaving Coxswain.

![The terminal app: under the two panels, the command line shows the prompt /home/demo/projects/rocket> with the cursor after it; below it the F-key bar](../screenshots/tui-panels.png)
*The terminal app's command line: the prompt is the active panel's folder.*

![The desktop app: at the bottom of the window, left of Settings, the command line reads /home/demo/projects/rocket ❯ followed by the grey placeholder Ctrl+K: command line](../screenshots/gui-details.png)
*The desktop app's command line, above the F-key bar.*

![The desktop app in ~/projects/rocket after typing git log --oneline and Enter: the preview pane, headed by a terminal icon, "git log --oneline" and "Command output" with a × at the right, lists the ten commits, numbered, in a monospace font](../screenshots/commands-output.png)

## Contents

- [How to use it](#how-to-use-it)
- [cd is built in](#cd-is-built-in)
- [The shell](#the-shell)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Type. Where *Typing letters* is *Go to the command line* (the terminal app's default), a plain
   character that is not bound to a key goes to the command line; in the desktop app the line
   takes the focus. Where it is *Jump to a name* (the desktop app's default), press **Ctrl+K**
   (*Command line*, also in **F9** and the action menu) first: the line takes the focus, and
   **Esc** or **Enter** gives it back to the panels. The empty line says *Ctrl+K: command line*
   while the setting is on jumping.
2. To put the name under the cursor into the line, press **Ctrl+Enter** or **Ctrl+J** (*Path to
   command line*). The name is quoted for the shell when it needs it (`'My Files'`) and a space
   is added after it, so you can add several in a row.
   A name that is not valid text is not added, as the line would name another file
   ([why](user-menu.md#what-happens-with-a-name-that-is-not-valid-text)).
3. Press **Enter**. The line runs in the active panel's folder.
4. Afterwards both panels are read again, so files the command made or removed show at once.

| Key | Desktop app | Terminal app |
|---|---|---|
| **Enter** | Runs the line | Runs the line |
| **Backspace** | Deletes the character before the cursor | Deletes the last character |
| **Esc** | Clears the line (with an empty line: closes the preview pane) | Clears the line |
| **Left**, **Right**, **Home**, **End**, **Delete** | Move and edit in the line, while it has text | Act on the panel as usual |
| **Ctrl+C**, **Ctrl+X**, **Ctrl+V** | Copy, cut and paste text in the line, while it has text | — |
| **Ctrl+Enter**, **Ctrl+J** | Add the name under the cursor | Same |
| **Up**, **Down**, function keys | Act on the panel as usual | Same |

**The first character.** Some plain keys are bound while the line is empty: **+** (*Mark
group*), **-** (*Unmark group*), **\*** (*Invert marks*), **Space** (*Preview* in the desktop
app) and **Backspace** (*Parent folder*). Once the line has text, they type into it. So a command
cannot start with one of them; start with another character, or press **Ctrl+Enter** first.

## cd is built in

A command's own `cd` cannot change Coxswain's folder, so `cd` is handled by Coxswain itself:

| You type | Goes to |
|---|---|
| `cd src` | `src` in the panel's folder |
| `cd ..` | The parent folder |
| `cd ~/Downloads` | `Downloads` in your home folder |
| `cd "My Files"` or `cd 'My Files'` | The folder with a space in its name (outer quotes are removed) |
| `cd /etc` | An absolute path |
| `cd` | Your home folder |

The active panel goes there; the other panel stays. Only `cd` on its own, or `cd` followed by a
space, is taken; `cd src && make` is `cd` to a folder named `src && make`.

## The shell

| | The BSDs, illumos, Linux and macOS | Windows |
|---|---|---|
| Terminal app | `$SHELL -c "<line>"` (`sh` when `$SHELL` is unset) | `cmd /S /C "<line>"` |
| Desktop app | `sh -c "<line>"` | `cmd /S /C "<line>"` |

The terminal app runs the line you type in your `$SHELL`, and **Ctrl+Enter** quotes the name it
adds for that shell: for fish its way (`'it\'s'`), for any other the `sh` way (`'it'\''s'`).
The desktop app runs the line you type in `sh`, and quotes names for `sh`. Lines Coxswain builds
with file names in them ([F2's entries](user-menu.md#settings-and-configtoml), the viewer and
editor, **Enter** on a program) run in `sh` in both apps, which their quoting is written for.

On macOS the desktop app takes its `PATH` from your login shell when it starts, so programs from
Homebrew are found even when it was started from the Dock. From an AppImage, commands run
without the AppImage's own libraries in their environment.

## What you see

| | Terminal app | Desktop app |
|---|---|---|
| While it runs | The panels step aside. The terminal shows `/home/demo/projects/rocket> git log` and then the command's own output; the program has the real terminal and can read keys. **Ctrl+C** stops it | The status line says *Running git log… · Esc stops*, with a **Stop** button beside it. The app stays usable; **Esc** or **Stop** ends the command |
| Afterwards | The panels come back at once | The [preview pane](../previews/README.md) opens and shows the output, headed with the command in bold and *Command output* under it |
| Output shown | As the program writes it | Standard output, then standard error, then `[exit status: 1]` on a line of its own when it failed. A command that printed nothing shows *(no output)*. The first 4 MB are kept: a command that prints more (`yes`, `cat` of a big file) is ended there, and the output ends with *[cut at 4.0 MB: the command printed more and was ended]*; one you stopped ends with *[Stopped]* |
| Look again | **Ctrl+O** (*Panels on/off*) hides the panels and shows the terminal with the last output, with *Panels hidden · any key brings them back* under it (*No command has run yet · any key brings the panels back* before the first); any key brings the panels back | The `×` in the output's header (*Close the command output and show the preview again*) goes back to the file preview; **Esc**, **F3** or **Space** close the pane |
| `cd` to a folder that is not there | Status line: *cd: no such folder: foo* | Status line: the error in plain words, for example `/home/demo/foo: Not found`, and the panel stays |

## Settings and config.toml

*Settings → Behaviour → Typing letters* (`typing = "find"` or `"command"`, unset: `"find"` in the desktop app, `"command"` in the terminal app) says whether letters go to the line. The key *Command line* is `command_line` under `[keys]`, default `["Ctrl+K"]`; *Path to command line* is `copy_path` under `[keys]`, default
`["Ctrl+Enter", "Ctrl+J"]`; *Panels on/off* is `toggle_panels`, default `["Ctrl+O"]`. The
theme slots `cmdline` colour the line ([Your own theme](../customise/own-theme.md)). The shell
cannot be set: it is `$SHELL` in the terminal app, `sh` in the desktop app and `cmd` on Windows.

## In the terminal app

It works as in Norton Commander: the command gets the real terminal, so `vim`, `less`, `ssh`,
`htop` and prompts that ask for a password all work, and **Ctrl+O** shows what the last command
printed. The desktop app has no terminal to give: its commands get no input (standard input is
empty) and their output, up to 4 MB, is collected and shown when they end or are stopped. Everything else, `cd`, the quoting
and **Ctrl+Enter**, is the same in both apps.

## Questions

#### Can I run `vim`, `less`, `ssh` or `sudo` from the command line?

In the terminal app, yes: the panels step aside and the program has the terminal until it
ends. In the desktop app, no: a command gets no input and its output is collected, so an
interactive program either ends at once, waits for ever, or prints nothing useful, and `sudo`
cannot ask for your password. Use a terminal, or the terminal app, for those.

#### The output flashed by in the terminal app. Where is it?

Press **Ctrl+O**: the panels hide and the terminal shows what the command printed, with
*Panels hidden · any key brings them back* in reverse video under it. Any key brings the panels
back and takes that line away. Before any command has run the line says *No command has run yet
· any key brings the panels back*. For commands whose output you always want to read, put them in the
[user menu](user-menu.md) with `wait = true`, which waits for **Enter** before the panels return.

![The terminal app after ls and Ctrl+O: the panels hidden, the prompt /home/demo/projects/rocket> ls with its output Cargo.toml README.md TODO.txt deploy.sh docs src target, and under it Panels hidden · any key brings them back in reverse video](../screenshots/commands-panels-hidden-tui.png)

#### How do I stop a command that runs too long in the desktop app?

Press **Esc**, or **Stop** beside *Running … · Esc stops* in the status bar. The command's own
process is ended, and the preview pane shows what it printed so far, ending with *[Stopped]*.
A program it started that keeps running ends too when it next writes. A command that never ends
by itself (`tail -f`, `journalctl -f`) runs until you stop it; one that prints without end
(`yes`) is ended by itself after 4 MB. In the terminal app, **Ctrl+C** stops the command and
brings the panels back (on Windows it ends the terminal app too, for now).

#### Why does `cd -` not work?

`cd` takes a folder, and `-` (the previous folder) is not supported: it looks for a folder
named `-`. Use **Alt+Left** (*Back*) in the desktop app ([Tabs, back and forward](../panels/tabs-and-panes.md)).

#### Does my fish (or zsh) syntax work here?

In the terminal app, yes: the line you type runs in your `$SHELL`, and **Ctrl+Enter** quotes
the name under the cursor for fish when `$SHELL` is fish. The desktop app runs the line in `sh`,
as the names it puts in are quoted for `sh`: call your shell yourself,
`fish -c 'for f in *.png; echo $f; end'`. F2's entries run in `sh` in both apps
([User menu](user-menu.md#my-entry-uses-fish-or-zsh-syntax-and-fails)).

#### What does Ctrl+O do in the desktop app?

It switches between one pane and two ([Tabs, back and forward, one pane or two](../panels/tabs-and-panes.md)).
The command output is in the preview pane instead.

#### Ctrl+Enter does nothing in my terminal.

Many terminals send the same code for **Ctrl+Enter** as for **Enter**. Use **Ctrl+J**, which
does the same, or bind `copy_path` to another key.

#### Can I run a command inside an archive I am browsing?

No. A folder inside an archive is not a real folder, so the command cannot start there and
fails with an error. Go to the folder that holds the archive first, or extract it
([Pack and extract](../files/pack-and-extract.md)).

#### Is there a history of commands?

No. The line is cleared when a command runs, and there is no **Up** for the last one: **Up**
moves the panel cursor. Keep the commands you use often in the [user menu](user-menu.md).

---
[← Previous: Commands, the user menu and scripts](README.md) · [Next: The user menu, F2 →](user-menu.md)
