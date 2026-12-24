[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# A first plugin in Rust

> **A preview for plugin authors.** No release of Coxswain carries plugins yet. You run your
> plugin with a terminal app built with `--features plugins`
> ([Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins)); both apps
> built that way preview files through it ([Plugins in the apps](using.md)).

In about fifteen minutes this page takes you from nothing to a plugin that previews CSV files as a
table in both apps, with their text for Find and Ask, tested with `coxswain --plugin test` and
installed. It uses the Rust SDK, the crate `coxswain-plugin` in the repository's `plugins/sdk/`,
on [contract 0.2](contract.md).

## Contents

- [What you need](#what-you-need)
- [1. Make the crate](#1-make-the-crate)
- [2. Write the preview](#2-write-the-preview)
- [3. Build the component](#3-build-the-component)
- [4. Write the manifest](#4-write-the-manifest)
- [5. Test it](#5-test-it)
- [6. Install it](#6-install-it)
- [What the SDK gives you](#what-the-sdk-gives-you)
- [Questions](#questions)

## What you need

| Tool | Why | How |
|---|---|---|
| Rust (stable) with the `wasm32-unknown-unknown` target | Builds the plugin | `rustup target add wasm32-unknown-unknown` |
| `wasm-tools` | Makes the built module a component | `cargo install wasm-tools` |
| A terminal app built with plugins | Tests and installs it | `cargo build --release -p coxswain --features plugins` in a clone of Coxswain; `coxswain` below is that clone's `target/release/coxswain` (an installed release answers that it is built without plugins) |

## 1. Make the crate

```
cargo new --lib csv-preview
cd csv-preview
```

`Cargo.toml`:

```toml
[package]
name = "csv-preview"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
# Released with Coxswain, in step with its version. Before the contract is 1.0 it can change
# between Coxswain's minors: `~` keeps the plugin on the minor it was tested with.
coxswain-plugin = "~3.1"

[profile.release]
opt-level = "s"
lto = true
panic = "abort"
strip = true
```

The SDK is published on [crates.io](https://crates.io/crates/coxswain-plugin) with each release
of Coxswain, in step with its version.

## 2. Write the preview

`src/lib.rs`:

```rust
use coxswain_plugin::*;
use std::io::{BufRead, BufReader};

struct Csv {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Plugin for Csv {
    fn open(_kind: &str, _offer: &Offer, _state: Option<&[u8]>) -> Result<Self, String> {
        let mut lines = BufReader::new(File::input()).lines().map_while(Result::ok);
        let columns = lines.next().ok_or("an empty file")?.split(',').map(String::from).collect();
        let rows = lines.map(|l| l.split(',').map(String::from).collect()).collect();
        Ok(Csv { columns, rows })
    }

    fn view(&self) -> View {
        let mut v = ViewBuilder::new("CSV");
        v.block(1, 0, table(&self.columns, Count::Exact(self.rows.len() as u64)));
        v.status(&format!("{} rows", self.rows.len()));
        v.finish()
    }

    fn fetch(&mut self, _block: u32, _revision: u32, want: Want) -> Result<Chunk, String> {
        let Want::Rows(r) = want else { return Err("not asked for".into()) };
        let rows = self.rows.iter().skip(r.start as usize).take((r.end - r.start) as usize);
        Ok(chunk(Got::Rows(rows.map(|row| row_of(row, self.columns.len())).collect())))
    }

    fn text(&mut self, cursor: u64) -> Result<(String, Option<u64>), String> {
        // A thousand rows a call, the cursor the next row: it grows, and stops at the end.
        let start = cursor as usize;
        let end = (start + 1000).min(self.rows.len());
        let mut text = String::new();
        for row in &self.rows[start.min(end)..end] {
            text.push_str(&row.join(" "));
            text.push('\n');
        }
        Ok((text, (end < self.rows.len()).then_some(end as u64)))
    }
}

coxswain_plugin::export!(Csv);
```

- **A session.** One value of `Csv` is one open preview. Coxswain calls `open` when the preview
  opens, keeps the value while it is open, and drops it when it closes. `kind` is the id of the
  manifest's `[[reads]]` entry the file matched, so one plugin can read several formats; the
  `Offer` says which app asks and its size.
- **The view.** `view` gives what to draw: here one table block, id 1, revision 0, with its
  columns and how many rows there are, and a line for the status bar. The table's rows are not in
  the view.
- **Fetching.** When the table is on screen, Coxswain asks `fetch` for the rows it shows, as a
  range, and again as the user scrolls. `row_of` gives one cell a column, each within its limit.
  A million rows cost no more to open than ten.
- **Find and Ask.** `text` gives the file's text from a cursor of the plugin's own, at most
  1 MiB a call, until it answers no next cursor. Without it Find and Ask find nothing in the file.
- **Errors.** An `Err` is a short message for the user (at most 1 KiB is shown); the session goes
  on.
- **Events.** This preview has none. A plugin with buttons, a sort or a pager answers `event` with
  `Reply::View` (Coxswain then draws `view` again) or `Reply::Same`. A plugin that gives both
  kinds of view can change between them: after an answer of `Reply::View`, `switch` names the
  new kind, one in `offer.kinds` and the manifest's `kinds` other than the one shown, and Coxswain draws `view` as that kind ([Switching the kind of
  view](contract.md#switching-the-kind-of-view)).

(A real CSV preview handles quotes; this one splits on commas to stay short.)

## 3. Build the component

```
cargo build --release --target wasm32-unknown-unknown
mkdir -p package
wasm-tools component new target/wasm32-unknown-unknown/release/csv_preview.wasm -o package/csv-preview.wasm
```

Build for `wasm32-unknown-unknown`: the component imports nothing but the contract, and is
smaller (this one is about 85 KB). A `wasm32-wasip2` build works too; it imports WASI, which
Coxswain gives [sealed](security.md#the-sealed-wasi).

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

`kinds` is left out, so the plugin gives blocks, in both apps; `edits` is left out, so it never
proposes a change. Every field and what is refused: [The manifest](manifest.md).

## 5. Test it

```
printf 'name,size\nalpha,1\nbeta,2\n' > sample.csv
coxswain --plugin test package sample.csv
```

```
csv-preview 0.1.0: Runs on this system

sample.csv: read as csv
  terminal: Blocks · CSV
    #1 table, 2 columns, 2 rows
  desktop: Blocks · CSV
    #1 table, 2 columns, 2 rows
  text for Find and Ask: 15 bytes
  the contract is kept
  fuel 22 913 of 5 000 000 000, memory 1.1 MB of 256 MB

all 1 files passed
```

The test opens a session as each app would, describes the first view, fetches the first rows and
walks the text for Find and Ask. It exits 1 when a file fails, so the same line works in your CI.
What each line means: [Testing a plugin on files](install-and-test.md#testing-a-plugin-on-files).

## 6. Install it

```
coxswain --plugin install package
```

It shows the manifest and asks `Install this plugin? [y/N]`. `coxswain --plugin list` shows it,
`coxswain --plugin remove csv-preview` removes it. See [Installing](install-and-test.md#installing).

A `.csv` file is text, which Coxswain shows itself: to see it through the plugin, choose the
plugin for `csv` under Settings → Plugins → *File types* ([File types](using.md#file-types)).
Then **F3** on a `.csv` file in the terminal app, or the cursor on one in the desktop app, shows
the table.

## What the SDK gives you

| Item | What it does |
|---|---|
| `Plugin`, `export!` | The trait a plugin implements (`open`, `kind`, `view`, `event`, `fetch`, `open_text`, `text`, `proposed`, `decided`; all but `open` and `view` have a default), and the macro that makes it the component's export |
| `Parallel`, `export_parallel!` | Find and Ask's text of a large file on several threads: `split` cuts file 0 into chunks, `work` gives a chunk's text; the macro adds the `parallel` export beside `export!`'s ([Text on several threads](contract.md#text-on-several-threads)) |
| `Reply` | The answer to an event: `View`, `Same`, `Propose`, `PickFile`, `Message` (to the sealed web view) |
| `File` | `File::input()`, `File::companion(n)`, `File::open(n)` (a file the user picked too), `number()`, `size()`, `read_at(offset, length)`, `Read` and `Seek`; reads of at most 1 MiB at a time |
| `ViewBuilder` | A view block by block: `block` adds one at the root, `child` one under a split (which shares its space evenly) or tabs; `status`, `busy`, `state`, `ask`, `finish` |
| `note`, `fields`, `text`, `table`, `tree`, `buttons`, `button`, `split`, `tabs` | Blocks, each cut to its limits |
| `plain`, `span`, `link` | A line of plain text, a run of text in a role, a link |
| `row_of`, `chunk` | A table row with one cell a column; a fetch's answer without marks |
| `clip` | A string cut at a character's edge |
| `limits` | Every limit, the same file Coxswain's host reads |
| The contract's types | `View`, `Block`, `Event`, `Want`, `Got`, `Chunk`, `Count`, `Proposal` and the rest, as `preview.wit` names them |

The crate's own documentation: `cargo doc --open -p coxswain-plugin` in your plugin's folder.
The sample plugin in the repository, `plugins/sample/`, shows every block, a web view, a
proposal and each way a plugin can break the contract.

## Questions

#### Why not `wasm32-wasip2`?

You can: a component built for it imports WASI for the standard library's printing, time and
randomness, and Coxswain gives a [sealed WASI](security.md#the-sealed-wasi) (no files, network or
real time). `wasm32-unknown-unknown` imports nothing but the contract, so its component is
smaller and has less to check; `println!` there goes nowhere, while under `wasm32-wasip2` it shows
in `coxswain --plugin test`.

#### My file is large. Does `open` have to read it whole?

No, and for a large file it should not: a session has 256 MiB of memory and each call
5,000,000,000 fuel. Read what the first view needs, and the rest in `fetch` when it is asked for:
`File::read_at` reads any range, and the plugin keeps what it learned (where each row starts) from
one call to the next. A view whose count is still growing says `Count::AtLeast` and `busy`, and
Coxswain sends ticks while it counts on.

#### Can Find and Ask read my large file on several threads?

Yes: implement `Parallel` for your type and add `coxswain_plugin::export_parallel!(MyType);`
under `export!`. `split` returns the chunks (byte ranges of `File::input()`, in order, not
overlapping); `work` gives one chunk's text, reading the chunk with `File::read_at`. Each chunk
may run in another instance, so `work` cannot see what `split` or `open` kept. Coxswain joins the
chunks' texts in order; `plugins/sample/` cuts a file a line a chunk.

#### How do I add a button?

Put a `buttons` block in the view, beside the table under a `split`, with `button("reverse",
"Reverse")`, and answer `Event::Press` in `event`: change what the table shows, give the table a
new revision so Coxswain fetches it again, and return `Reply::View`. The id must not start with
`app:`. Coxswain shows the button in the preview, in **Shift+F10** and in F9, with the plugin's
name first.

#### The test says the plugin ran out of fuel. What now?

Fuel counts WebAssembly instructions, 5 billion a call by default. Read the file in large pieces
(wrap `File` in a `BufReader`), do less in `open` and more in `fetch`, and give the text for Find
and Ask in several calls.

#### How do I read a companion file?

Name it in the manifest's `companions` (`["*.idx"]` opens `name.idx` beside `name.ext`), then
`File::companion(1)` in the plugin. It is `None` when the file is not there.

#### Can I write a plugin in another language?

Yes: [Python](first-plugin-python.md), [JavaScript](first-plugin-javascript.md) and
[Go](first-plugin-go.md) each have an SDK and a sample in the repository, built from the same
contract. The contract itself, `preview.wit`, is language-neutral:
[Which languages can implement it?](contract.md#which-languages-can-implement-it)

---
[← Previous: The plugin design](design.md) · [Next: A first plugin in Python →](first-plugin-python.md)
