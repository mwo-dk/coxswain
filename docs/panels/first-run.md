[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# The first-run guide

The first time Coxswain starts, a short guide opens in both apps: four steps (five when podman or docker is found) that show the
panels and their keys, ask how far Find should look, let you choose how it looks, ask whether the
container images of previews are kept up to date, and say what can leave the machine. Every step can be skipped. Each choice is written to `config.toml` at once,
as in Settings, so closing the guide halfway keeps what you chose.

![The desktop app's first-run guide at step 1, Panes · 1 of 4, over one pane: the line that Ctrl+O or the button at the right of the path bar shows a second pane, a picture of the folder projects, the keys Enter, F5, F6, Alt+F7, Alt+U, F9 and F1, the Typing letters choice (Jump to a name), and Skip and Next](../screenshots/guide-panels.png)

![The terminal app's first-run guide, Two panels · 1 of 4, full screen in Classic blue: the keys and what they do, the row Typing letters: Go to the command line (Norton Commander), and the key line ↑↓ choose · Space change · Enter next · Backspace back · Esc skip](../screenshots/guide-panels-tui.png)

## Contents

- [When it opens](#when-it-opens)
- [The steps](#the-steps)
- [Keys](#keys)
- [Opening it again](#opening-it-again)
- [How the two apps differ](#how-the-two-apps-differ)
- [What it writes](#what-it-writes)
- [Questions](#questions)

## When it opens

On the very first start of either app, when no version of Coxswain has been started before on
this account. An update from 1.x does not show it: you get the notice of what is new instead (and,
if your `config.toml` had keys that 2.0 renamed, a notice that lists them; see
[What's new in 2.0](../whats-new-2.md)). An update from 2.x gets the same notice; see
[What's new in 3.0](../whats-new-3.md).

It does not open when that first start is `--settings` or, in the desktop app, `--duplicates`:
what you asked for comes first. **F1** opens it then ([Opening it again](#opening-it-again)).

## The steps

| Step | Title | What it shows | What you can do |
|---|---|---|---|
| 1 | *Two panels* (desktop app: *Panes*) | Terminal app: two folders side by side; the lit one is active, and what you copy or move goes to the other one. Desktop app: one pane to start with, and the button at the right of the path bar, or **Ctrl+O**, shows a second; the same rule for the lit pane. the keys to know first, as your `[keys]` set them: **Tab** other panel (the desktop app lists it only while two panes are shown), **Enter** open, **F5** copy, **F6** move, **Ctrl+F** Find, **F9** commands, **F1** help. Under them: *Shift+F10 / Menu: what you can do with what is under the cursor. A right-click opens that menu or marks; Settings → Behaviour chooses which.* ([The action menu](action-menu.md)) and *F1 → Features lists every feature with its keys and answers to the common questions.* ([Features and questions](features.md)) | Read, then choose *Typing letters*: *Jump to a name* or *Go to the command line* ([Quick search](quick-search.md#typing-letters-or-the-command-line)) |
| 2 | *Finding files* | How far Find looks: the four search levels of [Search settings](../search/settings.md): *Names only*, *Names and text* (the default), *+ meaning*, *+ Ask*, each with what it costs | Choose a level. *+ meaning* and *+ Ask* need a model: when none is chosen yet, the [setup guide](../search/setup.md) opens, and when it closes you are back at this step |
| 3 | *Looks* | Five themes (Nord, Cyber, Classic blue, Tokyo Night, Light), the one in use marked (the terminal app shows its name on the row; **Space** or **←** **→** change it), the language, and the icons | Choose a theme and a language; the screen changes at once. Icons: see below. More themes, fonts and sizes are in Settings → Looks |
| 4 of 5 | *Container images* | Only when podman or docker is found (`[preview] container` not `"off"`). One line on what it does: some previews run in container images that Coxswain downloads; checking sends only the image's name to its registry (`docker.io`, `ghcr.io`), and an update removes the old copy | Choose *Off* (the default), *Check weekly, then ask me*, *Weekly* or *Monthly* for *Keep images up to date*, and tick *Remove images not used for 90 days* ([Containers](../previews/containers.md#keeping-images-up-to-date)). Terminal app: **Space** or **←** **→** on the row |
| 4 | *Privacy* | "Nothing leaves this machine unless you turn it on." The update check (at start and then once a day, to GitHub: `api.github.com`, or the file of the channel your copy came from) and the list of what can leave the machine with the settings as they are now; then a line that viewers you do not need can be turned off ([Modules](../customise/modules.md)) | Switch the update check off or on; **Choose modules** (desktop app) opens Settings at *Modules*, the terminal app names Settings → *Modules*; *Done* closes the guide |

![the desktop app's first-run guide at Container images · 4 of 5: the four choices Off, Check weekly, then ask me, Weekly, Monthly, the 90-day box and the line on what is sent](../screenshots/guide-images.png)

![the terminal app's first-run guide at Container images · 4 of 5 in Classic blue: the row Keep images up to date with its choice, the 90-day row and the line on what is sent](../screenshots/guide-images-tui.png)

**Icons (step 3).** The file and git icons need a Nerd Font in the terminal; the desktop app brings its own.

- The desktop app needs none: it comes with *Symbols Nerd Font Mono* and draws the icons with it
  when no Nerd Font is installed (fontconfig on FreeBSD and Linux, the font folders on macOS and
  Windows are looked at). The step says which: *A Nerd Font is installed: …* or *No Nerd Font is
  installed: the icons are drawn with the symbol font that comes with Coxswain.* **Use plain
  characters** is beside it.
- The terminal app cannot see the terminal's font, so it shows a folder and a file icon and asks
  whether you see them. If they are boxes or question marks, switch *Icons and git glyphs* to
  *Plain characters (ASCII)* on that row. Where Coxswain knows a package for a Nerd Font, a row
  shows its install line; **Space** copies it. If you skip the guide before this step, or
  use only the desktop app's, the terminal app's status line asks once instead ([Glyphs and fonts](../customise/glyphs-and-fonts.md)).

Coxswain never runs an install line; it only shows it and copies it.

## Keys

| Key | Desktop app | Terminal app |
|---|---|---|
| **Enter** | Next step; *Done* on the last | Next step; closes on the last |
| **Esc** | Skips the rest (closes the guide) | Skips the rest |
| **Backspace** | Back one step | Back one step |
| **↑** **↓** | – (use the mouse or Tab between fields) | Choose a row of the step |
| **Space**, **←** **→** | – | Change the row: the next level, theme, language; flip the icons or the update check; copy an install line |

The desktop app also has **Skip**, **Back** and **Next** (*Done* on the last step) buttons, and **×** in
the title bar. The key line at the bottom says the keys: "Enter next · Esc skip" in the desktop
app, "↑↓ choose · Space change · Enter next · Backspace back · Esc skip" in the terminal app.

## Opening it again

| Where | Desktop app | Terminal app |
|---|---|---|
| Help | **F1**, then **Show the guide again** at the top | **F1**, then **G** |
| Settings | Settings → *Overview* → **Show the guide again** | **F12** (Settings) → *Overview* → *Show the guide again* (**Enter** or **Space**) |

## How the two apps differ

| | Desktop app | Terminal app |
|---|---|---|
| Shape | A dialog over the window, with buttons | Full screen, in the panel colours |
| Themes | `[gui] theme` (the desktop app's own) | `theme` (the terminal app's own) |
| Nerd Font | Looked for; its own symbol font is used when none is found, with plain characters beside it | Shown for you to judge, with plain characters a key away |
| Search setup | Opens over the guide and comes back to step 2 | Runs `coxswain --setup-search` in the terminal and comes back to step 2 |

## What it writes

| What you change | Written to |
|---|---|
| Search level | `[search] text`, `meaning`, `ask_model` |
| Theme | `[gui] theme` (desktop), `theme` (terminal) |
| Language | `language` |
| Icons | `glyphs = "ascii"` or `"nerd"` |
| Container images (when shown) | `[preview] image_updates` (`off`, `ask`, `weekly`, `monthly`), `[preview] image_prune` |
| Update check | `check_updates` |

Your comments in `config.toml` are kept. That the guide was seen is kept in `state.json` as
`guide_seen`, and that its icons were seen in the terminal app as `icons-check` among
`notices_dismissed` ([What the apps remember](session.md)).

## Questions

#### I skipped the guide. Can I get it back?

Yes: **F1**, then *Show the guide again* (desktop app) or **G** (terminal app); or Settings
(**Ctrl+,** in the desktop app, **F12** in the terminal app) → *Overview* → *Show the guide
again*.

#### Why did the guide not open after I updated to 2.0?

It is for a first start. After an update you
get what is new instead: *What's new* under Settings → *Overview* in both apps (or
`coxswain --whats-new`), [What's new in 3.0](../whats-new-3.md) and
[What's new in 2.0](../whats-new-2.md).

#### Why does the guide have a container images step on one machine and not on another?

It appears only when podman or docker is found (and `[preview] container` is not `"off"`): without
one there is nothing to keep up to date. It comes before *Privacy*, so that step lists what your
choice sends. *Off* is the default, and nothing leaves the machine until you choose otherwise.

#### Did skipping change anything?

No. Only the choices you made on the steps you saw are saved.

#### I chose *+ meaning* and a guide about models opened. Why?

Search by meaning needs a model: the
built-in one (downloaded once, 465 MB) or one on a server such as Ollama. The setup guide
chooses it with you; closing it brings you back to step 2. See [Smart search in a few
minutes](../search/setup.md).

#### Why are the icons boxes in the terminal app?

Your terminal's font has no Nerd Font symbols. Choose
*Plain characters* in step 3, or install a Nerd Font and choose it in your terminal's settings.
If you skipped the guide before that step, the status line asks about it once, with the same two
ways out. The desktop app
has its own symbol font and shows no boxes.
See [Glyphs and fonts](../customise/glyphs-and-fonts.md).

#### Does the guide send anything anywhere?

No. The container images step, when shown, sends nothing itself: it only saves your choice. The last step only shows what could leave the machine,
lets you switch the update check, and says where viewers can be turned off (**Choose modules**
in the desktop app opens Settings at *Modules*).

---
[← Previous: Panels and keys](README.md) · [Next: The screen →](the-screen.md)
