[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# A first plugin in Go

> **A preview for plugin authors.** No release of Coxswain carries plugins yet. You run your
> plugin with a terminal app built with `--features plugins`
> ([Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins)); both apps
> built that way preview files through it ([Plugins in the apps](using.md)).

In about twenty minutes this page takes you from nothing to a plugin that shows CSV files as a
table, tested with `coxswain --plugin test` and installed. It uses the Go SDK, the module
`github.com/mwo-dk/coxswain/plugins/sdk-go` in the repository's `plugins/sdk-go/`, and TinyGo,
which builds Go to a WebAssembly component. The same plugin in Rust:
[A first plugin in Rust](first-plugin-rust.md).

## Contents

- [What you need](#what-you-need)
- [1. Make the module](#1-make-the-module)
- [2. Write the reader](#2-write-the-reader)
- [3. Build the component](#3-build-the-component)
- [4. Write the manifest](#4-write-the-manifest)
- [5. Test it](#5-test-it)
- [6. Install it](#6-install-it)
- [What the SDK gives you](#what-the-sdk-gives-you)
- [Questions](#questions)

## What you need

| Tool | Why | How |
|---|---|---|
| Go (1.24 or later) | Builds the bindings, and tests your helpers natively | [go.dev/dl](https://go.dev/dl/) |
| TinyGo 0.34 or later | Builds the component (`-target=wasip2`); the standard Go compiler cannot | [tinygo.org](https://tinygo.org/getting-started/install/) |
| `wasm-tools` | TinyGo calls it to make the component | `cargo install wasm-tools` |
| A clone of Coxswain | The SDK and the contract's `preview.wit` | `git clone https://github.com/mwo-dk/coxswain` |
| A terminal app built with plugins | Tests and installs the plugin | `cargo build --release -p coxswain --features plugins` in the clone; `coxswain` below is its `target/release/coxswain` (an installed release answers that it is built without plugins) |

The sample `plugins/samples/tinygo/` in the clone is a finished plugin of this kind (a TSV
reader); its `build.sh` is the one this page uses.

## 1. Make the module

```
mkdir csv-reader && cd csv-reader
go mod init example.com/csv-reader
```

Point the module at the SDK in your clone (no version of the SDK is released yet, so `replace`
is the way) and add the tool that makes the WASI bindings:

```
go mod edit -require=github.com/mwo-dk/coxswain/plugins/sdk-go@v0.0.0 \
            -replace=github.com/mwo-dk/coxswain/plugins/sdk-go=/path/to/coxswain/plugins/sdk-go
go get -tool go.bytecodealliance.org/cmd/wit-bindgen-go@v0.7.0
go mod tidy
```

Copy `build.sh`, `plugin.toml` and `wit/world.wit` from `plugins/samples/tinygo/` into the
folder. In `build.sh`, change the line that copies `preview.wit` and `parallel.wit` to the path in your clone, and
every `tinygo-sample` to `csv-reader` (`sed -i 's/tinygo-sample/csv-reader/g' build.sh` does
all of them); `world.wit` stays as it is. `build.sh` copies the
contract and TinyGo's own WASI into `wit/deps/`, makes the Go bindings for the WASI your code may
call, and builds with TinyGo.

## 2. Write the reader

`main.go`:

```go
package main

import (
	"bufio"
	"encoding/csv"
	"errors"

	"github.com/mwo-dk/coxswain/plugins/sdk-go/coxswain"
)

// table is one open session: a CSV file as a table.
type table struct {
	coxswain.Base // the methods this plugin does not need: nothing to do
	columns       []string
	rows          [][]string
}

func open(kind string, offer coxswain.Offer, state []byte) (coxswain.Plugin, error) {
	records, err := csv.NewReader(bufio.NewReader(coxswain.Input())).ReadAll()
	if err != nil {
		return nil, err
	}
	if len(records) == 0 {
		return nil, errors.New("an empty file")
	}
	return &table{columns: records[0], rows: records[1:]}, nil
}

func (t *table) View() coxswain.View {
	b := coxswain.NewViewBuilder("CSV")
	b.Block(1, 0, coxswain.Table(t.columns, coxswain.CountExact(uint64(len(t.rows)))))
	return b.Finish()
}

func (t *table) Fetch(block, revision uint32, want coxswain.Want) (coxswain.Chunk, error) {
	r := want.Rows()
	if r == nil {
		return coxswain.Chunk{}, errors.New("not asked for")
	}
	var rows [][]coxswain.Line
	for i := r.Start; i < r.End && i < uint64(len(t.rows)) && len(rows) < coxswain.MaxFetchRows; i++ {
		rows = append(rows, coxswain.RowOf(t.rows[i], len(t.columns)))
	}
	return coxswain.MakeChunk(coxswain.GotRows(rows)), nil
}

func init() { coxswain.Export(open) }

func main() {}
```

- `coxswain.Export` registers the function that opens a session. Coxswain calls it when a preview
  opens; the value it returns is the session, and Coxswain drops it when the preview closes. The
  SDK keeps the sessions; you keep none.
- `coxswain.Input()` is the file Coxswain hands in, an `io.Reader`, `io.Seeker` and
  `io.ReaderAt`. The plugin never sees a path. `kind` is the id of the manifest's `[[reads]]`
  entry the file matched, so one plugin can read several formats.
- `View` says what to draw: here one table that says how many rows it has. Coxswain does not
  get the rows with it; it calls `Fetch` for the ones on screen as the user scrolls.
- The helpers cut what they make to [the contract's limits](contract.md#limits) (256 columns, a
  cell at most 64 KiB, 1,000 rows a fetch, ...): Coxswain refuses a view past a limit as a whole.
  `NewButton` panics on an id Coxswain would refuse (empty, or starting with `app:`), as the other SDKs raise; `WithKey`, `WithPrompt` and `WithTip` set the rest, cut to their limits.
- An error is a short message shown to the user (at most 1 KiB is kept); the session goes on. A
  panic stops the session (TinyGo turns it into a trap): the preview says so, with Open again.
- `main` stays empty: the component's exports are set up in `init`.

## 3. Build the component

```
CARGO_TARGET_DIR=$PWD/target ./build.sh
```

It prints the path of the `.wasm` it made, and puts the package (`plugin.toml` beside the
`.wasm`) in `target/csv-reader/`; edit `plugin.toml` as in step 4 first. The component imports the contract and the WASI TinyGo's
runtime needs, which Coxswain gives [sealed](security.md#the-sealed-wasi): no files, network or
real time.

## 4. Write the manifest

`plugin.toml`, next to the `.wasm` in the package:

```toml
[plugin]
id = "csv-reader"
name = "CSV reader"
publisher = "Your name"
version = "0.1.0"
contract = "0.2"
kind = "wasm"
entry = "csv-reader.wasm"

[[reads]]
id = "csv"
name = "CSV tables"
extensions = ["csv"]
```

Every field and what is refused: [The manifest](manifest.md).

## 5. Test it

```
printf 'name,size\nalpha,1\nbeta,2\n' > sample.csv
coxswain --plugin test target/csv-reader sample.csv
```

It opens a session as each app would, asks for the view, fetches what the view names, and
checks every answer against the contract. It ends with `the contract is kept` for a file that
passes, and exits 1 when a file fails, so the same line works in your CI. What each line means:
[Testing a plugin on files](install-and-test.md#testing-a-plugin-on-files).

Your helpers and parsing need no component to test: put them in a package of their own that
imports only the SDK's `coxswain` package, and `go test` runs them with plain Go. Only
`Export`, `Input` and `OpenFile` need TinyGo and the host; the rest of the SDK, `FileFromBytes`
(a `File` over memory) included, builds and tests natively.

## 6. Install it

```
coxswain --plugin install target/csv-reader
```

It shows the manifest and asks `Install this plugin? [y/N]`. `coxswain --plugin list` shows it,
`coxswain --plugin remove csv-reader` removes it. See [Installing](install-and-test.md#installing).

## What the SDK gives you

| Item | What it does |
|---|---|
| `Plugin`, `Base`, `Export` | The interface a session implements (`View`, `Event`, `Fetch`, `Text`, `Proposed`, `Decided`), a struct to embed for the defaults, and the function that makes your opener the component's export |
| `Kinder` | Optional: `Kind(offer)` picks the kind of view (blocks, or web in the desktop app); blocks by default |
| `Reply` | What an event answers: `ReplySame()`, `ReplyView()` (Coxswain then asks `View`), `ReplyPropose(p)`, `ReplyPickFile(prompt)`, `ReplyMessage(m)` |
| `Input()`, `OpenFile(n)`, `File` | The file handed in, and any other by number (a companion, a file the user picked); `io.Reader`, `io.Seeker`, `io.ReaderAt`, `Size()`; reads of at most 1 MiB at a time |
| `FileFromBytes(b)` | A `File` over memory, for tests |
| `NewViewBuilder(title)` | `Block`, `Child` (under a split or tabs; adds nothing and says false when the parent is no container or is full), `Status`, `Busy`, `State`, `Ask`, `Finish` |
| `Note`, `Fields`, `Text`, `Table`, `Tree`, `Buttons`, `NewButton`, `WithKey`, `WithPrompt`, `WithTip`, `Split`, `Tabs` | Blocks, cut to the limits |
| `Plain`, `NewSpan`, `LinkSpan`, `RowOf`, `Clip` | Lines, spans, a table row of exactly the columns, a string cut at a character's edge |
| `GotRows`, `GotLines`, `GotNodes`, `GotTile`, `GotPage`, `GotHits`, `MakeChunk` | A fetch's answer |
| `MaxTitle`, `MaxList`, `MaxSpan`, ... | Every limit, made from the file Coxswain's host reads |
| `View`, `Block`, `Event`, `Want`, ... | The contract's types under the SDK's name; the rest are in `gen/coxswain/preview/types` |
| `Parallel`, `Part`, `ExportParallel` | Find and Ask's text of a large file on several threads: `Split` cuts file 0 into chunks, `Work` gives a chunk's text ([Text on several threads](contract.md#text-on-several-threads)) |

The bindings in the SDK's `gen/` are made from `preview.wit` by `go generate` and checked in, so
`go get` needs no tools; CI regenerates them and fails on a difference.

## Questions

#### Why TinyGo and not the standard Go compiler?

The standard compiler's `GOOS=wasip1` makes a core module, not a component, and cannot export the
contract's functions. TinyGo 0.34 and later builds components (`-target=wasip2`). It builds most of
Go's standard library; a package that needs goroutines in parallel, `reflect` in depth or `cgo`
may not build.

#### Why does `build.sh` copy files into `wit/deps`?

TinyGo's `--wit-package` reads the world from a folder with every package it uses beside it:
Coxswain's contract and the WASI 0.2.0 that its runtime is built against. They are copies, made
fresh each build, and ignored by git.

#### Can Find and Ask read my large file on several threads?

Yes: implement `coxswain.Parallel` (`Split` returns the chunks, byte ranges of `coxswain.Input()`
in order and not overlapping; `Work` gives one chunk's text, read with `ReadAt`) and call
`coxswain.ExportParallel(yours)` in `init`, beside `coxswain.Export`. Each chunk may run in another
instance, so `Work` cannot see what `Split` or the opener kept in a variable. Coxswain joins the
chunks' texts in order. A plugin that calls `ExportParallel` needs `coxswain:preview/threads@0.2.0` in its world and
`parallel.wit` copied beside `preview.wit` by `build.sh`: copy both from
`plugins/samples/tinygo/`, which cuts a TSV file after line ends. A plugin built as before, with a world of `previewer` alone, needs no change and exports no
`parallel`; its text comes from `Text`.
#### Can a plugin switch between its web view and blocks while the preview is open?

Yes: give the session a `Switch() (coxswain.Kind, bool)` method (the interface `coxswain.Switcher`). It is asked after each event answered with `coxswain.ReplyView()`; answer the new kind and `true`, and Coxswain asks `View` for that kind's view. A switch to a kind the app did not offer (the terminal app offers blocks only) or the
manifest does not name is refused, and the view stays. A refused switch asks the plugin for no view,
so change the plugin's own kind in `View`, when it comes right after `Switch` named a kind, and
forget that kind at the next event. Coxswain checks that view only after the plugin gave it, and
does not tell the plugin when it refuses one (a blocks view that holds a web block, say): the
plugin then takes itself to have switched while Coxswain keeps the old view, so give the new kind
a view Coxswain takes. The sample does all this: its manifest names `kinds = ["web", "blocks"]`
and its package has a `web/` folder. Where the desktop app gives plugins a web view (FreeBSD, the
other BSDs and Linux), its *Web view* button switches to a page of the file, and the page's
*Table* button sends the message `blocks`, which switches back. In the terminal app, and in the
desktop app on macOS and Windows, the switch is refused and the table stays. Its `switch_tests.go` is
for Coxswain's own tests only: leave it out of yours. The SDK's world is `switcher`; a plugin whose own `world.wit` includes `previewer` alone builds as before and keeps its kind: copy `wit/world.wit` from `plugins/samples/tinygo/` to switch. See [Switching the kind of
view](contract.md#switching-the-kind-of-view).

#### Can my plugin print, or read the clock?

Yes, as far as the [sealed WASI](security.md#the-sealed-wasi) lets it: `fmt.Println` shows in
`coxswain --plugin test`; there is no file, network, real time or environment. The sample's
`probe` read lists what each way out gets.

#### Why does my plugin's table show only 1,000 rows at a time?

One `Fetch` answers at most 1,000 rows (`coxswain.MaxFetchRows`); Coxswain asks again as the user
scrolls, so a table of any size works. Say the total in the `Count` of the view, and the preview
shows it.

#### How do I read a companion file?

Name it in the manifest's `companions` (`["*.idx"]` opens `name.idx` beside `name.ext`), then
`coxswain.OpenFile(1)` in the plugin. It is `nil` when the file is not there.

#### Can I use another language?

Rust: [A first plugin in Rust](first-plugin-rust.md). The contract itself, `preview.wit`, is
language-neutral: [Which languages can implement it?](contract.md#which-languages-can-implement-it)

---
[← Previous: A first plugin in JavaScript](first-plugin-javascript.md) · [Next: The manifest →](manifest.md)
