[← README](../../README.md) · [Docs index](../README.md) · [Customising](README.md)

# Glyphs and fonts

Coxswain marks files, folders and git states with small symbols, *glyphs*, from a Nerd Font: a
folder icon, a pencil for a modified file, a branch symbol before the branch name. In a terminal without a Nerd Font they show as
empty boxes, so you can switch to plain characters or set your own; the desktop app brings its own symbol font. In the desktop app you also
choose the interface font, the monospaced font, the icon font and the text size.

![The terminal app in Classic blue (NC) with glyphs = "ascii" in ~/projects/rocket: no file icons, folders marked with /, git marks ~ ? and . in the left column, and the git line reading git: master ^1 +1 ~1 ?2 $1](../screenshots/customise-glyphs.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Your own glyph set](#your-own-glyph-set)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

**Nerd Font or plain characters:**

| | Desktop app | Terminal app |
|---|---|---|
| Choose | Settings (**Ctrl+,**) → *Looks* → *Icons and git glyphs*: *Nerd Font* or *Plain characters (ASCII)* | **F12** → *Looks* → *Icons and git glyphs* (changes at once), or `glyphs = "ascii"` in `config.toml` |
| On the first start | The [first-run guide](../panels/first-run.md)'s *Looks* step looks for a Nerd Font. Found: *A Nerd Font is installed: files and folders show their icons.* Not found: *No Nerd Font is installed: the icons are drawn with the symbol font that comes with Coxswain.* A **Use plain characters** button sits beside either line | The same step shows a folder and a file glyph: *A folder and a file? If you see boxes or question marks, use plain characters.* **Space** switches; the install line, where there is one, is a row of its own that **Space** copies |
| Needs for Nerd Font | Nothing: a Nerd Font installed and named in *Icon font* comes first, and the symbol font that comes with the app ([below](#the-symbol-font-that-comes-with-the-desktop-app)) draws what it lacks | A Nerd Font as the terminal's own font |

**The terminal app asks once, if you have not seen the icons in the guide.** The terminal draws in
its own font, which Coxswain cannot see. A new user sees the two icons in the first-run guide and
is not asked again. Anyone else whose `config.toml` has no `glyphs` line (who had Coxswain before,
skipped the guide before its *Looks* step, or went through it in the desktop app only) gets the
question on the status line:
*Icons: do you see a folder and a file (   )? If boxes show, choose plain characters in Settings
(F12) → Looks → Icons and git glyphs, or install a Nerd Font and set it as the terminal's font.*
Where Coxswain knows a package for a Nerd Font, the install line follows, for you to copy and run
(Coxswain never runs it). It is shown once and not again; **F12** → *Looks* is always there. It waits while you type on the
command line, and [pick mode](../reference/pick-mode.md) never asks.

## The symbol font that comes with the desktop app

The desktop app carries *Symbols Nerd Font Mono* (Nerd Fonts v3.5.1, 2.6 MB, unmodified) and
draws file icons and git glyphs with it when no font in *Icon font* has them, so a machine with no
Nerd Font shows icons, not boxes. A font you list in *Icon font* still comes first. Its licence is
the Nerd Fonts project's (OFL 1.1 for the patched fonts, MIT for its code); the icon sets inside it
keep their own (Font Awesome and Codicons CC BY 4.0, Material Design icons Apache-2.0, Weather
Icons and Pomicons OFL 1.1, Font Logos the Unlicense, the rest MIT), all in the
[notices](../reference/bills-of-materials.md).

**Fonts and size (desktop app):**

1. Press **Ctrl+,** and choose *Looks*.
2. *Text size*: a number from 9 to 28 (pixels). The rows grow with it. *Row height*: 1.2 to 3
   times the text size.
3. *Font*, *Monospaced font*, *Icon font*: CSS font lists, such as
   `'JetBrains Mono', Menlo, monospace`. The first font in the list that is installed is used.
4. Leave the field (or press **Enter**) and the window re-draws with it.

**Your own glyphs:** a `[glyph_set]` table in `config.toml`; see [below](#your-own-glyph-set).

## What you see

| Glyph | Nerd Font (code point) | ASCII | Where |
|---|---|---|---|
| `branch` | U+E0A0 | `git:` | Start of the git line, before the branch name; in a Jujutsu or Mercurial repository `git` in it becomes `jj` or `hg` (`jj:`, `hg:`), or the name follows a glyph without it |
| `ahead`, `behind` | `↑`, `↓` | `^`, `v` | The git line: commits ahead of and behind upstream |
| `staged` | U+F046 | `+` | The git line; next to a file that is added |
| `modified` | U+F044 | `~` | The git line; next to a changed file |
| `deleted` | U+F014 | `-` | The git line; next to a deleted file |
| `untracked` | U+F128 | `?` | The git line; next to a new file git does not know |
| `renamed` | U+F45A | `>` | Next to a renamed file |
| `conflict` | U+F071 | `!` | The git line; next to a file with a merge conflict |
| `ignored` | U+F070 | `.` | Next to an ignored file or folder |
| `stash` | U+EB4B | `$` | The git line: stashes |
| `clean` | U+F00C | `=` | The git line, when nothing is changed |
| `cloud` | U+F0C2 | `*` | After the name of a file only in the cloud, not downloaded ([Cloud files](../search/cloud-files.md)) |
| `folder`, `file`, `symlink` | U+F07B, U+F15B, U+F0C1 | `/`, ` `, `@` | Kept in the set, but not used at present (see the questions) |

Each git state has its own colour from the theme's `git_…` [slots](own-theme.md#the-colour-slots).
More on the git line and the marks: [Git in the panels](../panels/git.md).

**File icons** (a Rust crab for `Cargo.toml`, a picture for `.png`, a folder) come from a
separate list by file type, always from the Nerd Font:

- In the **terminal app**, `glyphs = "ascii"` turns them off: names start after two spaces.
- In the **desktop app** they stay, drawn in the *Icon font*; *Plain characters (ASCII)* changes
  the git glyphs and the git line only.

**Fonts in the desktop app:**

| Setting | Used for | Default |
|---|---|---|
| *Font* | The interface: lists, sidebar, dialogs, in the `modern` look | `Inter, 'Segoe UI Variable', 'Segoe UI', system-ui, -apple-system, 'Noto Sans', sans-serif` |
| *Monospaced font* | The command line, code and text in the preview; everything in Cyber and NC | `'JetBrains Mono', 'Cascadia Code', 'MesloLGS Nerd Font', Menlo, Consolas, monospace` |
| *Icon font* | File icons and git glyphs | `'Symbols Nerd Font Mono', 'JetBrainsMono Nerd Font', 'MesloLGS Nerd Font', 'MesloLGM Nerd Font Mono', 'FiraCode Nerd Font', 'CaskaydiaCove Nerd Font', 'Hack Nerd Font', monospace` |
| *Text size* | Everything; the row height is the size times `line_height` | `13` |

The Windows and Mac themes, Cyber and NC bring their own interface font and put it over *Font*
([Looks](looks.md)); under them Settings greys out *Font* and says, for example, *Cyber draws
its text in a font of its own: the font above applies to the other themes.*

After any of these fonts come Persian, Armenian and Georgian fonts (Vazirmatn, Noto Sans Arabic,
Noto Sans Armenian, Noto Sans Georgian, Sylfaen, …), then Chinese, Japanese and Korean ones
(Hiragino Sans, Yu Gothic, Noto Sans CJK, Malgun Gothic, PingFang, Microsoft JhengHei, Microsoft
YaHei, …), so file names and texts in those letters are
drawn even when the chosen font lacks them; see
[Persian, Armenian and Georgian](languages.md#persian-armenian-and-georgian) and
[Chinese, Japanese and Korean](languages.md#chinese-japanese-and-korean).

## Your own glyph set

Give `[glyph_set]` the glyphs you want. It replaces `glyphs` in both apps; a glyph you leave out
takes the Nerd Font one. This is the ASCII set, to start from:

```toml
[glyph_set]
branch = "git:"
ahead = "^"
behind = "v"
staged = "+"
modified = "~"
untracked = "?"
deleted = "-"
renamed = ">"
conflict = "!"
ignored = "."
stash = "$"
clean = "="
folder = "/"
file = " "
symlink = "@"
cloud = "*"
```

A glyph can be any text, also an emoji or a word. The git line takes any length, but the mark
next to a file has two cells in the terminal app, and a longer one is cut with `…`, so keep
the file marks (`staged` to `ignored`) to one character.

## Settings and config.toml

| Settings item | Key | Type, default | Used by |
|---|---|---|---|
| *Icons and git glyphs* | `glyphs` | `"nerd"` or `"ascii"`, `"nerd"` | Both apps |
| none | `[glyph_set]` | a table of the glyphs above; none | Both apps |
| *Text size* | `[gui] font_size` | number, `13` | Desktop app |
| *Row height* | `[gui] line_height` | number, `1.9` (row height as a multiple of the size) | Desktop app |
| *Font* | `[gui] font` | CSS font list | Desktop app |
| *Monospaced font* | `[gui] mono_font` | CSS font list | Desktop app |
| *Icon font* | `[gui] icon_font` | CSS font list | Desktop app |

## In the terminal app

The terminal app draws in the terminal's own font and size: set those in your terminal. For Nerd
Font glyphs and file icons, the terminal's font must be a Nerd Font (for example *JetBrainsMono
Nerd Font*), or one with a Nerd Font set as fallback. Otherwise use `glyphs = "ascii"`, which
replaces the file icons with `/` for folders and `@` for links (both apps). `glyphs` and `[glyph_set]` are read when it starts.

## Questions

#### The icons are empty boxes.

The terminal's font is not a Nerd Font (terminal app): install one, for example *Symbols Nerd Font
Mono*, and set it as the terminal's font, or choose *Plain characters (ASCII)*. The terminal app
shows the two icons once, in its first-run guide or on its status line (see above). The desktop app does not need one: it draws the icons with
the symbol font that comes with it, after every font in *Icon font*, so boxes there are not
expected: report them as a bug.

The lines that install a Nerd Font, as the first-run guide offers them: `pkg install nerd-fonts`
(FreeBSD), `pkgin install nerd-fonts-Symbols` (NetBSD), `pkg_add symbolsonly-nerd-fonts` (OpenBSD), `sudo pacman -S ttf-nerd-fonts-symbols` (Arch), `brew install --cask
font-symbols-only-nerd-font` (macOS). Elsewhere get one from nerdfonts.com (*Symbols Nerd Font*
is enough).

#### I chose Plain characters (ASCII) and the desktop app still shows file icons.

In the desktop app that choice changes the git glyphs and the git line; file icons always come
from the *Icon font*, then the symbol font that comes with the app. The terminal app drops file icons with `glyphs = "ascii"`.

#### Why is the font I picked not used?

The theme brings its own: the Windows and Mac themes use the fonts of their era (Tahoma, Segoe
UI, Chicago, Lucida Grande …, or the nearest your system has), and Cyber and NC use the
*Monospaced font* for everything. *Font* applies to Dark, Light, Nord and Tokyo Night, and to
your own themes with `look = "modern"`. Also check the name: a font list is CSS, so a name with
spaces needs quotes, `'Fira Sans', sans-serif`.

#### Can I make the rows less tall?

Yes: *Row height* in Settings → *Looks* (1.2 to 3), or `line_height` under `[gui]`, for example
`line_height = 1.5`. The row is the text size times this number, 13 × 1.9 = 25 pixels by default.
Settings applies it at once; after changing the file by hand, restart the desktop app.

#### How do I make everything bigger?

*Text size* in Settings → *Looks*, up to 28. The rows, lists and dialogs grow with it, since the row
height follows the size.

#### What do `folder`, `file` and `symlink` in `[glyph_set]` do?

With `glyphs = "ascii"` or a `[glyph_set]` of your own, every folder gets the `folder` glyph,
every symbolic link the `symlink` glyph and every other file the `file` glyph, in both apps,
in place of the Nerd Font icon per kind of file. (Symbolic links also show in the `symlink`
colour and, in the terminal app, with `->` and their target on the info line under the panel.)

#### Does the terminal app use the desktop app's fonts?

No. `[gui] font`, `mono_font`, `icon_font` and `font_size` are the desktop app's; a terminal
has one font and one size, set in the terminal.

---
[← Previous: Changing keys](keys.md) · [Next: Reference →](../reference/README.md)
