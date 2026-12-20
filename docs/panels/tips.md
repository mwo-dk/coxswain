[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# Feature tips

Now and then, Coxswain tells you about a feature you have not used yet, with its keys and a way
to read more. A tip comes at most once a day, only when you have been idle for a while and
never over a dialog, a running copy or command, or a window that is not in front. Both apps do it, from the same texts as
[F1 → Features](features.md).

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [What counts as used](#what-counts-as-used)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

Nothing to start: a tip shows up by itself after about 20 seconds without a key or a mouse
move, at most once in 24 hours, and not on the very first start, where
[the first-run guide](first-run.md) comes first. Each tip is about a feature none of whose
keys you have used.

| You want to | Desktop app | Terminal app |
|---|---|---|
| Read more about the feature | **Read more**: opens F1 → Features at it | **Enter** |
| Never see this tip again | **Don't show again** | **D** |
| Stop all tips | **No more tips** | **N** |
| Close it for now | **×** | **Esc** |

Every feature comes up once before any comes again. Tips are on by default.

## What you see

In the desktop app a small card appears at the bottom right: the feature's title, its line from
F1 → Features, its keys as your keymap has them (*Copy: F5*), and the three buttons.

In the terminal app a dialog titled *Tip* shows the same, with *Keys:* under the line and the
keys of the buttons along the bottom: *Enter Read more · D Don't show again · N No more
tips · Esc Close*.

## What counts as used

Coxswain counts, in `state.json` on this machine, each action you run by its key or from F9 or
the action menu. A feature is used when one of its keys has run. A click on a button does not
count, so a tip can come for something you do with the mouse. Nothing is sent anywhere. *Show the
hints again* (below) does not reset the count.

## Settings and config.toml

| Setting (Settings → Behaviour) | `config.toml` | Default | Does |
|---|---|---|---|
| *Show feature tips* | `tips = true` | `true` | Off: no tip comes. **No more tips** on a tip turns it off |
| *Silenced tips* | – | – | The tips you chose *Don't show again* for; *Show again* (the desktop app's button, **Delete** in the terminal app) lets one come back |

A silenced tip is remembered in `state.json`, with the notices you dismissed.

## In the terminal app

Settings → Behaviour lists the silenced tips under *Show feature tips*; **Delete** on one shows
it again. The tip dialog opens only on the panels, never while another dialog is open.

## Questions

#### How do I stop the tips?

On a tip, **Don't show again** (**D**) silences that one; **No more tips** (**N**) turns
all of them off by setting `tips = false`. *Settings → Behaviour → Show feature tips* turns
them on again, and lists the silenced ones, each with *Show again*.

#### How does Coxswain know what I have used?

It counts the actions you run, by key or from a menu, in `state.json` on this machine. Nothing
is sent anywhere.

#### Why did no tip come?

A tip waits for 20 seconds without a key or mouse move, comes at most once a day, and not on the
first start. It also stays away while a dialog is open, in the file picker (`--pick`), a copy or command runs, you are typing a command or a quick search, the desktop window is not in front, when `tips = false`, and when every
feature with a key is used or silenced.

#### Does *Show the hints again* bring the tips back?

No. That button and `coxswain --hints reset` reset the [hints](action-menu.md#hints-on-the-status-line)
only, not what you used, which tips came or what you silenced.

---
[← Previous: What can I do with this?](action-menu.md) · [Next: What the apps remember →](session.md)
