[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Names everywhere

Every file and folder on the machine is in the name index, so Find gets any of them by name
in milliseconds: 1.4 million files in under 10 ms on a laptop. It needs nothing to be turned on.

![The terminal app's Find with "*.rs|*.toml src/" typed: NAMES, five hits, two of them inside rocket-src.zip](../screenshots/tui-search.png)
*Names everywhere: `*.rs|*.toml src/` finds Rust and TOML files in any `src` folder.*

## How to use it

1. **Alt+F7** or **Ctrl+F** opens [Find](find-file.md). Names are its *Names* group, first
   for a word or two, after *In files* and *About this* for three words or a question.
2. Type part of a name, or use the [name syntax](name-syntax.md): `ext:pdf invoice !draft`. A
   query with name syntax shows names only; **Tab** to the *Names* kind shows names alone for any
   query, all of them.
3. **Enter** goes to the hit; **F4** edits it; **F3** views it (terminal app).

For names in this folder only, switch the scope with **Ctrl+F** inside Find (below).

## What you see

The *Names* group: its heading counts them (*5 of 128*; in *All* the first five show, *123 more:
Enter shows them all* follows). Each hit is a name and its folder. A name that is your whole
query (`launch` for *launch*, in any case) comes first, then what is in your home folder, then
the rest. A [local model](../files/local-models.md#can-i-find-a-model-by-its-name) in Ollama's
store or the Hugging Face cache is also found by its model's name (`llama3.2:3b`), shown under
the hit; those come first. Under the list: *1,402,311
files indexed*. While the first index is built, ` · building index…` is added and hits come in as
the walk goes.

## How it stays current

| When | What happens |
|---|---|
| At start | The index saved in Coxswain's cache folder (`index.bin`) loads, in about 90 ms, so searching works at once |
| Right after | A fresh index is built in the background; the saved one answers meanwhile |
| All the time | The file watcher (kqueue on the BSDs, event ports on illumos, inotify on Linux, FSEvents on macOS, ReadDirectoryChangesW on Windows) adds and removes names: a new file can be found within a second. A folder made since is watched as soon as it appears, with what is in it |
| Every hour | The whole index is built again, which catches anything the watcher missed |

**What is indexed:** all of `/` on the BSDs, illumos, Linux and macOS, every fixed drive on Windows. Hidden files and
folders are indexed like any other. **Left out:** `/proc`, `/sys`, `/dev`, `/run` and
`/tmp/.X11-unix` by default (on the BSDs `/proc`, `/dev` and `/tmp/.X11-unix`; on illumos also
`/devices` and `/system`). In `name_exclude`, a path skips that tree and a bare name (`node_modules`)
skips every folder of that name.

The index is held by the [search helper](helper.md) and shared by every window and terminal app.
If the helper cannot be reached, each app builds a name index of its own.

## Names in this folder

Press **Ctrl+F** (or **Alt+F7**) inside Find: the scope at the right of the field switches from
*Everywhere* to *In projects* (the active panel's folder; `[in projects]` in the terminal app),
and names, like every other group, come from that folder and everything below it. The same index
answers it, so it is as fast, and the syntax is the same. Press it again for everywhere.

## How names stay fast

The index (`crates/coxswain-core/src/index.rs`) keeps each name once in a `\0`-separated byte
buffer, with a 12-byte node per entry (parent, offset, length, flags). A query runs one SIMD
`memmem` scan over that buffer, split across all cores; full paths are built only for hits. Run
`cargo run --release -p coxswain-core --example bench -- /` to measure it on your machine.

Known limits: on Linux, inotify needs one watch per folder, so past `fs.inotify.max_user_watches`
the hourly rebuild catches changes (fanotify would remove the limit, but needs root). On Windows
the first index comes from a folder walk; reading the MFT and USN journal directly, as Everything
does, would make cold starts faster.

## Settings and config.toml

Under `[search]`. In the desktop app they are under *Settings → Finding files → Details*:
`name_roots` is *Where names are found*, `name_exclude` *Never indexed* and `watch` *Follow changes as they
happen* (in *Folders*), `max_results` *Most hits* (in *What is read*). Before 2.0 the first two
were `roots` and `exclude`; the first start of 2.0 renames them in `config.toml`
([Renamed in 2.0](../reference/configuration.md#renamed-in-20)).

| Key | Type | Default | Does |
|---|---|---|---|
| `name_roots` | list of paths | `[]` | Where the name index looks; empty is `/`, or every fixed drive on Windows |
| `name_exclude` | list of strings | `["/proc", "/sys", "/dev", "/run", "/tmp/.X11-unix"]` | Paths and folder names left out of the name index. Listing it replaces the default. On the BSDs `["/proc", "/dev", "/tmp/.X11-unix"]`, on illumos `["/proc", "/dev", "/devices", "/system", "/tmp/.X11-unix"]`: the trees each system's kernel makes up |
| `watch` | bool | `true` | Follow changes live. Off: only the hourly rebuild updates the index |
| `max_results` | number | `10000` | Most hits of one search |

## In the terminal app

The same index, groups, scope and syntax. **F1** in Find lists the syntax. The terminal app shows up to
`max_results` hits, as many as fit; the desktop app lists the first 500.

## Questions

#### Why does a file I just made not show up?

The watcher reports it within a second. On Linux the watcher needs one inotify watch per folder;
with more folders than `fs.inotify.max_user_watches` allows, changes in the rest are caught only by
the hourly rebuild. Raise the limit (`sysctl fs.inotify.max_user_watches=1048576`) or wait. With
`watch = false`, only the hourly rebuild updates the index.

#### Why do I see files from `.cache` and `node_modules`?

Every name on the machine is indexed, hidden ones included. Leave them out of one search with
`!.cache` or `!node_modules/`, or out of the index with
`name_exclude = ["/proc", "/sys", "/dev", "/run", "node_modules", ".cache"]` (listing `name_exclude` replaces
the default list, so repeat what you want to keep).

#### Why does the first search after installing say "building index"?

There is no saved index yet. Hits come in as the walk goes: a few seconds to a minute on a large
disk. From the second start on, the saved index answers at once.

#### Can I index only some folders?

Yes: `name_roots = ["/home/me", "/mnt/data"]` under `[search]`. Empty means the whole machine.

#### My `roots` and `exclude` under `[search]` stopped working.

2.0 renamed them `name_roots` and `name_exclude`, the names Settings uses. The first start of 2.0
renames them in `config.toml` for you and says so in a notice; an old name written in afterwards
is ignored. See [Renamed in 2.0](../reference/configuration.md#renamed-in-20).

#### Does the name index read my files?

No. It holds names and folders only. Reading the text is separate and optional: Find's *In
files* group ([Text in files](text.md)).

#### Why does Find "In projects" miss a file I can see in the panel?

It searches the index, which leaves out the folders in `name_exclude`. If the file is in one of
them, open the folder and use [Quick search](../panels/quick-search.md), or narrow `name_exclude`.

#### Why is a file with a `�` in its name not found?

Its name is not valid text, and a hit would lead to the file that has the shown name, if there is
one. Such files, and what is in folders with such names, are left out of Find. Rename them in the
terminal app to have them found.

#### Does it slow the machine down?

The saved index loads at once; the fresh build after a start and the hourly rebuild walk the disk
in the background. A search is a single scan of memory, over in milliseconds.

---
[← Previous: Find](find-file.md) · [Next: Name syntax →](name-syntax.md)
