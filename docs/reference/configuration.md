[← README](../../README.md) · [Docs index](../README.md) · [Reference](README.md)

# Configuration: every key

Both apps read one TOML file, `config.toml`. Set only what you want to change; everything else
keeps its default. This page lists every key, with its type, its default, what it does, which
app reads it and which Settings item writes it.

![Settings at Looks: the last languages under their regions: The Middle East with עברית and فارسی, The Caucasus with Հայերեն and ქართული, The Americas with English (Canada), Español for eighteen countries and Français (Canada), and Asia and the Pacific with 中文（台灣） and 中文（新加坡）, then the button Suggest a better translation](../screenshots/settings-looks.png)
*Settings (**Ctrl+,** or **F12**, in either app) write single values into `config.toml`. The path is shown at the bottom: "Settings are stored in /home/demo/.config/coxswain/config.toml".*

## Contents

- [The file](#the-file)
- [Renamed in 2.0](#renamed-in-20)
- [Switches that became modules](#switches-that-became-modules)
- [Top-level keys](#top-level-keys)
- [Glyphs](#glyphs)
- [`[keys]`](#keys)
- [`[themes.<name>]`](#themesname)
- [`[[user_menu]]`](#user_menu)
- [`[search]`](#search)
- [`[preview]`](#preview)
- [`[gui]`](#gui)
- [`[git]`](#git)
- [`[archive]`](#archive)
- [`[modules]`](#modules)
- [`[chess]`](#chess)
- [What has no key](#what-has-no-key)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [An example](#an-example)
- [Questions](#questions)

## The file

| | |
|---|---|
| Where | `~/.config/coxswain/config.toml` on FreeBSD, the other BSDs, illumos and Linux (`$XDG_CONFIG_HOME/coxswain` when that is set), `~/Library/Application Support/coxswain/config.toml` on macOS, `%APPDATA%\coxswain\config.toml` on Windows. `coxswain --config-path` prints it |
| Every option with its default | `coxswain --dump-config` (redirect it to a file to start from the full list) |
| Made by | You, either app's [Settings](../customise/settings.md), or the `coxswain --meaning` flags ([Command-line flags](command-line-flags.md#--meaning)). Settings and the flags write single values and keep your comments and layout |
| Read by | Each app when it starts, and after each change made in its own Settings, which it applies at once; the [search helper](../search/helper.md) when it starts (`[search]`), which Settings restarts after a change to it. A change made in the other app, or by hand, is read at the next start |

**Mistakes.** A mistake costs only the setting it is in. A line that is not valid TOML, a
value of the wrong type (`show_hidden = "yes"`), a key name that does not exist (`"Ctlr+P"`)
or a key bound to a second action is left out, that setting keeps its default, and every other
setting is used as you wrote it:

- **The terminal app** starts with a dialog, *Mistakes in config.toml*, that names each one by
  its line: *config.toml line 12: `theme` must be text. That setting keeps its default until
  it is mended.* **Enter** opens `config.toml` at the first one's line, in your editor (or the
  built-in one); **Esc** closes the dialog.
- **The desktop app** says the first one in its status line, as a button that opens
  `config.toml` at that line (in your `editor`, or with the desktop's default); every one is
  listed under *Settings → What's new*, each with an *Open config.toml at line …* button.
- A broken table header (`[search` without its `]`) costs that whole table; a line that is not
  valid TOML costs only itself. An array or a multi-line string left open costs the lines from
  it down to where the file reads again, named once.
- Settings never save a change that would add a mistake; while a mistake of your own is still
  in the file, they save the rest and leave that line as it is.
- The [search helper](../search/helper.md) reads the file the same way, so a key bound twice
  does not make it read the folders you left out.
- Only a file that cannot be read at all (no permission) stops the terminal app (exit status 2)
  and starts the desktop app with every default.

![The terminal app at start with the dialog Mistakes in config.toml over the panels: config.toml line 2: `theme` must be text, and line 7: `search.max_results` must be a number, each keeping its default until it is mended; under them Enter Open config.toml at line 2 · Esc Close](../screenshots/tui-config-mistakes.png)

**An action this version does not know** in `[keys]`, from a newer Coxswain (a config shared
between machines, or a version gone back to) or misspelt, is left out and stays in the file,
and both apps start. A notice names it once: *config.toml gives keys to actions this version
does not know, so they are left out: chess*. In the terminal app it is on the status line, in
the desktop app under *Settings → What's new*.

An unknown top-level or table key (a typo such as `show_hiden = false`) is ignored without a word.

## Renamed in 2.0

Coxswain 2.0 gave a few keys the words the apps use: *mark*, not select; *folder*, not
directory; and the name index's folders the names Settings shows.

| Table | 1.x | 2.0 |
|---|---|---|
| `[keys]` | `select_group` | `mark_group` |
| `[keys]` | `unselect_group` | `unmark_group` |
| `[keys]` | `invert_selection` | `invert_marks` |
| `[keys]` | `mkdir` | `new_folder` |
| `[keys]` | `dir_sizes` | `folder_sizes` |
| `[search]` | `roots` | `name_roots` |
| `[search]` | `exclude` | `name_exclude` |

**What happens on the first start of 2.0.** Both apps rewrite `config.toml` once, before they
read it: each old key gets its new name in the same place, with its value and its comments.
Where the new name is there already, it wins and the old line goes. A notice then lists what
changed: *Coxswain updated config.toml for this version, your comments kept: [keys] mkdir →
new_folder, [search] exclude → name_exclude.* The desktop app shows it under *Settings →
Overview* (**Show me** opens *Keys*), the terminal app once in the status line. A file kept as a link (with your dotfiles)
is rewritten where the link points.

**When the file cannot be written** (read-only, owned by another user), nothing is changed and
the app prints on the terminal it was started from which keys to rename by hand:
`coxswain: config.toml could not be updated (…/config.toml: Permission denied (os error 13)). Make these changes
yourself: [keys] mkdir → new_folder.` The old names are not read any more: an old action name in
`[keys]` is an action this version does not know, left out with a notice; an old `roots` or
`exclude` in `[search]` is ignored, like any unknown key.

## Switches that became modules

Three switches each turned one viewer off. They are [modules](#modules) now, and the keys are
gone:

| Was | Now |
|---|---|
| `bom_viewer` (top level) | `"bom"` in `[modules] off` |
| `provenance_viewer` (top level) | `"provenance"` in `[modules] off` |
| `[preview] ebooks` | `"ebooks"` in `[modules] off` |

**What happens on the first start of a version with modules.** Both apps rewrite `config.toml`
once, before they read it, the same way as for 2.0 above: a switch set to `false` puts its
module in `[modules] off` (added to the list you have, or a new `[modules]` table at the end);
one set to `true` is taken out, as is one in no state at all, since every module is on by
default. Your comments and the other keys stay. The notice lists it: *Coxswain updated
config.toml for this version, your comments kept: bom_viewer = false → [modules] off =
["bom"], [preview] ebooks (removed).* E-book previews were off by default before; with no
`ebooks` line the *E-books* module is on, and a book's preview offers calibre (to install, or
its image to download after a click) ([E-books](../previews/ebooks.md#the-e-books-module)).

## Top-level keys

| Key | Type | Default | Does | Read by |
|---|---|---|---|---|
| `language` | string | `"auto"` | `"auto"` follows the system; or a code: `en-GB`, `en-AU`, `en-CA`, `en-NZ`, `da`, `nb`, `nn`, `sv`, `fi`, `et`, `lv`, `lt`, `de`, `de-AT`, `de-CH`, `fr`, `fr-BE`, `fr-CA`, `fr-CH`, `it`, `it-CH`, `nl`, `nl-BE`, `es-AR`, `es-BO`, `es-CL`, `es-CO`, `es-CR`, `es-CU`, `es-EC`, `es-SV`, `es-GT`, `es-HN`, `es-MX`, `es-NI`, `es-PA`, `es-PE`, `es-PR`, `es-DO`, `es-UY`, `es-VE`, `ca`, `eu`, `he`, `pl`, `cs`, `uk`, `ru`, `el`, `fa`, `hy`, `ka`, `ja`, `ko` ([Languages](../customise/languages.md)) | Both |
| `theme` | string | `"nc"` | The terminal app's theme: a built-in name or one of your `[themes.<name>]` ([Themes](../customise/themes.md)). The desktop app's is `[gui] theme` | Terminal |
| `glyphs` | string | `"nerd"` | `"nerd"` for Nerd Font glyphs, `"ascii"` for plain characters | Both |
| `glyph_set` | table | none | Your own glyphs; see [Glyphs](#glyphs). When set, it wins over `glyphs` | Both |
| `show_hidden` | bool | `true` | Show hidden files at start; **Alt+.** switches | Both |
| `folder_sizes` | bool | `true` | Measure folders in the background. The desktop app starts from it, then keeps its own switch ([Folder sizes](../panels/folder-sizes.md)) | Both |
| `editor` | string | none | The program for **F4**. Terminal app: else `$VISUAL`, `$EDITOR`, else the [built-in editor](../commands/editor.md). Desktop app: else the default application ([View and edit](../commands/view-and-edit.md)) | Both |
| `viewer` | string | none | A program for the terminal app's **F3**; unset, the [built-in viewer](../commands/view-and-edit.md#the-built-in-viewer) | Terminal |
| `terminal` | string | none | The terminal *Open a terminal here* (**F2**, **t**) and *Open in your git tool* open: a name as Settings lists it (`"ghostty"`, `"kitty"`, `"iterm2"`, `"wt"`, `"pwsh"`) or a command, `{dir}` being the folder (`"footclient -D {dir}"`). Unset: Terminal on a Mac, Windows' *Default terminal application*, else `$TERMINAL` or the first found ([Choosing the terminal](../commands/user-menu.md#choosing-the-terminal)) | Both |
| `confirm_delete` | bool | `true` | Ask before moving to the trash, deleting, or taking something out of an archive | Both |
| `right_click` | string | unset | A right-click on a row: `"mark"` marks it (Norton Commander), `"menu"` opens the [action menu](../panels/action-menu.md); Ctrl+right-click does the other in the desktop app. Unset: the menu in the desktop app, marking in the terminal app | Both |
| `typing` | string | unset | Letters typed in a panel: `"find"` jumps to the first name that starts with them ([Quick search](../panels/quick-search.md)) and the command line is on **Ctrl+K**; `"command"` types them on the command line (Norton Commander). Unset: `"find"` in the desktop app, `"command"` in the terminal app | Both |
| `tips` | bool | `true` | Now and then, at most once a day when idle, a tip about a feature you have not used yet ([Feature tips](../panels/tips.md)) | Both |
| `hints` | bool | `true` | One short hint on the status line that fits what is under the cursor, each shown three times ([Hints](../panels/action-menu.md#hints-on-the-status-line)) | Both |
| `check_updates` | bool | `true` | Look for a newer release when the app starts, then once a day while it is open ([Update checks](updates.md)) | Both |

## Glyphs

`glyphs = "ascii"` swaps the Nerd Font glyphs for plain characters. For a set of your own, give
`[glyph_set]` the glyphs you want; a missing one takes the Nerd Font default:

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

These are the ASCII set. The first twelve are [git](../panels/git.md); `folder`, `file`,
`symlink` and `cloud` (a file only in the cloud, not downloaded) mark entries. More:
[Glyphs and fonts](../customise/glyphs-and-fonts.md).

## `[keys]`

Action → the keys that run it, as a list of strings:

```toml
[keys]
quit = ["F10", "Ctrl+Q"]    # listing an action replaces its default keys
search = ["Ctrl+P"]
tag = []                    # [] unbinds it
```

The key names, the rules (a key bound to two actions is refused, a plain character works only
while the command line is empty, a bound Alt+letter is no longer a quick search …) and every
action with its default keys: [Changing keys](../customise/keys.md) ([key names](../customise/keys.md#key-names),
[rules](../customise/keys.md#rules), [the actions](../customise/keys.md#the-actions)). What
each action does: [Every default key](../panels/keys.md).

Keys inside dialogs (Enter, Esc, Tab and Shift+Tab in Find, the digits in *Colour tag*) are fixed.

## `[themes.<name>]`

Your own colour themes, one table per theme, with a `look`, `crt` (`true` or `false`, default
`false`: the desktop app's tube, scanlines and a glow over any look; the terminal app ignores it,
[The tube](../customise/looks.md#the-tube)) and up to 33 colour slots, each a table with `fg`,
`bg` (a colour name or `#rrggbb`) and `bold`. A slot you leave out keeps the NC theme's colour. A table named like a built-in theme (`[themes.nord]`) replaces that theme
whole: its unset slots then come from NC too, not from the built-in Nord. See
[Your own theme and the colour slots](../customise/own-theme.md).

```toml
[themes.harbour]
look = "modern"
[themes.harbour.panel]
fg = "#e0e0e0"
bg = "#101820"
```

## `[[user_menu]]`

The entries of **F2**, one table each:

| Key | Type | Default | Does |
|---|---|---|---|
| `key` | string | – | The key that picks it in the menu |
| `label` | string | – | What the menu shows |
| `command` | string | – | The shell command; `%f` the file, `%d` the folder, `%s` the marked files (or the file), `%%` a `%`, all shell-quoted |
| `wait` | bool | `false` | Terminal app: wait for Enter afterwards. Desktop app: show the output even when there is none |
| `when` | `"file"` or `"git"` | – | Offer it only with the cursor on a file, or only in a git repository |

Without any entries the menu has *Open a terminal here* (**t**), *SHA-256 of the file* (**h**)
and *git status* (**s**), each with the commands of the system and only where it fits. Your
entries replace all three; **F2**, **+** opens this section in your editor. See
[The user menu](../commands/user-menu.md).

## `[search]`

Read by the [search helper](../search/helper.md) when it starts; Settings and the `--meaning`
flags start a new one.

| Key | Type | Default | Does |
|---|---|---|---|
| `name_roots` | list of paths | `[]` | The folders in the name index (1.x: `roots`). Empty: `/` everywhere but Windows (FreeBSD, the other BSDs, illumos, Linux, macOS), every fixed drive on Windows |
| `name_exclude` | list of strings | `["/proc", "/sys", "/dev", "/run", "/tmp/.X11-unix"]` | Left out of the name index: a path skips that tree, a bare name skips every folder of that name (1.x: `exclude`). On the BSDs `["/proc", "/dev", "/tmp/.X11-unix"]`, on illumos `["/proc", "/dev", "/devices", "/system", "/tmp/.X11-unix"]`: the trees each system's kernel makes up |
| `max_results` | number | `10000` | Most name hits per search (the desktop app shows 500 at most) |
| `background` | string | `"idle"` | When the search helper reads what has piled up: `"idle"` (once other programs leave the machine alone), `"gentle"` (all the time, with rests) or `"full"` (without rests) ([Reading when the machine is idle](../search/idle-reading.md)) |
| `watch` | bool | `true` | Follow changes live with the file watcher; `false`: only the hourly rebuild |
| `text` | bool | `true` | Keep the text of files, for Find's *In files* group ([Text in files](../search/text.md)) |
| `text_roots` | list of paths | `[]` | The folders whose files are read. Empty: your home folder ([Choosing the folders](../search/folders.md)) |
| `text_exclude` | list of strings | `["node_modules", "target", "build", "dist", "out", "obj", "vendor", "__pycache__", "Trash"]` | Folder names left out of reading, wherever they are. Hidden folders and folders with a `.nosearch` file always are |
| `names_only` | list of paths | `[]` | Folders found by name and counted in sizes, never read |
| `cloud` | string | `"local-only"` | Files only in OneDrive, Dropbox, Google Drive, Proton Drive, iCloud or a cloud mount: `"local-only"` finds them by name and never reads (downloads) them; `"all"` reads them ([Cloud files](../search/cloud-files.md)) |
| `cloud_read` | list of paths | `[]` | Cloud folders whose online-only files are read anyway |
| `whisper` | bool | `false` | Transcribe the speech of recordings and videos you choose with Whisper, in the background; the model is downloaded from Hugging Face, or your `model_mirror`, when turned on ([Transcripts of speech](../search/transcripts.md)) |
| `whisper_model` | string | `""` | The Whisper model: `"tiny"`, `"base"`, `"small"`, `"large-v3-turbo"`; empty: the one this machine runs well; or `"owner/repository/file.bin"`, a whisper.cpp file on Hugging Face ([Transcripts](../search/transcripts.md#the-model)) |
| `tika` | bool | `false` | Read OneNote, XPS, CHM, Outlook data files and other formats no reader here knows with Apache Tika, in a container without network; pulls `images.tika` (about 190 MB) when turned on ([Other formats with Apache Tika](../search/tika.md)) |
| `text_max_size` | number (bytes) | `20971520` (20 MB) | Larger files are not read, except plain text, code, CSV and logs, which are read line by line up to 4 MB of text whatever their size (up to 256 MB with `long_files = "everything"`) ([Documents it reads](../search/documents.md)); a PGN, PDN, KIF, CSA or PBN file is, up to 4 MB of lines of its games ([Chess games](../previews/chess.md#finding-games), [Draughts games](../previews/draughts.md#finding-games)); an SGF file only within this limit ([Go games](../previews/go.md#finding-games)) |
| `archives` | bool | `true` | Look inside the zip, 7z and tar archives in the folders read, less caches and build output: their files are found by name and by their text ([Inside archives](../search/archives.md)) |
| `archives_everywhere` | bool | `false` | Look inside every archive the name index sees, caches and programs' folders too, for their names ([Which archives](../search/archives.md#which-archives)) |
| `meaning` | bool | `false` | Search by meaning ([Search by meaning](../search/meaning.md)) |
| `meaning_engine` | string | `"builtin"` | `"builtin"` (the downloaded model, on this machine: a Mac's GPU through Metal when it can, the CPU elsewhere), `"ollama"` (an Ollama server's `/api/embed`) or `"openai"` (any `/v1/embeddings`: Lemonade, LM Studio, llama.cpp, vLLM) ([on a server](../search/servers.md)) |
| `meaning_builtin` | string | `""` | The built-in model that makes the vectors, when it is not the one the search began with: `"owner/repository@revision"`, a model from Hugging Face downloaded in Settings or with `coxswain --meaning builtin owner/repository`. Another model makes every file's vectors again, so Settings and the command ask first; a newer download of the same repository changes nothing until it is named here ([Another model, by name](../search/meaning.md#another-model-by-name)) |
| `meaning_url` | string | `""` | The server. Empty for Ollama on this machine (`http://localhost:11434`); for `"openai"` the base URL, for example `http://localhost:8000/api/v1` |
| `meaning_model` | string | `""` | The server's embedding model, for example `bge-m3` (the Ollama suggestion) |
| `meaning_key_env` | string | `""` | The name of the environment variable that holds the server's API key. The key itself is never in this file |
| `long_files` | string | `"sample"` | What search keeps of a long file: `"sample"` (its first 4 MB of text for words, 256 passages spread over all of it for meaning) or `"everything"` (all its text, up to 256 MB, and a passage for every part of it) ([Long files](../search/long-files.md)) |
| `long_files_everything` | list of paths | `[]` | Folders whose long files are kept whole, whatever `long_files` says; the deepest folder listed in this list or the next decides ([Long files](../search/long-files.md#one-folder)) |
| `long_files_sample` | list of paths | `[]` | Folders whose long files are sampled, whatever `long_files` says |
| `model_mirror` | string | `""` | Where the built-in models (search by meaning, Ask, Whisper) are downloaded from: the address of your organisation's Hugging Face mirror or proxy (for example Artifactory or Nexus). Empty: the `HF_ENDPOINT` environment variable when it is set, else `https://huggingface.co`. Every file is checked against its SHA-256 whatever the source ([Where models come from](../search/models.md#where-models-come-from)) |
| `meaning_device` | string | `"auto"` | Where the built-in model runs: `"auto"` (a Mac's GPU through Metal when it has one whose results match the CPU's, the CPU elsewhere) or `"cpu"` (the CPU only). Only Macs have a choice ([Search by meaning](../search/meaning.md#on-a-macs-gpu)) |
| `ask_model` | string | `""` | The chat model that answers in [Ask](../search/ask.md), on the server above (Ollama on this machine with the built-in model), e.g. `qwen3:8b`; or a built-in one: a suggestion, `builtin:qwen3-1.7b`, `builtin:qwen3-4b` or `builtin:qwen3-14b`, or any GGUF file on Hugging Face as `builtin:owner/repository/file.gguf` ([Ask without a server](../search/ask-builtin.md)). Empty: Ask is not set up |
| `ask_url` | string | `""` | The address of a server that only chats (Basalt, Strata …) and answers Ask, when it is not the one that makes the vectors. Empty: the server of `meaning_url`. Changes no vector ([A chat-only server](../search/ask.md#a-chat-only-server)) |
| `ask_engine` | string | `"openai"` | What `ask_url` speaks: `"openai"` or `"ollama"`. Not used while `ask_url` is empty |
| `ask_key_env` | string | `""` | The name of the environment variable that holds `ask_url`'s API key. The key itself is never in this file |
| `ask_code_model` | string | `""` | The chat model for questions about code, on Ask's server, e.g. `qwen3-coder:30b`. Empty: Ask's own ([A model for code questions](../search/ask-code.md#a-model-for-code-questions)) |
| `ask_think` | bool | `false` | Let Ask's chat model think before it answers (Qwen3, DeepSeek-R1 …). Off: it is asked not to, so the first word comes at once ([Thinking](../search/ask.md#thinking)) |
| `ask_context` | number | `8192` (2,048 to 131,072) | The tokens a server's chat model is given: sources, question and answer together. Ollama is asked for this context (`num_ctx`); an OpenAI-style server must be set to at least as much. Not used by the built-in models ([How much it reads](../search/ask.md#how-much-it-reads)) |
| `history` | bool | `true` | Keep the history of the git, Mercurial and Jujutsu repositories in the folders read: commit messages, authors, changed paths and the names of the functions changed (git) of the newest 2000 commits of each, found by Find's words in files and by meaning ([History in search](../search/history.md)) |
| `commit_changes` | bool | `false` | Keep the text of what each of those commits changed too, its diff (64 KB a commit, 64 MB a repository at most), found by Find's words; it can make `search.db` much larger, so it is off and its cost is said before it starts ([The text of the changes](../search/history.md#the-text-of-the-changes)) |
| `commit_changes_in` | list of folders | `[]` | With `commit_changes` off: keep the changes of the repositories in these folders alone |

Changing `meaning_engine` or `meaning_model` makes the helper work out the vectors again,
since vectors of two models cannot be compared.

## `[preview]`

Previews made by tools, in the desktop app ([Previews made by tools](../previews/tools.md),
[Containers](../previews/containers.md), [LaTeX projects](../previews/latex.md)), and the
OCRmyPDF that [Make PDF searchable](../files/searchable-pdf.md) runs in both apps, and ffmpeg
and ImageMagick for [Convert video or audio](../files/convert-media.md) and
[Convert or edit pictures](../files/edit-pictures.md) in both apps, and GDAL for
[geodata](../previews/geodata.md)'s facts and Convert geodata, and OpenSCAD for
[Export 3D model](../previews/openscad.md#export-3d-model), kicad-cli for
[Export from KiCad](../previews/kicad.md#export-from-kicad), ClamAV for
[Scan for viruses](../files/virus-scan.md), and calibre for
[e-books](../previews/ebooks.md), in both apps, and Apache Tika's image for
[`[search] tika`](../search/tika.md).
Every default image is pinned by its digest (`name:tag@sha256:…`), and a new version of
Coxswain moves the pins ([Pinned images](../previews/containers.md#pinned-images)); an image you
set is never changed.

| Key | Type | Default | Does |
|---|---|---|---|
| `prefer` | string | `"auto"` | `"auto"`: an installed program first, else a container (ImageMagick: its container first); `"local"`: installed programs (a container is listed but never the default); `"container"`: containers first |
| `tools` | table | `{}` | Per kind of file, overrides `prefer`: `"local"`, `"container"` or `"off"` (no preview by a tool; conversions you ask for still run): `tools = { latex = "container", video = "off" }`. *Settings → Previews → Preview tools* sets it ([Preview tools in Settings](../previews/tools.md#preview-tools-in-settings)) |
| `container` | string | `"auto"` | `"auto"` (podman, else docker), `"podman"`, `"docker"`, or `"off"` for no containers (Tika is off then too) |
| `images.latex` | string | `"docker.io/texlive/texlive:latest@sha256:…"` (pinned) | The LaTeX image (about 2.8 GB to download, 5.9 GB on disk; `:latest-medium` about 960 MB and 2.2 GB) |
| `images.plantuml` | string | `"docker.io/plantuml/plantuml:latest@sha256:…"` (pinned) | The PlantUML image |
| `images.pandoc` | string | `"docker.io/pandoc/core:latest@sha256:…"` (pinned) | The pandoc image, for reStructuredText |
| `images.libreoffice` | string | `"docker.io/gotenberg/gotenberg:8-libreoffice@sha256:…"` (pinned) | Gotenberg's LibreOffice image (about 440 MB to download, 1 GB on disk); one you set must have `soffice` |
| `images.kroki` | string | `"docker.io/yuzutech/kroki:latest@sha256:…"` (pinned) | Kroki's image, for D2, ditaa, svgbob, Pikchr, nomnoml, WaveDrom, Vega, Vega-Lite, DBML, erd and bytefield (about 1.2 GB, 2.8 GB on disk) |
| `images.typst` | string | `"ghcr.io/typst/typst:latest@sha256:…"` (pinned) | Typst's image (about 29 MB, 65 MB on disk) |
| `images.ghostscript` | string | `"docker.io/jbarlow83/ocrmypdf-alpine:latest@sha256:…"` (pinned) | For PostScript; OCRmyPDF's image, which has Ghostscript (`gs` is run as its entry point) |
| `images.ocrmypdf` | string | `"docker.io/jbarlow83/ocrmypdf-alpine:latest@sha256:…"` (pinned) | For Make PDF searchable, in both apps (about 310 MB, 850 MB on disk); its entry point must be `ocrmypdf` |
| `images.asciidoctor` | string | `"docker.io/asciidoctor/docker-asciidoctor:latest@sha256:…"` (pinned) | For [Build PDF of AsciiDoc](../files/asciidoc-pdf.md), in both apps (about 665 MB, 1.5 GB on disk); it must have `asciidoctor-pdf` |
| `images.drawio` | string | `"docker.io/rlespinasse/drawio-desktop-headless:latest@sha256:…"` (pinned) | For [Export draw.io diagram](../files/drawio-export.md) and the diagrams' thumbnails, with `drawio` on (about 560 MB, 1.3 GB on disk); it must have draw.io at `/opt/drawio/drawio` and Xvfb |
| `images.clamav` | string | `"docker.io/clamav/clamav-debian:1.5_base@sha256:…"` | For Scan for viruses, in both apps (about 80 MB, 240 MB on disk); it must have `clamscan` and `freshclam` |
| `images.duckdb` | string | `""` | No official image; set one whose entry point is `duckdb` |
| `images.tika` | string | `"docker.io/apache/tika:4.1.0@sha256:…"` | Apache Tika's server image, for `[search] tika` (about 190 MB, 440 MB on disk); one you set must be an `apache/tika` server image. Pinned to its digest |
| `images.gxps` | string | `""` | No image has GhostXPS; set one with `gxps` for XPS files |
| `images.ffmpeg` | string | `"docker.io/mwader/static-ffmpeg:latest@sha256:…"` (pinned) | A static ffmpeg and ffprobe (about 126 MB, 315 MB on disk), for video and sound previews, video thumbnails, facts and Convert video or audio; one you set must have `/ffmpeg` and `/ffprobe` |
| `images.imagemagick` | string | `"ghcr.io/mwo-dk/coxswain-imagemagick:latest@sha256:…"` (pinned) | Coxswain's ImageMagick 7 on Alpine (about 21 MB, 52 MB on disk), for HEIC, RAW, GIMP and other pictures only it reads and Convert or edit pictures; first for ImageMagick under `"auto"`; one you set must have `magick` on its `PATH` |
| `images.gdal` | string | `"ghcr.io/osgeo/gdal:alpine-small-3.13.3@sha256:…"` | GDAL's small Alpine image, pinned to its digest (about 40 MB, 98 MB on disk), for geodata's maps, thumbnails and facts and Convert geodata ([Geodata](../previews/geodata.md)); one you set must have GDAL's programs on its `PATH` |
| `images.kicad` | string | `"docker.io/kicad/kicad:9.0.9@sha256:…"` | KiCad's image of its release, pinned to its digest (about 476 MB, 1.7 GB on disk; amd64 only), for KiCad's previews and Export from KiCad ([KiCad](../previews/kicad.md)); one you set must have `kicad-cli` on its `PATH` |
| `images.openscad` | string | `"docker.io/openscad/openscad:trixie.2026-10-19@sha256:…"` | OpenSCAD's image of a dated snapshot, pinned to its digest (about 241 MB, 635 MB on disk), for models' pictures and Export 3D model ([OpenSCAD models](../previews/openscad.md)); one you set must have `openscad` on its `PATH` |
| `images.calibre` | string | `"docker.io/linuxserver/calibre:9.16.0@sha256:…"` | calibre, for [e-books](../previews/ebooks.md) in both apps (about 1.3 GB, 3.6 GB on disk), pinned by its digest; one you set must have `sh`, `ebook-convert`, `ebook-meta` and `tar` |
| `images.whisper` | string | `"ghcr.io/ggml-org/whisper.cpp:main@sha256:…"` | whisper.cpp's image, for transcripts when no whisper-cli is installed (about 505 MB, 1.1 GB on disk). Pinned to its digest |
| `timeout` | number (seconds) | `120` | Seconds before a conversion is stopped; pulling an image is not counted |
| `latex_auto` | bool | `true` | Build a LaTeX document by itself when it is shown and its sources have changed |
| `image_updates` | string | `"off"` | `"ask"` or `"ask-monthly"`: look each week or month whether an image already pulled has a newer build and ask first (both apps); `"weekly"` or `"monthly"`: the desktop app pulls it at once, in the background (never on battery). An update removes each replaced copy, never one a container uses or another name points at ([Keeping images up to date](../previews/containers.md#keeping-images-up-to-date)) |
| `image_prune` | bool | `false` | The desktop app removes an image of `images` that no preview, Make PDF searchable or Scan for viruses used (nor Apache Tika read a file with) for 90 days ([Removing unused images](../previews/containers.md#removing-unused-images)) |
| `drawio` | bool | `false` | [Export draw.io diagrams](../files/drawio-export.md) (PNG, SVG, PDF) and draw their thumbnails with draw.io: only in its container image `images.drawio` (podman or docker), never an installed draw.io |
| `virus_scan` | bool | `false` | Turns on [Scan for viruses](../files/virus-scan.md) (**Alt+I**) with ClamAV's image: only when you ask; its virus database is fetched from `database.clamav.net` when it is more than a day old |

An empty image means that tool never runs in a container. Setting one image keeps the others'
defaults. The kinds, for `tools`, are `latex`, `typst`, `office` (LibreOffice), `postscript`
(Ghostscript and GhostXPS), `diagrams` (PlantUML and every kind of Kroki's image), `markup`
(pandoc), `databases` (DuckDB), `video` (ffmpeg: frames and waveforms), `pictures` (HEIC,
ImageMagick's kinds, RAW), `maps` (GDAL), `models` (OpenSCAD), `kicad` (KiCad), `ebooks` (calibre), `transcripts` (Whisper, for Transcribe), `asciidoc` (Asciidoctor PDF, for Build PDF of AsciiDoc) and `ocr` (Make PDF searchable); `other`, Tika's row, has no choice: `[search] tika` turns it on, nor has `drawio`: draw.io runs only in its container, with `drawio` on;
[The tools](../previews/tools.md#the-tools) lists each with its programs and image. Up to 2.32
the choice was per tool, `prefer_tool`; a config with it is rewritten to `tools` once, on start.

## `[gui]`

The desktop app's own settings.

| Key | Type | Default | Does |
|---|---|---|---|
| `theme` | string | `"nord"` | The desktop app's theme |
| `font` | string | `"Inter, 'Segoe UI Variable', 'Segoe UI', system-ui, -apple-system, 'Noto Sans', sans-serif"` | The interface font, as a CSS font list. Cyber and the Windows and Mac themes bring their own |
| `icon_font` | string | `"'Symbols Nerd Font Mono', 'JetBrainsMono Nerd Font', 'MesloLGS Nerd Font', 'MesloLGM Nerd Font Mono', 'FiraCode Nerd Font', 'CaskaydiaCove Nerd Font', 'Hack Nerd Font', monospace"` | The Nerd Font for icons and git glyphs: the first installed one is used |
| `mono_font` | string | `"'JetBrains Mono', 'Cascadia Code', 'MesloLGS Nerd Font', Menlo, Consolas, monospace"` | Code, the command line, and everything in Cyber and NC |
| `font_size` | number | `13` | Text size in pixels (Settings allows 9 to 28) |
| `line_height` | number | `1.9` | Row height, as a multiple of the font size (Settings allows 1.2 to 3) |
| `age_colours` | true/false | `true` | Colour the age chips (details view, preview header) from the theme's `age_new` to its `age_old`, by default its accent fading; `false` shows the age as plain text ([Views](../panels/views.md#what-you-see)) |
| `repos_order` | string | `"name"` | The sidebar's *Git repositories*: `"name"` by folder name, case and accents aside, so a row stays put when you visit it; `"used"` most recently visited first. Pinned ones come first either way ([The sidebar](../organise/sidebar.md#git-repositories)) |

## `[git]`

Read by both apps when they start, and by each after a change in its own Settings.

| Key | Type | Default | Does |
|---|---|---|---|
| `last_commit` | bool | `true` | Last commit of each file: the *Last commit* column and the preview pane in the desktop app, the info line in the terminal app ([Git in the panels](../panels/git.md#last-commit-per-file)) |
| `tool` | string | `""` | Where *Open in your git tool* (**Alt+G**) goes: a tool's name as Settings lists it (`"lazygit"`, `"Sublime Merge"`) or a command, `%d` being the repository's folder. Empty: the first installed of lazygit, gitui, tig and the desktop clients, else a terminal ([Open in your git tool](../panels/git.md#open-in-your-git-tool)) |
| `prefer_git` | bool | `false` | Where a folder has both `.jj` and `.git`, show git's line, history and branches instead of Jujutsu's ([Jujutsu in the panels](../panels/jujutsu.md#jujutsu-and-git-in-one-folder)) |

The [git history](../panels/git-history.md) itself has no switch: it is there when you press
**Ctrl+G** (`history` in `[keys]`).

## `[archive]`

Read by both apps when they start, and by each after a change in its own Settings.

| Key | Type | Default | Does |
|---|---|---|---|
| `disk_images` | bool | `false` | Open disk images (.iso, .dmg, .vhd, .vhdx, .vmdk, .qcow2, .vdi, .wim, raw .img), .chm help files and .cbr comics like folders, read-only, with an installed 7-Zip. Off: **Enter** opens them like any file; the preview shows a disk image's facts either way ([Disk images](../files/disk-images.md)) |

## `[storage]`

Cloud object stores, browsed read-only ([Cloud storage](../organise/cloud-storage.md)). Read by
both apps when they start, and by each after a save in its own Settings. None is named by
default, and nothing is asked of any server until you name one.

| Key | Type | Default | Does |
|---|---|---|---|
| `preview_mb` | number | `16` | The largest object a preview or **F3** fetches, in megabytes |
| `stores` | list of tables | none | Each store, a `[[storage.stores]]` table: `name`, `kind` (`s3` or `azure`), `endpoint`, `region`, `bucket`, `access_key_id`, `access_key_id_env`, `secret_key_env`, `session_token_env`, `path_style`, `connection_string_env` ([the keys](../organise/cloud-storage.md#configtoml)). Secrets only by the variable that holds them |

## `[modules]`

Which viewers are loaded, in both apps ([Modules: choose the viewers](../customise/modules.md)). Read when the apps start and after a change in Settings.

| Key | Type | Default | Does |
|---|---|---|---|
| `off` | list of strings | `[]` | The modules turned off: `documents`, `office`, `ebooks`, `latex`, `html`, `diagrams`, `openscad`, `kicad`, `data`, `media`, `old_formats`, `geodata`, `neural_networks`, `games`, `bom`, `provenance`, `disk_images`. A file one of them would show is shown as text or hex; Enter on a games file or a disk image of a module that is off does what it does with any file |

## `[chess]`

How [chess games](../previews/chess.md), [Go games](../previews/go.md), [draughts games](../previews/draughts.md), [xiangqi games](../previews/xiangqi.md) and [shogi games](../previews/shogi.md) are shown, in both apps.

| Key | Type | Default | Does |
|---|---|---|---|
| `notation` | string | `"figurines"` | `"figurines"` writes moves as ♘f3; `"letters"` in the piece letters of the app's language (Nf3 in English, Sf3 in German). The files keep English SAN |
| `board` | string | `"theme"` | The squares' colours: `"theme"` from the theme, `"green"` or `"brown"` for a tournament board; the wood of [Go boards](../previews/go.md) and the squares of [draughts boards](../previews/draughts.md) the wood and lines of [xiangqi boards](../previews/xiangqi.md) and of [shogi boards](../previews/shogi.md) too |
| `pieces` | string | `"auto"` | How the terminal app draws the pieces: `"auto"` the finest block characters the terminal is known to draw, or `"octants"`, `"sextants"`, `"quadrants"`, `"halves"`, `"figurines"` ([Game pieces in the terminal](../previews/game-pieces.md)) |
| `book` | string | `""` | A Polyglot opening book (`.bin`) whose moves the board shows for each position (`~` is the home folder, a relative path starts from the game file's folder). Empty, or not a book: the first book in the game file's own folder ([Opening books](../previews/chess.md#opening-books)) |
| `analysis` | bool | `false` | Ask the chess engine about each position as soon as a game opens; off, **a** (*Engine*) in the view asks it ([The engine](../previews/chess-play.md#the-engine)) |
| `engine` | string | `""` | The UCI engine: a program's name or a path (`~` is the home folder). Empty: `stockfish` when it is installed. Nothing is downloaded |
| `engine_limit` | string | `"time"` | What ends the engine's thinking about a position: `"time"` (`engine_time`), `"depth"` (`engine_depth`) or `"nodes"` (`engine_nodes`); a depth or number is stopped after 60 seconds ([How long the engine thinks](../previews/chess-play.md#how-long-the-engine-thinks)) |
| `engine_time` | integer | `1000` | How long the engine thinks about a position, in milliseconds (100 to 60000) |
| `engine_depth` | integer | `20` | How many half-moves deep it looks, by depth (1 to 99) |
| `engine_nodes` | integer | `1000000` | How many positions it searches, by nodes (1000 and up) |
| `engine_lines` | integer | `3` | How many of the engine's best lines are shown (1 to 5) |
| `review_limit` | string | `"time"` | The same for each position of a game analysed as a whole: `"time"`, `"depth"` or `"nodes"` |
| `review_time` | integer | `500` | How long the engine thinks about each position when a whole game is analysed (*Analyse game*, **r**), in milliseconds (100 to 10000) ([Analysing a whole game](../previews/chess-play.md#analysing-a-whole-game)) |
| `review_depth` | integer | `14` | Half-moves deep for each position of a whole game, by depth (1 to 99) |
| `review_nodes` | integer | `300000` | Positions searched for each position of a whole game, by nodes |
| `position_index` | boolean | `false` | Build a position index (the opening tree) of every games table opened, in the background; off: only a table whose *Build position index* is pressed gets one ([Chess: position index and opening tree](../previews/chess-positions.md)) |
| `position_depth` | string | `"30"` | How far into each game the position index reads: `"15"`, `"30"` or `"all"` (the whole game) |

`[chess.engines."<engine>"]`, one table for each engine by its name without its version
(`[chess.engines.Stockfish]`, `[chess.engines.Lc0]`): the engine's own UCI options, `name = value`
(`Threads = 4`, `UCI_Elo = 1800`, `WeightsFile = "~/lc0/net.pb.gz"`). Only options the engine lists
are sent, with values that fit them; Settings sets them after *Test engine* ([The engine's own
options](../previews/chess-play.md#the-engines-own-options)).

## What has no key

Some choices are not in `config.toml`, and that is on purpose:

| Choice | Where it lives |
|---|---|
| The LaTeX engine (XeLaTeX, LuaLaTeX, pdfLaTeX) | Picked per document: a `% !TEX program = …` line, else by the packages it loads. The engine you last picked in *Render with* in the preview (installed or a container) is kept in `state.json` (`preview_engines`), for both apps. `[preview.tools] latex` (`"local"`, `"container"`, `"off"`) sets which comes first ([LaTeX projects](../previews/latex.md)) |
| Archives and their passwords | Nothing to set. Passwords are kept in memory until the app quits and never written anywhere ([Passwords](../files/archive-passwords.md)) |
| Notices you dismissed | `state.json`, `notices_dismissed` ([Notices](../panels/notices.md)) |
| The session, favourites, tags, notes | `state.json` ([What the apps remember](../panels/session.md)) |
| Starting the helper with your session | The system's own registration: `coxswain --index-service on` ([The search helper](../search/helper.md)) |

## Settings and config.toml

Each Settings item, the name `--settings=` opens it at (in both apps: `coxswain --settings=…`,
`coxswain-gui --settings=…`) and the key it writes, area by area ([The Settings window](../customise/settings.md)).
An area's own name opens it too: `overview`, `search`, `previews`, `modules`, `games`, `looks`, `behaviour`, `keys`,
`privacy`; `models` and `disk` open *Built-in models* and *Disk use*:

| Settings area | Item | `--settings=` | Key |
|---|---|---|---|
| *Finding files* | *How far should Find look?*: the four levels | `search` | `[search] text`, `meaning`, `ask_model` (a level that needs a model opens the setup guide) |
| *Finding files → Details → What is read* | *Words inside files* | `search_text` | `[search] text` |
| | *Look inside archives* | `search_archives` | `[search] archives` |
| | *Archives everywhere* | `search_archives_everywhere` | `[search] archives_everywhere` |
| | *Git history* | `search_history` | `[search] history` |
| | *Text of each commit's changes* | `search_commit_changes` | `[search] commit_changes` |
| | *Changes of commits, for these folders' repositories* | `search_commit_changes_in` | `[search] commit_changes_in` |
| | *Read files that are only online* | `search_cloud` | `[search] cloud` |
| | *Cloud folders read anyway* | `cloud_read` | `[search] cloud_read` |
| | *Read other formats with Apache Tika (container)* | `search_tika` | `[search] tika` |
| | *Transcribe speech with Whisper* | `search_whisper` | `[search] whisper` |
| | *Whisper model* | `whisper_model` | `[search] whisper_model` |
| | *Built-in model for the vectors* | `meaning_builtin` | `[search] meaning_builtin` |
| | *Largest file read (MB)* | `text_max_size` | `[search] text_max_size` |
| | *Most hits* | `max_results` | `[search] max_results` |
| | *Programs that read more* | | none: each missing program with the line that installs it and **Copy** ([Scans and pictures](../search/scans.md#installing-what-is-missing)) |
| *Finding files → Details → Folders* | *Folders read* | `text_roots` | `[search] text_roots` |
| | *Names only* | `names_only` | `[search] names_only` |
| | *Left out everywhere* | `text_exclude` | `[search] text_exclude` |
| | *Where names are found* | `name_roots` | `[search] name_roots` |
| | *Never indexed* | `name_exclude` | `[search] name_exclude` |
| | *Background reading* | `search_background` | `[search] background` |
| | *Follow changes as they happen* | `watch` | `[search] watch` |
| *Finding files → Details → Meaning* | *Turn on*, *Turn off*, *Download the model and turn on* | `search_meaning` | `[search] meaning` |
| | *Made by* | `meaning_engine` | `[search] meaning_engine` |
| | *Server*, *Model*, *API key from the environment variable* | `meaning_url`, `meaning_model`, `meaning_key_env` | `[search] meaning_url`, `meaning_model`, `meaning_key_env` |
| | *Use the CPU only* (on a Mac) | `meaning_device` | `[search] meaning_device` |
| | *Long files* | `long_files` | `[search] long_files` |
| | *Folders kept whole*, *Folders sampled* | `long_files_everything`, `long_files_sample` | `[search] long_files_everything`, `long_files_sample` |
| *Finding files → Details → Ask* | *Chat model* | `ask_model` | `[search] ask_model` |
| | *Chat server*, *Chat server speaks*, *Chat server's API key from the environment variable* | `ask_url`, `ask_engine`, `ask_key_env` | `[search] ask_url`, `ask_engine`, `ask_key_env` |
| | *Model for code questions* | `ask_code_model` | `[search] ask_code_model` |
| | *Let the model think first* | `ask_think` | `[search] ask_think` |
| | *Context for a server's model (tokens)* | `ask_context` | `[search] ask_context` |
| *Finding files → Details → Background reading* | *Start with my session* | | none: the session registration |
| *Previews → General* | *How previews are made* | `preview_prefer` | `[preview] prefer` |
| | *Timeout (seconds)* | `preview_timeout` | `[preview] timeout` |
| *Previews → Documents* | *Build LaTeX by itself* | `latex_auto` | `[preview] latex_auto` |
| | *Export draw.io diagrams* | `drawio` | `[preview] drawio` |
| *Previews → Container images* | *Container runtime* | `preview_container` | `[preview] container` |
| | *LaTeX image* | `latex_image` | `[preview] images.latex` |
| | *Keep images up to date* | `image_updates` | `[preview] image_updates` |
| | *Remove images not used for 90 days* | `image_prune` | `[preview] image_prune` |
| *Previews → Safety* | *Scan for viruses with ClamAV* | `virus_scan` | `[preview] virus_scan` |
| *Games → Board* | *Chess board* | `chess_board` | `[chess] board` |
| | *Game pieces in the terminal* | `chess_pieces` | `[chess] pieces` |
| | *Move notation* | `chess_notation` | `[chess] notation` |
| *Games → Chess engines* | *Chess engine on* | `chess_analysis` | `[chess] analysis` |
| | *Chess engine* | `chess_engine` | `[chess] engine` |
| | *Engine stops after* | `chess_engine_limit` | `[chess] engine_limit` |
| | *Engine time (ms)* | `chess_engine_time` | `[chess] engine_time` |
| | *Engine depth* | `chess_engine_depth` | `[chess] engine_depth` |
| | *Engine positions* | `chess_engine_nodes` | `[chess] engine_nodes` |
| | *Engine lines* | `chess_engine_lines` | `[chess] engine_lines` |
| *Games → Game review* | *Whole-game analysis stops after* | `chess_review_limit` | `[chess] review_limit` |
| | *Analysis time a move (ms)* | `chess_review_time` | `[chess] review_time` |
| | *Whole-game depth* | `chess_review_depth` | `[chess] review_depth` |
| | *Whole-game positions* | `chess_review_nodes` | `[chess] review_nodes` |
| *Games → Opening book* | *Opening book* | `chess_book` | `[chess] book` |
| *Games → Position index* | *Position index for every games table* | `chess_position_index` | `[chess] position_index` |
| | *Position index depth* | `chess_position_depth` | `[chess] position_depth` |
| *Modules* | A checkbox per module | `modules_off` | `[modules] off` |
| *Looks* | *Language* | `language` | `language` |
| | *Theme of the desktop app* (*For*: *Desktop app*) | `theme` | `[gui] theme` |
| | *Theme of the terminal app* (*For*: *Terminal app*) | `tui_theme` | `theme` |
| | *Icons and git glyphs* | `glyphs` | `glyphs` |
| | *Font*, *Monospaced font*, *Icon font* | `font`, `mono_font`, `icon_font` | `[gui] font`, `[gui] mono_font`, `[gui] icon_font` |
| | *Text size* | `font_size` | `[gui] font_size` |
| | *Row height* | `line_height` | `[gui] line_height` |
| | *Colour the age chips* | `age_colours` | `[gui] age_colours` |
| *Behaviour* | *Show hidden files when Coxswain starts* | `show_hidden` | `show_hidden` |
| | *Ask before deleting* | `confirm_delete` | `confirm_delete` |
| | *Right-click* | `right_click` | `right_click` |
| | *Typing letters* | `typing` | `typing` |
| | *Show hints*, *Show the hints again* | `hints` | `hints` |
| | *Show feature tips*, *Silenced tips* | `tips` | `tips` |
| | *Measure folder sizes* | `folder_sizes` | `folder_sizes` |
| | *Open disk images, CHM and CBR like folders* | `disk_images` | `[archive] disk_images` |
| | *Git repositories in the sidebar* | `repos_order` | `[gui] repos_order` |
| | *Last commit of each file* | `git_last_commit` | `[git] last_commit` |
| | *Git tool* | `git_tool` | `[git] tool` |
| | *Use git where Jujutsu is too* | `git_prefer_git` | `[git] prefer_git` |
| | *Editor* | `editor` | `editor` |
| | *Viewer (terminal app)* | `viewer` | `viewer` |
| | *Terminal* | `terminal` | `terminal` |
| *Privacy and updates* | *Check for a new version* | `check_updates` | `check_updates` |
| *Privacy and updates* | *Model mirror* | `model_mirror` | `[search] model_mirror` |

*Keys* lists every action and its keys, read-only, with **Open config.toml**. Every other key
(`[keys]`, `glyph_set`, `[themes.*]`, `[[user_menu]]`, the other images) has no
Settings item: edit the file.

## In the terminal app

The terminal app reads the same file when it starts, and after each change in its own Settings. It uses the top-level keys,
`glyph_set`, `[keys]`, `[themes.*]` (colours only, not `look`), `[[user_menu]]`, `[git]`, `[archive]` and,
through the helper, `[search]`. It ignores `[preview]` and `[gui]`. Its Settings (**F12**, or *Settings* in **Shift+F10** and **F9**,
[In the terminal app](../customise/settings.md#in-the-terminal-app)) write the file the way the
desktop app's do and apply at once; or edit it, or use `coxswain --meaning …` for search by meaning
([Command-line flags](command-line-flags.md#--meaning)).

## An example

```toml
language = "auto"           # or "en-GB", "da", "de", "es-AR", "he", ...
theme = "nc"                # terminal app; or "cyber", "win95", ... or your own [themes.<name>]
glyphs = "nerd"             # or "ascii"
folder_sizes = true
editor = "hx"               # else $VISUAL / $EDITOR

[keys]
quit = ["F10", "Ctrl+Q"]
search = ["Ctrl+P"]

[themes.mine.panel]         # unset slots fall back to the NC scheme
fg = "#e0e0e0"
bg = "#101820"

[[user_menu]]               # F2; %f file, %d folder, %s the marked files (shell-quoted)
key = "t"
label = "cargo test"
command = "cargo test"
wait = true

[search]
name_exclude = ["/proc", "/sys", "/dev", "/run", "node_modules"]
names_only = ["/home/me/Mail"]
meaning = true
meaning_engine = "openai"
meaning_url = "http://localhost:8000/api/v1"
meaning_model = "nomic-embed-text-v1-GGUF"

[preview]
prefer = "container"        # use podman/docker even when a tool is installed
images.latex = "docker.io/texlive/texlive:latest-medium"
latex_auto = false

[gui]
theme = "win95"
font_size = 15
```

## Questions

#### Coxswain 2.0 changed my `config.toml`. What happened?

It renamed seven keys to the words the apps use (`mkdir` → `new_folder`, `[search] exclude` →
`name_exclude` …), once, keeping your values, comments and order. The notice lists them. See
[Renamed in 2.0](#renamed-in-20).

#### I keep my config in git for 1.x and 2.0 machines. What now?

2.0 does not read the old names, and 1.x does not know the new ones: a 1.x app ignores
`name_roots`, and stops (terminal) or uses the defaults (desktop) on `new_folder`. Update every
machine to 2.0, or keep the `[keys]` you change on the 1.x machines out of the shared file.

#### I share one config.toml between machines with different versions. Is that safe?

Yes. An older version ignores a setting it does not know, and leaves out a key given to an action
it does not know, with a notice that names it; the file keeps both for the newer one. Releases
before 2.32.2 did not leave such an action out: the terminal app stopped with `unknown variant`
and the desktop app started with the defaults. Settings in either app change only the line they
write, so nothing the other version set is lost.

#### I edited `config.toml` and nothing changed.

Both apps read it when they start: quit (**F10**) and start again. A change made in an app's own
Settings applies at once; one made by hand does not. `[search]` is read by the helper
when it starts: see [The search helper](../search/helper.md#questions).

#### How do I go back to the defaults?

Delete the key (or the whole file). `coxswain --dump-config` shows what the default is.

#### Is it safe to put `--dump-config`'s output in my config?

Yes, but you then fix every default, including the full built-in themes and every key; later
versions' new defaults (a new action's key, a changed theme) will not reach you. Better: keep
only what you change.

#### I misspelt a key and Coxswain said nothing.

A misspelt setting name such as `show_hiden` is ignored and the default stays; compare with
`coxswain --dump-config`. A misspelt action in `[keys]` is left out with a notice that names
it. A value that cannot be used (bad TOML, a wrong type, an unknown key name) is named with its
line: in a dialog at start in the terminal app, in the status line and *Settings → What's new*
in the desktop app. See [Mistakes](#the-file).

#### Coxswain says config.toml line 12 has a mistake. What now?

Press **Enter** in the terminal app's dialog, or click the notice in the desktop app's status
line: `config.toml` opens at that line. Mend the value (the notice says what it must be, such
as *must be a number*) and start the app again. Until then that one setting has its default
and everything else in the file is used.

#### Will Settings mess up my comments?

No. Settings and the `--meaning` flags change only the one value, in place, and keep your
comments, order and blank lines. A new key is added at the end of its table.

#### Where do I choose the LaTeX engine?

Not in `config.toml`. The document chooses (`% !TEX program = xelatex`, or its packages), and in
the preview you pick installed or container in *Render with*; that choice is kept in
`state.json`, for both apps. See [What has no key](#what-has-no-key).

#### Can one config serve both apps with different themes?

Yes: `theme` is the terminal app's, `[gui] theme` the desktop app's. Everything else is shared.

---
[← Previous: Pick mode](pick-mode.md) · [Next: Privacy →](privacy.md)
