[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# A first plugin in Python

> **A preview for plugin authors.** No release of Coxswain carries plugins yet. You run your
> plugin with a terminal app built with `--features plugins`
> ([Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins)); both apps
> built that way preview files through it ([Plugins in the apps](using.md)).

This page takes you from nothing to a plugin that shows CSV files as a table whose rows Coxswain
fetches as you scroll, with a Reverse button, tested with `coxswain --plugin test` and installed.
It uses the Python SDK, [`coxswain-plugin`](https://pypi.org/project/coxswain-plugin/) on PyPI
(the repository's `plugins/sdk-python/`), and [componentize-py](https://github.com/bytecodealliance/componentize-py), which turns a Python
program into a WebAssembly component with a whole Python inside.

## Contents

- [What you need](#what-you-need)
- [1. Make the folder](#1-make-the-folder)
- [2. Write the session](#2-write-the-session)
- [3. Build the component](#3-build-the-component)
- [4. Write the manifest](#4-write-the-manifest)
- [5. Test it](#5-test-it)
- [6. Install it](#6-install-it)
- [What the SDK gives you](#what-the-sdk-gives-you)
- [Questions](#questions)

## What you need

| Tool | Why | How |
|---|---|---|
| Python 3.11 or later | Runs componentize-py | Your system's packages |
| The SDK, `coxswain-plugin` | The session class, the builders and the contract | `pip install coxswain-plugin`, in step 1 |
| componentize-py 0.26.0 | Builds the component | `pip install componentize-py==0.26.0`, in step 1 |
| A terminal app built with plugins | Tests and installs it | `cargo build --release -p coxswain --features plugins` in a clone of Coxswain; `coxswain` below is its `target/release/coxswain` (an installed release answers that it is built without plugins) |

## 1. Make the folder

```
mkdir -p csv-preview/package
cd csv-preview
python3 -m venv .venv
. .venv/bin/activate
pip install coxswain-plugin componentize-py==0.26.0
```

The prompt then starts with `(.venv)`: keep that environment active for step 3, since
componentize-py finds the SDK through it (in a new terminal, run the `activate` line again; on
Windows it is `.venv\Scripts\activate`). The plugin is one file, `app.py`.

## 2. Write the session

`app.py`:

```python
import csv
import io

from coxswain_plugin import *

TABLE, BUTTONS = 2, 3


class Table(Plugin):
    def __init__(self, columns, rows, reversed=False):
        self.columns = columns
        self.rows = rows
        self.reversed = reversed

    @classmethod
    def open(cls, kind, offer, state):
        f = io.TextIOWrapper(io.BufferedReader(File.input()), encoding="utf-8", errors="replace", newline="")
        rows = list(csv.reader(f))
        if not rows:
            raise ValueError("an empty file")
        return cls(rows[0], rows[1:], state == b"reversed")

    def view(self):
        v = ViewBuilder("CSV")
        root = v.block(1, 0, split(False))
        v.child(root, "", TABLE, int(self.reversed), table(self.columns, len(self.rows)))
        v.child(root, "", BUTTONS, 0, buttons(button("reverse", "Reverse", key="r")))
        v.status(f"{len(self.rows)} rows")
        v.state(b"reversed" if self.reversed else b"")
        return v.finish()

    def event(self, event):
        match event:
            case Event_Press(value=("reverse", _)):
                self.reversed = not self.reversed
                return Reply.VIEW
        return Reply.SAME

    def fetch(self, block, revision, want):
        if revision != int(self.reversed):
            raise ValueError("stale")
        rows = self.rows[::-1] if self.reversed else self.rows
        r = want.value
        got = rows[r.start : min(r.end, r.start + limits.MAX_FETCH_ROWS)]
        return chunk(Got_Rows([row_of(row, len(self.columns)) for row in got]))

    def text(self, cursor):
        # A thousand rows a call, so no call passes 1 MiB; the next cursor, or None at the end.
        part = self.rows[cursor : cursor + 1000]
        more = cursor + 1000 if cursor + 1000 < len(self.rows) else None
        return "".join(",".join(row) + "\n" for row in part), more


export(Table)
```

- One object of the `Plugin` subclass is one *session*: a preview open on one file. Coxswain
  calls `open` when the preview opens, then `view` for what to draw. `kind` is the id of the
  manifest's `[[reads]]` entry the file matched, so one plugin can read several formats.
- `File.input()` is the file Coxswain hands in, a binary stream you can wrap in
  `io.BufferedReader` and `io.TextIOWrapper`. The plugin never sees a path.
- The view is a list of blocks: here a split holding the table and a row of buttons. The table
  says only how many rows it has; Coxswain asks for the rows on screen with `fetch`, at most 1,000
  a call (`Want_Rows`, a range).
- A press of Reverse (a click, its key **r** when it is free, or the action menu, **Shift+F10**)
  comes to `event`. `Reply.VIEW` makes Coxswain ask for the new `view`. The table's *revision*
  changes with the order, so Coxswain drops the rows it fetched; a fetch for the old revision is
  answered `stale`, and Coxswain fetches again.
- `state` is handed back to `open` when Coxswain reopens a session it stopped after 5 minutes
  without input, so the user comes back to the same order.
- `text` is the text for Find and Ask: from a cursor (0 at the start), at most 1 MiB a call, with
  the next cursor or `None` at the end.
- An exception is a short message shown to the user (at most 1 KiB is kept); the session goes on.

## 3. Build the component

```
componentize-py -w previewer componentize app -o package/csv-preview.wasm
```

This is the build of a plugin without `Parallel`. componentize-py generates the contract's Python bindings itself, from the
`preview.wit` the SDK carries (so give it no `-d`, which would add the contract twice), and bundles
`app.py`, the SDK and the parts of Python's standard library they use. The component is about
18 MB. It imports WASI, which Coxswain gives [sealed](security.md#the-sealed-wasi).

## 4. Write the manifest

`package/plugin.toml`:

```toml
[plugin]
id = "csv-preview"
name = "CSV preview"
publisher = "Your name"
version = "0.1.0"
contract = "0.2"
kind = "wasm"
entry = "csv-preview.wasm"

[[reads]]
id = "csv"
name = "CSV tables"
extensions = ["csv"]
```

Every field and what is refused: [The manifest](manifest.md).

## 5. Test it

```
printf 'name,size\nalpha,1\nbeta,2\n' > sample.csv
coxswain --plugin test package sample.csv
```

```
csv-preview 0.1.0: Runs on this system

sample.csv: read as csv
  terminal: Blocks · CSV
    #1 split, 2
    #2 table, 2 columns, 2 rows
    #3 buttons, 1
  desktop: Blocks · CSV
    #1 split, 2
    #2 table, 2 columns, 2 rows
    #3 buttons, 1
  text for Find and Ask: 15 bytes
  the contract is kept
  fuel 1 040 597 of 5 000 000 000, memory 11.7 MB of 256 MB

all 1 files passed
```

The test opens a session as each app would and checks every answer against the contract. Before
the first file it compiles the component, in a child process; for a component this size that
takes some seconds. It exits 1 when a file fails, so the same line works in your CI. What each
line means: [Testing a plugin on files](install-and-test.md#testing-a-plugin-on-files).

## 6. Install it

```
coxswain --plugin install package
```

It shows the manifest and asks `Install this plugin? [y/N]`. `coxswain --plugin list` shows it,
`coxswain --plugin remove csv-preview` removes it. See [Installing](install-and-test.md#installing).

## What the SDK gives you

| Item | What it does |
|---|---|
| `Plugin`, `export(cls)` | The class a plugin subclasses (`open`, `kind`, `view`, `event`, `fetch`, `open_text`, `text`, `proposed`, `decided`), and the call that makes it the component's export |
| `Reply` | What `event` and `decided` answer: `Reply.VIEW`, `Reply.SAME`, `Reply.propose(proposal)`, `Reply.pick_file(prompt)`, `Reply.message(text)` |
| `File` | `File.input()`, `File.companion(n)`, `File.open(n)`, `size`, `number`, `read_at(offset, length)`; a raw binary stream with `seek`, reads of at most 1 MiB at a time |
| `ViewBuilder` | `block(id, revision, block)`, `child(parent, label, id, revision, block)` under a split (its shares made to add up to 100, at most 8 parts) or tabs, `None` and nothing added when the parent is no container or is full; `status`, `busy`, `state`, `ask`, `finish()` |
| `note`, `fields`, `text`, `table`, `tree` | Blocks, their texts cut to their limits; `text`, `table` and `tree` take a count of lines, rows or roots, fetched as you scroll |
| `button`, `buttons` | Buttons; an id that is empty or starts with `app:` (the app's own actions) raises `ValueError` |
| `split`, `tabs` | Containers for the blocks added with `child` |
| `span`, `link`, `plain`, `row_of`, `chunk` | Spans and lines in roles, a table row of exactly one cell a column, a fetch's answer |
| The contract's types | `View`, `Placed`, `Event_Press`, `Want_Rows`, `Got_Rows`, `Count_AtLeast` … as componentize-py generates them from `preview.wit` |
| `Parallel`, `export_parallel(P)` | Find and Ask's text of a large file on several threads: class method `split` cuts file 0 into chunks, `work` gives a chunk's text ([Text on several threads](contract.md#text-on-several-threads)) |
| `limits` | Every limit, the same numbers Coxswain's host checks (a test holds them to it) |
| `clip(s, max)` | A string cut to `max` bytes of UTF-8 at a character's edge |

The repository's `plugins/samples/python/` is the plugin above for CSV and TSV, with its
`build.sh`; `plugins/sdk-python/bind.sh` generates the bindings outside a component, for an
editor or tests.

## Questions

#### Can Find and Ask read my large file on several threads?

Yes: subclass `Parallel` with a class method `split(kind, parts)` (the chunks, `(offset, length)`
byte ranges of `File.input()`, in order and not overlapping) and `work(kind, offset, length,
cursor)` (one chunk's text read with `File.input().read_at`, and the next cursor, `None` at the
chunk's end), and call `export_parallel(Lines)` at the end of `app.py`, beside `export`. Each
chunk may run in another instance, so `work` cannot see what `split` or `open` kept. Build
against the world that has both, with `-w previewer-threads`.
Coxswain joins the chunks' texts in order. `plugins/samples/python/` cuts a file after line ends.
#### Can a plugin switch between its web view and blocks while the preview is open?

Yes: override `Plugin.switch()`. It is asked after each event answered with `Reply.VIEW`; return `Kind.WEB` or `Kind.BLOCKS`, and Coxswain asks `view` for that kind's view. `export` registers the `switching` export by itself. A switch to a kind the app did not offer (the terminal app offers blocks only) or the
manifest does not name is refused, and the view stays. A refused switch asks the plugin for no view,
so change the plugin's own kind in `view`, when it comes right after `switch()` named a kind, and
forget that kind at the next event. Coxswain checks that view only after the plugin gave it, and
does not tell the plugin when it refuses one (a blocks view that holds a web block, say): the
plugin then takes itself to have switched while Coxswain keeps the old view, so give the new kind
a view Coxswain takes. The sample does all this: its manifest names `kinds = ["web", "blocks"]`
and its package has a `web/` folder. Where the desktop app gives plugins a web view (FreeBSD, the
other BSDs and Linux), its *Web view* button switches to a page of the file, and the page's
*Table* button sends the message `blocks`, which switches back. In the terminal app, and in the
desktop app on macOS and Windows, the switch is refused and the table stays. Its `switch_tests.py` is
for Coxswain's own tests only: leave it out of yours. Build with `-w switcher` instead of `-w previewer` (`-w switcher-threads` with `Parallel` too); a plugin built for `previewer` as before keeps its kind. See [Switching the kind of
view](contract.md#switching-the-kind-of-view).

#### Why is the component 18 MB?

It carries a Python interpreter and the parts of the standard library the plugin imports.
Coxswain compiles it once, when you install it, and keeps the compiled code
([Compiled once, and kept](security.md#compiled-once-and-kept)). A plugin in
[Rust](first-plugin-rust.md) is far smaller.

#### Which version of the package do I take?

The one with your Coxswain's version: each release publishes the package with its own number.
Until the contract is 1.0 it can change between minors, so stay on one minor and build your plugin
again when you move ([The contract](contract.md)).

#### The package cannot be found. What now?

The first release after the registry was set up brings it. Until then, or for a version between
releases, install it from a clone of Coxswain: `pip install ./coxswain/plugins/sdk-python`. The rest of this page
is the same.

#### Who publishes the package?

Coxswain's Release run on GitHub, after the release itself, from the release's commit. No
registry password or token is kept: PyPI trusts that one workflow for a few minutes, and shows with each
file which commit and workflow it came from.

#### Can I use other packages from PyPI?

Pure-Python ones: `pip install` them in the same environment and componentize-py bundles what you import. Packages with C extensions need a
build for WASI, and anything that opens files, sockets or the clock finds nothing there: the
plugin reads only the files Coxswain hands in, through `File`.

#### Where does `print` go?

To the sealed WASI's stdout, which `coxswain --plugin test` shows; in the apps it goes nowhere.

#### What happens to an exception?

The call fails with its message, which Coxswain shows (at most 1 KiB): a `ValueError` or
`Exception` as its text, any other as its type and text (`KeyError: 'name'`). The session goes on;
the next event or fetch is called as usual.

#### Why does a fetch say `stale`?

A block's revision tells Coxswain whether what it fetched still holds. When the content changes
other than by growing (here, reversed), give the block a new revision; a fetch that still names
the old one is answered `raise ValueError("stale")`, and Coxswain fetches again with the new one.

#### Which Python does the plugin run on?

The one componentize-py bundles, not your system's. Your own Python only runs componentize-py and
the SDK's tests.

---
[← Previous: A first plugin in Rust](first-plugin-rust.md) · [Next: A first plugin in JavaScript →](first-plugin-javascript.md)
