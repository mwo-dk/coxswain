[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# A first plugin in Rust

> **A preview for plugin authors.** No release of Coxswain carries plugins yet. You run your
> plugin with a terminal app built with `--features plugins`
> ([Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins)); neither
> app previews files through a plugin yet ([#1199](https://github.com/mwo-dk/coxswain/issues/1199)).

In about fifteen minutes this page takes you from nothing to a plugin that shows CSV files as a
table, tested with `coxswain --plugin test` and installed. It uses the Rust SDK, the crate
`coxswain-plugin` in the repository's `plugins/sdk/`.

## Contents

- [What you need](#what-you-need)
- [1. Make the crate](#1-make-the-crate)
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
| Rust (stable) with the `wasm32-unknown-unknown` target | Builds the plugin | `rustup target add wasm32-unknown-unknown` |
| `wasm-tools` | Makes the built module a component | `cargo install wasm-tools` |
| A terminal app built with plugins | Tests and installs it | `cargo build --release -p coxswain --features plugins` in a clone of Coxswain; `coxswain` below is that clone's `target/release/coxswain` (an installed release answers that it is built without plugins) |

## 1. Make the crate

```
cargo new --lib csv-reader
cd csv-reader
```

`Cargo.toml`:

```toml
[package]
name = "csv-reader"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
# Until the first release that publishes the SDK: from the repository (pin a commit, `rev = "…"`).
coxswain-plugin = { git = "https://github.com/mwo-dk/coxswain", branch = "master" }
# From then on, from crates.io, the version of Coxswain you test with (`~` keeps its minor:
# the contract can change between minors before 1.0):
# coxswain-plugin = "~X.Y.Z"

[profile.release]
opt-level = "s"
lto = true
panic = "abort"
strip = true
```

The SDK is published on [crates.io](https://crates.io/crates/coxswain-plugin) with each release
of Coxswain, in step with its version; the next release is the first. Until it is there, take it
from the repository as above.

## 2. Write the reader

`src/lib.rs`:

```rust
use coxswain_plugin::{File, Preview, Reader, TableBuilder, preview};
use std::io::{BufRead, BufReader};

struct Csv;

impl Reader for Csv {
    fn read_file(_kind: String) -> Result<Preview, String> {
        let mut lines = BufReader::new(File::input()).lines();
        let header = lines.next().ok_or("an empty file")?.map_err(|e| e.to_string())?;
        let mut table = TableBuilder::new(header.split(',').map(String::from).collect());
        for line in lines {
            let line = line.map_err(|e| e.to_string())?;
            // Past 1,000 rows a row is only counted, so the total is right.
            table.push(line.split(',').map(String::from).collect());
        }
        Ok(preview("CSV", "", table.finish()))
    }
}

coxswain_plugin::export!(Csv);
```

- `Reader::read_file` is the one function a plugin exports. `kind` is the id of the manifest's
  `[[reads]]` entry the file matched, so one plugin can read several formats.
- `File::input()` is the file Coxswain hands in, with `Read` and `Seek`. The plugin never sees a
  path.
- `TableBuilder` keeps the table within [the contract's limits](contract.md#limits): 256 columns,
  1,000 rows, 16 MiB, a cell at most 64 KiB. A row with too few cells is filled, one with too many
  cut.
- An `Err` is a short message shown to the user (at most 1 KiB is kept).

(A real CSV reader handles quotes; this one splits on commas to stay short.)

## 3. Build the component

```
cargo build --release --target wasm32-unknown-unknown
mkdir -p package
wasm-tools component new target/wasm32-unknown-unknown/release/csv_reader.wasm -o package/csv-reader.wasm
```

Build for `wasm32-unknown-unknown`: the component imports nothing but the contract, and is
smaller. A `wasm32-wasip2` build works too; it imports WASI, which Coxswain gives
[sealed](security.md#the-sealed-wasi).

## 4. Write the manifest

`package/plugin.toml`:

```toml
[plugin]
id = "csv-reader"
name = "CSV reader"
publisher = "Your name"
version = "0.1.0"
contract = "0.1"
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
coxswain --plugin test package sample.csv
```

```
csv-reader 0.1.0: Runs on this system

sample.csv: read as csv
  table: CSV
    2 × 2/2
    name | size
    alpha | 1
    beta | 2
  the contract is kept
  fuel 22 606 of 5 000 000 000, memory 1.1 MB of 256 MB

all 1 files passed
```

It exits 1 when a file fails, so the same line works in your CI. What each line means:
[Testing a plugin on files](install-and-test.md#testing-a-plugin-on-files).

## 6. Install it

```
coxswain --plugin install package
```

It shows the manifest and asks `Install this plugin? [y/N]`. `coxswain --plugin list` shows it,
`coxswain --plugin remove csv-reader` removes it. See [Installing](install-and-test.md#installing).

## What the SDK gives you

| Item | What it does |
|---|---|
| `Reader`, `export!` | The trait a plugin implements, and the macro that makes it the component's export |
| `File` | `File::input()`, `File::companion(n)`, `size()`, `read_at(offset, length)`, `Read` and `Seek`; reads of at most 1 MiB at a time |
| `preview(title, text, content)` | A preview, the title cut to 256 bytes and the text for Find and Ask to 16 MiB |
| `text(s)` | Text content, cut to 16 MiB |
| `TableBuilder` | Columns, rows pushed one at a time; `is_full()`, `finish()` (the total is the rows pushed) or `finish_with_total` |
| `TreeBuilder` | Nodes in pre-order with their depth (fixed to at most one deeper than the node before), at most 100,000 nodes and 32 MiB of labels |
| `GameBuilder` | A board game: pieces, the start position, then each move with the position after it; checks every board |
| `picture(format, data, alt)` | A PNG or SVG, checked as Coxswain checks it |
| `limits` | Every limit, the same file Coxswain's host reads |
| `clip(s, max)` | A string cut at a character's edge |

The crate's own documentation: `cargo doc --open -p coxswain-plugin` in your plugin's folder.

## Questions

#### Why not `wasm32-wasip2`?

You can: a component built for it imports WASI for the standard library's printing, time and
randomness, and Coxswain gives a [sealed WASI](security.md#the-sealed-wasi) (no files, network or
real time). `wasm32-unknown-unknown` imports nothing but the contract, so its component is
smaller and has less to check; `println!` there goes nowhere, while under `wasm32-wasip2` it shows
in `coxswain --plugin test`.

#### My table shows only 1,000 rows. Why?

A preview holds the first page of a table: 1,000 rows at most in contract 0.1. `TableBuilder`
keeps the first 1,000 and counts the rest, so the preview can say how many there are.

#### The test says the plugin ran out of fuel. What now?

Fuel counts WebAssembly instructions, 5 billion by default. Read the file in large pieces (wrap
`File` in a `BufReader`), stop once the table is full (`is_full()`), and give the total with
`finish_with_total` when you know it without reading every row.

#### How do I read a companion file?

Name it in the manifest's `companions` (`["*.idx"]` opens `name.idx` beside `name.ext`), then
`File::companion(1)` in the plugin. It is `None` when the file is not there.

#### Can I write a plugin in another language?

Go, with TinyGo: `plugins/samples/tinygo/` in the repository is a TSV reader, and its `build.sh`
shows the steps. JavaScript and Python components are too large for today's limits
([#1216](https://github.com/mwo-dk/coxswain/issues/1216)). The contract itself, `plugin.wit`, is
language-neutral: [Which languages can implement it?](contract.md#which-languages-can-implement-it)

---
[← Previous: The plugin design](design.md) · [Next: The manifest →](manifest.md)
