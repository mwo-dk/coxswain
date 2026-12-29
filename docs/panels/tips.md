[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# Feature tips

Now and then, Coxswain tells you about a feature you have not used yet: one line on the status
line, with the key that does it. It comes at most once a day, only when you have been idle for a
while. It opens nothing, takes no key and never has the focus. Both apps have it.

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [When a tip comes](#when-a-tip-comes)
- [What is noted](#what-is-noted)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

Nothing to start: a tip shows up by itself. Go on typing when you like: the next key takes the
tip away and does what it always does.

| You want to | Desktop app | Terminal app |
|---|---|---|
| Read the tip whole | Click it, or **F12**: *Settings → Overview*, under *Tip* | **F12**: *Settings → Overview*, the row under *Tip* |
| Read more about the feature | **Read more** there: F1 → Features at it | **Enter** on the row; **Esc** goes back to Settings |
| Never see this tip again | **Don't show again** | **D** on the row |
| Stop all tips | **No more tips** | **N** on the row |
| Put it away for now | **×** beside it, or any key | Any key |

Overview keeps the latest tip until the next one comes or you silence it. Tips are on by default.

## What you see

![The desktop app in Nord with the folder rocket open; at the right of the command line row the tip Tip: Space: where the space goes (Alt+U) as a pale blue button, its × and the Settings button beside it](../screenshots/tips-gui.png)

**Desktop app:** a button at the right of the command line row, where
[a problem with search](notices.md#what-you-see) shows too: *Tip: Undo (Ctrl+Z)*, with **×**
beside it. Its tooltip says *F12: read it, silence it or turn the tips off*, with your key for
Settings. It gives way to everything else that line says: while a message, a copy's progress or an
update is there, or a dialog is open, the tip is not.

![The terminal app in Classic blue: two panels, rocket and the home folder, and under them on the status line the tip Tip: Space: where the space goes (Alt+U) · F12: read it, silence it or turn the tips off, above the F-key bar](../screenshots/tips-tui.png)

**Terminal app:** the same on the status line, the key for Settings after it: *Tip: Undo (Ctrl+Z) ·
F12: read it, silence it or turn the tips off*.

![Settings at Overview in the desktop app: Finding files, Previews, Looks and Privacy and updates with what each is set to, Set up… and Show the guide again, then the section Tip with Space: where the space goes and its key Alt+U, the feature's line from F1 → Features, and Read more, Don't show again and No more tips; What's new below](../screenshots/tips-overview.png)

**Settings → Overview**, under *Tip*: the feature's name, its key as your keymap has it, its line
from [F1 → Features](features.md) and the three choices. An action with no key of its own is named
with where **F9** has it: *F9 → Disk use*.

## When a tip comes

After about 20 seconds without a key or a mouse move, at most once in 24 hours, and not before
[the first-run guide](first-run.md) has been gone through or skipped. It does not come while a
dialog is open, a copy or any other work runs, a command or a quick search is being typed, the
status line says something, or in the file picker (`--pick`). The desktop app also waits while its
window is not in front, and while the preview shows a PDF or a rendered document, where it cannot
tell reading from being away.

The tips are a list of about forty picked by hand, the most useful first, none of the basics. A tip
is left out when

- you have used the feature, by its key or from a menu;
- you silenced it;
- this app does not have it: colour tags and the sidebar are the desktop app's;
- what it needs is not here: the git tips need git and that the last repository you were in is a
  git one, *Convert video or audio* ffmpeg, *Ask* a chat model set up.

Each comes once before any comes again.

## What is noted

For each action (*Copy*, *Find* …) that it has run, by its key or from **F9** or the action menu:
once by key is enough, and from a menu how many times, until the hint that names its key has been
shown ([Hints](action-menu.md#hints-on-the-status-line) have used this since 2.37.0). Never on which
file, and not when. For each hint how often it was shown, and for each tip when it was last shown.

It is in `state.json` on this machine, under `hints_shown`, and is never sent anywhere. *Settings →
Behaviour → Show the hints again* (desktop app) or `coxswain --hints reset` clears all of it: the hints
show again, and tips can come about what you used before. What you silenced stays silenced. With
both `hints = false` and `tips = false` nothing new is noted.

A click on a button is not noted, so a tip can come for something you do with the mouse.

## Settings and config.toml

| Setting (Settings → Behaviour) | `config.toml` | Default | Does |
|---|---|---|---|
| *Show feature tips* | `tips = true` | `true` | Off: no tip comes. **No more tips** turns it off |
| *Silenced tips* | – | – | The tips you chose *Don't show again* for; *Show again* (the desktop app's button, **Delete** in the terminal app) lets one come back |

A silenced tip is remembered in `state.json`, with the notices you dismissed. When one of these
cannot be saved, Settings says why and nothing changes; a tip that cannot be noted as shown does not
come at all.

## In the terminal app

All of it, as above. A terminal does not say whether its window is in front, so a tip can come
while you look at another one; it waits on the status line until the next key.

## Questions

#### How do I stop the tips?

**F12**, then under *Tip* in *Overview* **Don't show again** (**D** in the terminal app) for that one,
or **No more tips** (**N**) for all, which sets `tips = false`. Later, *Settings → Behaviour → Show
feature tips* turns them off and on, and lists the silenced ones, each with *Show again*.

#### How does Coxswain know what I have used?

It notes which actions have run in `state.json` on this machine, as
[What is noted](#what-is-noted) says. Nothing is sent anywhere.

#### A tip went before I had read it. Where is it?

Under *Settings → Overview* (**F12**), until the next one comes.

#### Why did no tip come?

It is at most one a day, after 20 idle seconds, and [gives way](#when-a-tip-comes) to everything
else. None comes with `tips = false`, when every feature in the list is used or silenced, or when
`state.json` cannot be written.

#### Does *Show the hints again* bring the tips back?

It clears which actions you have run and which tips were shown, so the tips start from the first
again. Those you silenced stay silenced: *Settings → Behaviour* lists them, each with *Show
again*.

---
[← Previous: What can I do with this?](action-menu.md) · [Next: What the apps remember →](session.md)
