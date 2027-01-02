[← README](../../README.md) · [Docs index](../README.md) · [Reference](README.md)

# Command-line flags

Every flag of both programs, `coxswain` (the terminal app) and `coxswain-gui` (the desktop app).
Use them to start in certain folders, to find where Coxswain keeps its files, and to change the
settings that do more than set a value (search by meaning, the search helper) from a script.
Both apps also open their Settings from the command line (`--settings`). For the command line *inside* Coxswain, where you type shell commands, see
[The command line and its output](../commands/command-line.md).

![A terminal in the demo sandbox after coxswain --version (coxswain X.Y.Z) and coxswain --paths: config, state, cache, name index, search store, models, previews and archive looks, each with its path under /home/demo](../screenshots/reference-paths.png)

## Contents

- [How to use it](#how-to-use-it)
- [The terminal app: `coxswain`](#the-terminal-app-coxswain)
- [`--setup-search`](#--setup-search)
- [`--meaning`](#--meaning)
- [`--index-service`](#--index-service)
- [`--reading`](#--reading)
- [The desktop app: `coxswain-gui`](#the-desktop-app-coxswain-gui)
- [The helper: `--index-helper`](#the-helper---index-helper)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## How to use it

1. Open a shell. Both programs are on your `PATH` after an install ([README → Install](../../README.md#install)).
2. Type the program, then the flag: `coxswain --paths`, `coxswain-gui --settings=search_meaning`.
3. A flag is read only as the **first** argument, and one at a time. `coxswain --paths --version`
   prints the paths and ignores `--version`.

| Want | Terminal app | Desktop app |
|---|---|---|
| Start in two folders | `coxswain ~/src ~/Downloads` | `coxswain-gui ~/src ~/Downloads` |
| Start on a file | `coxswain notes.md` | `coxswain-gui notes.md` |
| The version | `coxswain --version` | `coxswain-gui --version`, the title of *Help* (**F1**), or the window title |
| Settings, at an area or an option | `coxswain --settings=search` | `coxswain-gui --settings=search` |
| Where things are kept | `coxswain --paths`, or `coxswain --settings=privacy` | `coxswain-gui --settings=privacy`: *Where things are kept* |
| Every default | `coxswain --dump-config` | – |
| Which languages there are | `coxswain --languages` | `coxswain-gui --settings=language` |
| The status-line hints again | `coxswain --hints reset` | `coxswain-gui --settings=hints`, then *Show the hints again* |
| What the new version brought | `coxswain --whats-new`, or `coxswain --settings=overview`: *What's new* is in the Overview | `coxswain-gui --settings=overview`, or click *⚙ Settings*: *What's new* is in the Overview |
| Search by meaning on | `coxswain --meaning on` | `coxswain-gui --settings=search`, then the level *Names, text and meaning* |
| Let another program choose files | `coxswain --pick=/tmp/choice` | `coxswain-gui --pick=/tmp/choice` (see [Pick mode](pick-mode.md)) |
| Find duplicates in a folder | – | `coxswain-gui --duplicates ~/Pictures` |

## The terminal app: `coxswain`

`cox` is the same program under a shorter name. `coxswain --help` prints:

```
coxswain [LEFT] [RIGHT]      a folder, or a file to open its folder with the cursor on it
  --pick[=FILE] [--folder] [--multiple] [--save NAME] [--filter EXT,EXT] [--start DIR] [--title TEXT]
                  let another program choose files or folders, or a name to save under: the
                  paths go to FILE or to standard output, one per line; exit 0 when chosen,
                  1 when cancelled
  --settings[=AREA|OPTION]  start with Settings open (in the app: F12): search, previews,
                  modules, games, looks, behaviour, keys, privacy, or an option such as
                  show_hidden
  --dump-config   print the full default config (redirect it to the config file to customise)
  --config-path   print where the config file is read from
  --paths         print where everything is kept: config, state, index, search store, models
  --setup-search  set up search inside files, by meaning and Ask, step by step: finds the model
                  servers on this machine and what suits it
  --index-service on|off   start the search helper with your session, or stop doing so
  --reading pause [2h|90m|tomorrow]  the search helper reads nothing for that long, or until
                           --reading resume; for a benchmark, say
  --reading                whether background reading is paused, and until when
  --meaning on|off|delete  search by meaning: download the model and turn it on, turn it off,
                           or turn it off and delete the model
  --meaning ollama [MODEL] meaning read by Ollama here (bge-m3 unless named; pulled if missing)
  --meaning server URL MODEL  meaning read by a server with the OpenAI API (Lemonade, LM Studio)
  --meaning builtin [default|OWNER/REPO[@REVISION]]  the built-in model: the one the search
                           began with, or a model from Hugging Face (a BERT model with
                           model.safetensors and tokenizer.json), downloaded first; every
                           file's vectors are then made again, which is asked first
  --meaning cpu|auto       the built-in model on the CPU only, or on the Mac's GPU (Metal)
                           when it has one (auto, the default)
  --meaning again          read every file again, when what was read is kept but not searched:
                           the model changed under its name, or its server does not say
  --meaning bench [URL MODEL]  time the model on 64 passages and say what the files to go take;
                           with a server and model named, that server is tried instead
  --meaning ask MODEL|off  Ask in Find: the chat model on that server, or on the Chat server
                           of ask_url (Ollama here with the built-in
                           model) that answers questions from your files, or one
                           built in, downloaded once: any GGUF file on Hugging Face as
                           builtin:OWNER/REPO/FILE.gguf (builtin:OWNER/REPO lists its
                           files to pick from), or a suggestion: builtin:qwen3-1.7b,
                           builtin:qwen3-4b or builtin:qwen3-14b;
                           delete: the built-in ones deleted
  --models                 the built-in models on the disk: what each is for, its size and
                           folder, whether it is in use and loaded, when it was last used
  --models delete NAME|unused  delete one (by the name --models shows), or all not in use
  --models update NAME     a newer version of a model named from Hugging Face, downloaded
                           beside the one there, which stays until deleted
  --disk                   every place Coxswain keeps things: its size, where it is, what
                           clearing it costs; what it caused outside its folder too
  --disk clear NAME|rebuildable  clear one (by the name --disk shows: store, index, previews,
                           a model, tectonic, images), or everything that is built again
  --hints reset            show the hints on the command line again, each a few times
  --languages              the languages, by region, and how to help improve a new translation
  --whats-new [all]        what the versions since you last looked brought (all: every version)
  --version
  --help
```

| Flag | Does |
|---|---|
| `LEFT`, `RIGHT` | The folders of the left and right panel. A relative path is from the current folder, `~` is home. A file opens its folder with the cursor on it. Without them: the current folder in both |
| `--settings[=AREA\|OPTION] [LEFT] [RIGHT]` | Starts the app with [Settings](../customise/settings.md#in-the-terminal-app) open: at Overview, at an area (`overview`, `search`, `previews`, `modules`, `games`, `looks`, `behaviour`, `keys`, `privacy`) or with the cursor on an option (`show_hidden`, `search_meaning`, `ask_model`, `language`, `max_results` …). **Esc** closes it to the panels, which show `LEFT` and `RIGHT` as without the flag. A name it does not know, such as 1.x's `meaning`, `ask`, `news` or `cloud`, opens Overview |
| `--help`, `-h` | Prints the text above |
| `--version`, `-V` | Prints `coxswain X.Y.Z` |
| `--dump-config` | Prints every option with its default, as TOML, including every built-in theme and the full `[keys]` table. `coxswain --dump-config > ~/.config/coxswain/config.toml` gives you the full list to edit |
| `--config-path` | Prints where `config.toml` is read from |
| `--paths` | Prints where everything is kept, one line each: `config`, `state`, `cache`, `name index`, `search store`, `models` (the folder of the built-in models), `previews`, `archive looks`. See [Where things are kept](where-things-are-kept.md) |
| `--setup-search` | The guided setup of search inside files, by meaning and Ask: see [below](#--setup-search) |
| `--index-service [on\|off]` | The search helper with your session: see [below](#--index-service) |
| `--reading [pause [TIME]\|resume]` | Pauses the search helper's reading, for a benchmark, say: see [below](#--reading) |
| `--meaning [on\|off\|delete\|ollama\|server\|builtin\|cpu\|auto\|again\|ask\|bench]` | Search by meaning: see [below](#--meaning) |
| `--models` | Lists the [built-in models](../search/models.md) on the disk, leftovers too: for each its folder's name, its name, *for Ask · 8.4 GB · in use · loaded on the CPU, about 8.4 GB of memory · last used 2026-10-08*, and its folder; then *Delete all not in use (…): coxswain --models delete unused* when there is something to free |
| `--models delete NAME` | Deletes one, named by its folder's name, its id (`qwen3-14b`) or its name; the one in use says what follows (*Ask then uses Qwen3 4B, built in.*) and asks *[y/N]* before anything is deleted or saved. No such model: exit status 1 |
| `--models update NAME` | For a model you named from Hugging Face (by its folder's name, `owner/repository/file.gguf` or its name): asks the Hub for a newer revision of its file and downloads it beside the one there, which stays, listed as an older version. Prints *A newer version of … is downloaded and used; …* or *… is the newest version already: nothing was downloaded.* A suggestion: *… is no model from Hugging Face: its files are fixed.* ([Any model from Hugging Face](../search/ask-builtin.md#any-model-from-hugging-face)) |
| `--models delete unused` | Deletes every model not in use, unfinished downloads and older versions included: *Deleted 2 not in use: 9.4 GB freed.* |
| `--disk` | Every place Coxswain keeps things ([Disk use](disk-use.md)): under *In Coxswain's cache folder*, *Built-in models* and *Outside Coxswain's folder, caused by it*, each with the name to clear it by, its size, its file name, path, what it holds and what clearing costs; then *Built again on their own: 12.9 MB, coxswain --disk clear rebuildable* |
| `--disk clear NAME` | Clears one: `store` (through the search helper while it runs), `index`, `previews`, `peek`, `inside`, `libreoffice`, `log`, `clamav`, `work`, `chess`, `picked` (when there are some), `plugins` (compiled plugins, when there are some), a model by its folder's name (as `--models delete`), `tectonic`, `images` or one image by its name. What is outside Coxswain's folder is listed first and asks *[y/N]*. Prints *previews/ cleared: 12.4 MB freed.* An unknown name: the names it takes, exit status 2 |
| `--disk clear rebuildable` | Clears every row that is built again on its own (not the log, the models or what is outside): *Cleared: 12.9 MB freed.* |
| `--index-helper` | Runs as the search helper instead of the app: see [below](#the-helper---index-helper) |
| `--pick[=FILE]` | Pick mode: another program chooses files or folders with Coxswain. The paths go to `FILE` or standard output, one per line; exit status `0` when chosen, `1` when cancelled. With `--folder`, `--multiple`, `--save NAME` (a name to save a new file under, asked before an existing file is replaced), `--filter EXT,EXT` (the other files dimmed; *Show all* lifts it), `--start DIR`, `--title TEXT`. See [Pick mode](pick-mode.md) |
| `--hints reset` | Every hint on the status line shows three times again, in both apps (they share `state.json`), and says so. See [The action menu and hints](../panels/action-menu.md#hints-on-the-status-line) |
| `--languages` | Prints every language under its region, one line each: code, own name, *new* for a fresh translation and *(current)* for the one in use, then where `language` is set and where to suggest a better word. In your language. See [Languages](../customise/languages.md) |
| `--whats-new` | Prints the changes of the versions you have not read yet, newest first, or of the version you run when you have read them all, then counts them as read (in both apps). Each version is a line `1.29.0  2026-10-04`, then its changes, with each docs link as `Find <https://github.com/mwo-dk/coxswain/blob/master/docs/search/find-file.md>`. See [Notices and what's new](../panels/notices.md) |
| `--whats-new all` | Prints every version's changes, newest first |

An option it does not know is not taken for a folder: it is said, with the closest one, and
nothing starts (exit status 2):

```
$ coxswain --model
coxswain: unknown option --model
did you mean --models?
coxswain --help lists them
$ coxswain --meaning of
coxswain: unknown value of for --meaning: it takes on, off, delete, ollama, server, builtin, cpu, auto, again, ask, bench
did you mean --meaning off?
$ coxswain nowhere
coxswain: no such folder or file: nowhere
```

A value the option does not take (`--index-service maybe`) is said the same way, and
`--hints` alone says *--hints needs one of: reset*.

### `--meaning`

These write `config.toml` the way Settings does (keeping your comments and layout), then start a
new search helper with the new settings. See [Search by meaning](../search/meaning.md) and
[Search by meaning on a server](../search/servers.md).

| Flag | Does |
|---|---|
| `--meaning` | Prints `on` when `[search] meaning` is on and its engine is ready (the built-in model downloaded, or a server set), else `off`. With the built-in model on, a second line says where it runs: `Built-in model · on the GPU (Metal)`, `Built-in model · on the CPU`, or on a Mac that could not use its GPU `Built-in model · on the CPU (this Mac has no Metal GPU to use)`. When what was read is kept but not searched, it says why and names `--meaning again` |
| `--meaning cpu` | The built-in model on the CPU only, on a Mac too: sets `meaning_device = "cpu"` |
| `--meaning auto` | The built-in model on the Mac's GPU (Metal) when it can, the CPU elsewhere: sets `meaning_device = "auto"`, the default |
| `--meaning again` | Has every file's meaning read again with the model in use, when what was read is [kept but not searched](../search/servers.md#the-model-changed-under-its-name-what-now), and ends a [pause by hand](../search/idle-reading.md#pause-it-by-hand); else it says that no files wait |
| `--meaning on` | Downloads the built-in model (multilingual-e5-small, about 465 MB) if it is not there, showing `Downloading: 42 %`, then sets `meaning = true`. It does not change `meaning_engine`. With a server on another machine set, it first says where the text of your files is sent, and asks. When `meaning_builtin` names a model from Hugging Face that is not there, it says that model's size and the server and asks `y` first |
| `--meaning off` | Sets `meaning = false`. The model stays on disk |
| `--meaning delete` | Deletes the built-in embedding model. When search by meaning uses it, says what follows, asks `[y/N]`, and sets `meaning = false` ([Deleting the model in use](../search/models.md#deleting-the-model-in-use)) |
| `--meaning ollama [MODEL]` | Uses Ollama on this machine (`http://localhost:11434`) with `MODEL`, default `bge-m3`. When Ollama lacks the model it pulls it first: `Pulling bge-m3 with Ollama…`. Sets `meaning_engine = "ollama"`, `meaning_model` and `meaning = true` |
| `--meaning server URL MODEL` | Uses a server with the OpenAI API at `URL` (for example `http://localhost:8000/api/v1` for Lemonade) with `MODEL`. It first asks the server for its models, so a wrong address fails here, not later. Before that it says what is read again, and where the text of your files is sent when the server is on another machine, and asks. Sets `meaning_engine = "openai"`, `meaning_url`, `meaning_model` and `meaning = true` |
| `--meaning builtin` | Back to the built-in model: sets `meaning_engine = "builtin"`, then does `--meaning on` |
| `--meaning builtin default` | The model the search began with: sets `meaning_builtin = ""` after asking, since another model makes every file's vectors again |
| `--meaning builtin OWNER/REPO[@REVISION]` | A model for the vectors from Hugging Face (a BERT model with `model.safetensors` and `tokenizer.json`): says the size and the server and asks `y` before it downloads the newest revision, when none of the repository is there (nothing changes by that), then says how many files are read again and about how long, asks `y`, and sets `meaning_engine = "builtin"` and `meaning_builtin = "OWNER/REPO@revision"`. With a revision, only a download already there is taken. Without a terminal to answer in (a script), nothing is downloaded and the exit status is 1; `echo y \|` before it answers the first question ([Another model, by name](../search/meaning.md#another-model-by-name)) |
| `--meaning bench [URL MODEL]` | Times the configured model on 64 passages and prints how many it does a second, and how long the files still to go would take at that speed. With `URL MODEL` it tries that OpenAI-API server instead, without changing `config.toml` ([How fast is it here?](../search/meaning.md#how-fast-is-it-here-and-would-another-model-be-faster)) |
| `--meaning ask MODEL` | [Ask](../search/ask.md)'s chat model, on the *Chat server* (`ask_url`) when one is set, else the vectors' server (Ollama here with the built-in model). On Ollama a missing model is pulled first; an OpenAI-style server must list it. Sets `ask_model`. `--meaning ask off` empties it |
| `--meaning ask builtin:qwen3-1.7b` | [The built-in chat model](../search/ask-builtin.md) instead, with no server: downloads it from huggingface.co (or your [model mirror](../search/models.md#where-models-come-from)) once (1.0 GB; `builtin:qwen3-4b` is 2.3 GB, `builtin:qwen3-14b` 8.4 GB), showing `Downloading: 42 %`, then sets `ask_model`. `--meaning ask delete` deletes the built-in chat models (the named ones too). When Ask or its questions about code use one, it says what follows, asks `[y/N]`, and empties `ask_model` and `ask_code_model` where they named one |
| `--meaning ask builtin:OWNER/REPO/FILE.gguf` | Any GGUF file on Hugging Face (or your model mirror) whose architecture the built-in models run (qwen3, qwen2, llama, phi3, gemma3, glm4): its repository listed, its header read (another architecture is refused here), its file and a `tokenizer.json` (its own, or the one of the model it was made from) downloaded and checked, then `ask_model` set. `builtin:OWNER/REPO` lists the repository's GGUF files with their sizes first and asks *Which one (1–9)? Enter alone cancels.* A page's or a file's address after `builtin:` works too ([Any model from Hugging Face](../search/ask-builtin.md#any-model-from-hugging-face)) |

`--meaning server` without both a URL and a model prints
`usage: coxswain --meaning server URL MODEL, e.g. http://localhost:8000/api/v1 nomic-embed-text-v1-GGUF`.
A server that needs an API key reads it from the environment variable named in
`meaning_key_env` ([Configuration](configuration.md#search)); there is no flag for it.

### `--setup-search`

Asks, step by step, what the desktop app's **Set up…** (in *Settings → Overview* or *Finding files*) shows: search
inside files on or off, where the vectors come from (the servers found on this machine, the
built-in model, or a server you name), the model for the vectors, Ask's chat model with a test
question, whether the server uses the graphics card, and *Start with my session*. A number
chooses, **Enter** takes the default (marked `*`), **s** skips; downloads ask *[y/N]* first. See
[Smart search in a few minutes](../search/setup.md).

### `--index-service`

| Flag | Does |
|---|---|
| `--index-service` | Prints `on` or `off`: whether the search helper starts with your session |
| `--index-service on` | Registers the helper with the system (an XDG autostart entry on FreeBSD, the other BSDs and illumos, a systemd user unit on Linux, a LaunchAgent on macOS, a Run entry on Windows) and starts it. The same as Settings → *Finding files* → *Details* → *Background reading* → *Start with my session* |
| `--index-service off` | Removes the registration; the running helper makes way for one that leaves with the apps |

See [The search helper](../search/helper.md).

### `--reading`

| Flag | Does |
|---|---|
| `--reading` | Prints whether background reading is paused, and until when |
| `--reading pause` | Pauses it until `--reading resume`; nothing is read, files just saved included |
| `--reading pause TIME` | For a time: `90m`, `2h`, `1d` (a bare number is minutes), or `tomorrow` (06:00). It ends by itself |
| `--reading resume` | Goes on |

No helper is started for it; one that runs stops within seconds, and one that starts later finds the
pause. See [Reading when the machine is idle](../search/idle-reading.md#will-it-disturb-a-benchmark).

### Exit status

| Status | When |
|---|---|
| `0` | Done, or the app quit normally |
| `1` | `--pick` was cancelled; or a flag's work failed (`--meaning`, `--index-service`, `--reading`, `--models delete`, `--disk clear`, `--hints reset`), or `--models delete` names no such model; it prints `coxswain: …` with the reason |
| `2` | An option, value or folder it does not know (`coxswain --model`, `--meaning of`, `coxswain nowhere`), or a name `--disk clear` does not take; or `config.toml` could not be read at all (no permission): `coxswain: config: …`. The app does not start. A mistake inside the file does not stop it: see [Mistakes](configuration.md#the-file) |

## The desktop app: `coxswain-gui`

`coxswain-gui --help` prints:

```
coxswain-gui [LEFT] [RIGHT]   a folder, or a file to open its folder with the cursor on it
  --pick[=FILE] [--folder] [--multiple] [--save NAME] [--filter EXT,EXT] [--start DIR] [--title TEXT]
                            let another program choose files or folders, or a name to save
                            under: the paths go to FILE or to standard output, one per line;
                            exit 0 when chosen, 1 when cancelled
  --settings[=AREA|OPTION]  start with Settings open: overview, search, previews, modules,
                            games, looks, behaviour, keys, privacy, or an option such as
                            show_hidden
  --duplicates [FOLDER …]   start with Find duplicates scanning these folders (default: this one)
  --version
  --help
The terminal app, coxswain, has the rest: coxswain --help
```

| Flag | Does |
|---|---|
| `LEFT`, `RIGHT` | As in the terminal app. The last session is restored, and the left pane's tab that has `LEFT` is shown and gets the focus; when no tab there has it, it opens as a new one. `RIGHT` is used only when there is no saved session. Started from a desktop menu, where the current folder is `/`, it takes your home folder |
| `--settings` | Opens with the Settings window open, at *Overview* |
| `--settings=search` | …at *Finding files* |
| `--settings=search_meaning` | …at *Finding files*, with *Details → Meaning* open and scrolled to |
| `--settings=ask_model` | …at *Finding files*, with *Details → Ask* open and scrolled to |
| `--settings=models` | …at *Finding files*, with *Built-in models* open ([Built-in models](../search/models.md)) |
| `--settings=disk` | …at *Privacy and updates*, with *Disk use* open ([Disk use](disk-use.md)) |
| `--settings=disk_yours` | …at *Privacy and updates*, with *Disk use* open and scrolled to *Your own files, kept aside by Coxswain* (the cursor on its first row in the terminal app); at *Disk use* when nothing is kept there |
| `--settings=language` | …at *Looks*, scrolled to *Language* ([Languages](../customise/languages.md)) |
| `--settings=overview` | …at *Overview*, where *What's new* is ([Notices and what's new](../panels/notices.md)) |
| `--settings=preview_tools` | …at *Previews*, scrolled to *Preview tools* ([Preview tools in Settings](../previews/tools.md#preview-tools-in-settings)) |
| `--settings=chess_engines` | …at *Games*, scrolled to *Chess engines* ([Choosing an engine](../previews/chess-play.md#choosing-an-engine)) |
| `--settings=chess_positions` | …at *Games*, scrolled to *Position index* ([Chess: position index and opening tree](../previews/chess-positions.md#settings-and-configtoml)) |
| `--settings=AREA` | …at that area: `overview`, `search`, `previews`, `modules`, `games`, `looks`, `behaviour`, `keys`, `privacy` |
| `--settings=OPTION` | …at the area of that option, with its group open, scrolled to it and lit up for a moment: an option's name, such as `check_updates` or `folder_sizes` |
| `--pick[=FILE]` | Pick mode, with the terminal app's flags: one window that only chooses, with a bar to *Choose* (or *Save*) and *Cancel*. Only the paths go to standard output; exit status `0` when chosen, `1` when cancelled (closing the window too), `2` for a flag it does not know. See [Pick mode](pick-mode.md) |
| `--duplicates [FOLDER …]` | Opens *Find duplicates* and scans these folders at once; without folders, the current one. The panes open as usual behind it |
| `--version`, `-V` | Prints `coxswain-gui X.Y.Z` and exits. No window opens, so it works over ssh too |
| `--help`, `-h` | Prints these flags and exits |
| `--index-helper` | Runs as the search helper, with no window: see [below](#the-helper---index-helper) |

`--settings` must come first, then `--duplicates`; everything else is taken as folders. `--pick` comes first too, and everything after it is its flags. Given
both, *Find duplicates* opens (there is one window at a time); Settings is a **Ctrl+,** or **F12** away.
Any other word after `--settings=` opens it at *Overview*; so do the section names of 1.x
(`meaning`, `ask`, `news`, `cloud`), which 2.0 no longer knows.

The desktop app has no `--paths` or `--meaning`: use the terminal app's flags, which work on
the same `config.toml`, the same cache and the same helper. A mistake in `config.toml` costs
only that setting, named in a notice ([Mistakes](configuration.md#the-file)); a `config.toml` it
cannot read at all does not stop it: it starts with every default and prints
`coxswain: config: …; using defaults` on the terminal it was started from.

On FreeBSD, the other BSDs and Linux it needs a display: started where none of `DISPLAY`,
`WAYLAND_DISPLAY` and `GDK_BACKEND` is set (over ssh, on a console), it prints *coxswain-gui: no display to open
the window on…* in your language and exits with status 1. `--version` and `--help` need none.

## The helper: `--index-helper`

`coxswain --index-helper` and `coxswain-gui --index-helper` make the program the
[search helper](../search/helper.md) instead of an app: no window, no panels. The apps start it
by themselves when none runs; you never need to. It leaves ten minutes after the last app has
gone. With `--stay` after it, it does not leave; that is how the session registration
(`--index-service on`) starts it.

## What you see

- The printing flags (`--help`, `--version`, `--paths`, `--config-path`, `--dump-config`, and
  `--meaning` or `--index-service` without a word after them) print to the terminal and exit.
  No window opens.
- `--meaning on` shows the download percentage on one line while it runs; `--meaning ollama`
  shows `Pulling bge-m3 with Ollama…`. Both print nothing when they succeed.
- `coxswain-gui --settings=…` and `--duplicates` open the main window with that dialog on top.

## Settings and config.toml

The flags write these keys:

| Flag | Keys it writes |
|---|---|
| `--meaning on`, `off`, `delete` | `[search] meaning` |
| `--meaning ollama` | `[search] meaning_engine`, `meaning_model`, `meaning` |
| `--meaning server` | `[search] meaning_engine`, `meaning_url`, `meaning_model`, `meaning` |
| `--meaning ask` | `[search] ask_model` |
| `--meaning builtin` | `[search] meaning_engine`, `meaning` |
| `--index-service` | None: it writes the system's session registration, not `config.toml` |

Every other flag changes nothing. See [Configuration: every key](configuration.md).

## Questions

#### How do I find out which version I have?

`coxswain --version` prints `coxswain X.Y.Z`, and `coxswain-gui --version` prints
`coxswain-gui X.Y.Z`. In the desktop app, the title of *Help* (**F1**) and the window title show
it: `Coxswain X.Y.Z`.

#### `coxswain-gui --paths` opened a window.

The desktop app takes arguments it does not know as folders. `coxswain-gui --help` lists the
ones it knows; `coxswain --help` lists the rest.

#### `coxswain-gui` over ssh says there is no display.

There is no screen for its window there. Run it in your desktop session, or use the terminal
app (`coxswain`) over ssh. `ssh -X` forwards X11 and sets `DISPLAY`, but the window is slow
that way.

#### `coxswain --meaning ollama` says it cannot connect.

Ollama must be running on this machine (`ollama serve`) on its usual port 11434. The flag always
talks to Ollama on this machine. For Ollama on another machine, set `meaning_url` in
`config.toml` or use Settings → *Finding files* → *Details* → *Meaning* → *Server*.

#### Can I set the API key for a server on the command line?

No, on purpose: a key on the command line ends up in your shell history. Put it in an
environment variable and name that variable in `[search] meaning_key_env`. The key itself is
never written to `config.toml`.

#### I gave the desktop app two folders and the right pane ignored mine.

With a saved session, the desktop app restores it and only adds `LEFT` as a tab on the left.
`RIGHT` is used on a first start, when there is no session yet.

#### How do I open Settings straight at search by meaning?

`coxswain-gui --settings=search_meaning`: *Finding files*, with *Details → Meaning* open.
`--settings=search` opens *Finding files* at the top, `--settings=ask_model` at *Details → Ask*.
`coxswain --settings=search_meaning` does the same in the terminal app. A desktop menu entry or
a script can use these.

#### Why does `--settings=meaning` open the Overview now?

Since 2.0 `--settings=` takes an area or an option's name: `search_meaning` for `meaning`. The
full answer and every old name: [The Settings window](../customise/settings.md#why-does---settingsmeaning-open-the-overview-now).

#### Does `--dump-config` change my config?

No. It prints to the terminal only. Redirect it with `>` yourself if you want a file; see
[Configuration](configuration.md#questions) before you do.

#### Why does a flag after a folder give an error?

A flag is read only as the first argument. `coxswain ~/src --paths` does not start: it says
`coxswain: unknown option --paths` and `did you mean coxswain --paths?`, with exit status 2.
Put the flag first, on its own: `coxswain --paths`. The desktop app takes such a word as a
folder instead.

---
[← Previous: The terminal app](terminal-app.md) · [Next: Pick mode →](pick-mode.md)
