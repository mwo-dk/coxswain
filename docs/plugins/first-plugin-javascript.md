[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# A first plugin in JavaScript

> **A preview for plugin authors.** No release of Coxswain carries plugins yet. You run your
> plugin with a terminal app built with `--features plugins`
> ([Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins)); both apps
> built that way preview files through it ([Plugins in the apps](using.md)).

This page takes you from nothing to a plugin that shows CSV files as a table whose rows Coxswain
fetches as you scroll, with a button that turns the rows round, tested with
`coxswain --plugin test` and installed. It uses the JavaScript SDK,
[`coxswain-plugin`](https://www.npmjs.com/package/coxswain-plugin) on npm (the repository's `plugins/sdk-js/`), and `jco componentize`, which puts your
code and a JavaScript engine (StarlingMonkey) into one WebAssembly component. The finished
plugin is the repository's sample, `plugins/samples/js/`.

## Contents

- [What you need](#what-you-need)
- [1. Make the package](#1-make-the-package)
- [2. Write the plugin](#2-write-the-plugin)
- [3. Build the component](#3-build-the-component)
- [4. Write the manifest](#4-write-the-manifest)
- [5. Test it](#5-test-it)
- [6. Install it](#6-install-it)
- [What the SDK gives you](#what-the-sdk-gives-you)
- [Questions](#questions)

## What you need

| Tool | Why | How |
|---|---|---|
| Node.js 22 or later, with npm | Runs `jco` | Your system's package, or <https://nodejs.org> |
| The SDK, `coxswain-plugin` | The plugin class, the builders and the contract | `npm install coxswain-plugin`, in step 1 |
| A terminal app built with plugins | Tests and installs it | `cargo build --release -p coxswain --features plugins` in a clone of Coxswain; `coxswain` below is its `target/release/coxswain` (an installed release answers that it is built without plugins) |

## 1. Make the package

```
mkdir csv-preview
cd csv-preview
```

`package.json`:

```json
{
  "name": "csv-preview",
  "private": true,
  "type": "module"
}
```

```
npm install --save-prefix="~" coxswain-plugin
npm install --save-dev --save-exact @bytecodealliance/componentize-js@0.23.0 @bytecodealliance/jco@1.43.0
```

`~` keeps the SDK on one minor of Coxswain. The tools' versions are the ones the sample is built and tested with. They bring about
360 MB into `node_modules/`, most of it the engine and the tools that build with it.

## 2. Write the plugin

`plugin.js`:

```js
import { File, Plugin, Reply, ViewBuilder, button, buttons, chunk, exact, exportPlugin, limits, rowOf, split, table } from "coxswain-plugin";

class Csv extends Plugin {
  static open(kind, offer, state) {
    const lines = File.input().text().split(/\r?\n/).filter((l) => l !== "");
    if (!lines.length) throw "an empty file";
    const [head, ...rest] = lines.map((l) => l.split(","));
    return new Csv(head, rest);
  }

  constructor(columns, rows) {
    super();
    this.columns = columns;
    this.rows = rows;
    this.reversed = false;
  }

  view() {
    const v = new ViewBuilder("CSV");
    const root = v.block(0, 0, split(false));
    v.child(root, "", 1, this.reversed ? 1 : 0, table(this.columns, exact(this.rows.length)));
    v.child(root, "", 2, 0, buttons([button("reverse", "Reverse", { key: "r" })]));
    return v.finish();
  }

  event(e) {
    if (e.tag !== "press" || e.val[0] !== "reverse") return Reply.Same;
    this.reversed = !this.reversed;
    return Reply.View;
  }

  fetch(block, revision, want) {
    if (want.tag !== "rows") throw "nothing to fetch";
    if (revision !== (this.reversed ? 1 : 0)) throw "stale";
    const n = this.rows.length;
    const start = Math.min(Number(want.val.start), n);
    const end = Math.min(Number(want.val.end), n, start + limits.MAX_FETCH_ROWS);
    const rows = [];
    for (let i = start; i < end; i++) rows.push(rowOf(this.rows[this.reversed ? n - 1 - i : i], this.columns.length));
    return chunk({ tag: "rows", val: rows });
  }

  text(cursor) {
    return [[this.columns, ...this.rows].map((r) => r.join("\t")).join("\n"), undefined];
  }
}

export const preview = exportPlugin(Csv);
```

What happens:

- Coxswain calls `Csv.open` when the preview opens; the object it gives is the session, alive
  while the preview is open. `File.input()` is the file asked about, read through Coxswain.
- `view()` is what Coxswain draws: a split holding a table and a row of buttons. The table says
  only how many rows there are; Coxswain asks for the rows on screen with `fetch`, at most 1,000
  a call.
- Pressing **Reverse** (or **r** while the preview has the focus) is the event `press`. The
  plugin answers `Reply.View`, and Coxswain draws `view()` again. The table's revision changes,
  so Coxswain drops the rows it fetched and fetches them again in the new order.
- `text` gives the text for Find and Ask.
- A thrown string is a short message for the user; the session goes on.

The contract's values follow `jco`'s rules: a variant is `{ tag, val }`, an enum a string
(`"blocks"`), a 64-bit number a `BigInt` (`want.val.start`), `option` a value or `undefined`.

## 3. Build the component

```
mkdir -p package
npx jco componentize plugin.js --bundle \
  --wit node_modules/coxswain-plugin/wit/preview.wit --world-name previewer \
  --disable http fetch-event -o package/csv-preview.wasm
```

This is the build of a plugin without `Parallel`. `--bundle` puts the SDK into the one module the engine runs. `--disable http fetch-event` is
needed: without it the component imports `wasi:http`, which Coxswain refuses. The rest of WASI
(stdout, clocks, random numbers) Coxswain gives [sealed](security.md#the-sealed-wasi). The
component is about 13 MB.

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
    #0 split, 2
    #1 table, 2 columns, 2 rows
    #2 buttons, 1
  desktop: Blocks · CSV
    #0 split, 2
    #1 table, 2 columns, 2 rows
    #2 buttons, 1
  text for Find and Ask: 24 bytes
  the contract is kept
  fuel 3 305 204 of 5 000 000 000, memory 9.1 MB of 256 MB

all 1 files passed
```

The first test of a component compiles it, which takes a few seconds on every core. It exits 1
when a file fails, so the same line works in your CI. What each line means:
[Testing a plugin on files](install-and-test.md#testing-a-plugin-on-files).

## 6. Install it

```
coxswain --plugin install package
```

It shows the manifest and asks `Install this plugin? [y/N]`. Installing compiles the component
once and keeps the result, so a preview opens at once afterwards. `coxswain --plugin list` shows
it, `coxswain --plugin remove csv-preview` removes it. See
[Installing](install-and-test.md#installing).

## What the SDK gives you

| Item | What it does |
|---|---|
| `Plugin` | The class a plugin extends: `static open(kind, offer, state)`, `view()`, and as needed `kind(offer)`, `event(e)`, `fetch(block, revision, want)`, `static openText(kind)`, `text(cursor)`, `proposed(offset, length)`, `decided(saved)` |
| `exportPlugin(P)` | The `preview` interface's export over your class: `export const preview = exportPlugin(P)` |
| `Reply` | What `event` and `decided` answer: `Reply.View`, `Reply.Same`, `Reply.propose(p)`, `Reply.pickFile(prompt)`, `Reply.message(m)` |
| `File` | `File.input()`, `File.companion(n)`, `File.open(n)`; `size` (a `BigInt`), `readAt(offset, length)`, `bytes()`, `text()`; reads of at most 1 MiB a call |
| `ViewBuilder` | `block(id, revision, block)`, `child(parent, label, id, revision, block)` under a split or tabs (shares adding up to 100; `undefined` when the parent has no room), `status`, `busy`, `state`, `ask`, `finish()` |
| `note`, `fields`, `text`, `table`, `tree`, `buttons`, `button`, `split`, `tabs` | Blocks, each text cut to its limit |
| `span`, `link`, `plain`, `rowOf`, `chunk`, `exact`, `atLeast` | Lines, table rows, a fetch's answer, counts |
| `Parallel`, `exportParallel(P)` | Find and Ask's text of a large file on several threads: static `split` cuts file 0 into chunks, static `work` gives a chunk's text; `export const parallel = exportParallel(P)` ([Text on several threads](contract.md#text-on-several-threads)) |
| `limits` | Every limit, made by `npm run bind` from the host's own |
| `clip(s, max)` | A string cut to `max` UTF-8 bytes at a character's edge |

The contract's types, generated from `preview.wit` by `jco guest-types`, are in the package's
`types/`; an editor that reads JSDoc shows them.

## Questions

#### Why is the component so large, and slow the first time?

It holds a whole JavaScript engine. Coxswain compiles it once, in a process of its own on every
core, when you test or install it, and keeps the result; Coxswain allows a component like this up
to 64 MB and 60 s of compiling ([#1216](https://github.com/mwo-dk/coxswain/issues/1216)). A Rust
plugin is about 60 KB and compiles in a tenth of a second.

#### The build says it could not resolve `coxswain:preview/host@0.2.0`. Is that a fault?

No. That module is the contract's import, which the component gets from Coxswain; the bundler
only notes that it leaves it out of the bundle.

#### The test says the component imports `wasi:http`. What now?

Build it with `--disable http fetch-event`, as in step 3. Coxswain gives a plugin no network, so
it refuses a component that imports it.

#### Can Find and Ask read my large file on several threads?

Yes: extend `Parallel` with a static `split(kind, parts)` (the chunks, `[offset, length]` byte
ranges of `File.input()`, in order and not overlapping) and a static `work(kind, offset, length,
cursor)` (one chunk's text with `File.input().readAt`, and the next cursor), and export it beside
`preview`: `export const parallel = exportParallel(Lines);`. Each chunk may run in another
instance, so `work` cannot see what `split` or `open` kept in a variable. Build against the world
that has both, with `--wit node_modules/coxswain-plugin/wit --world-name previewer-threads`
(the folder, not `preview.wit` alone). Coxswain joins the chunks' texts in order.
`plugins/samples/js/` cuts a file after line ends.
#### Can a plugin switch between its web view and blocks while the preview is open?

Yes: override `switch()` in your plugin class. It is asked after each event answered with `Reply.View`; return `"web"` or `"blocks"`, and Coxswain asks `view()` for that kind's view. Add `export const switching = exportSwitching(preview);` beside `preview`. A switch to a kind the app did not offer (the terminal app offers blocks only) or the
manifest does not name is refused, and the view stays. A refused switch asks the plugin for no view,
so change the plugin's own kind in `view()`, when it comes right after `switch()` named a kind, and
forget that kind at the next event. Coxswain checks that view only after the plugin gave it, and
does not tell the plugin when it refuses one (a blocks view that holds a web block, say): the
plugin then takes itself to have switched while Coxswain keeps the old view, so give the new kind
a view Coxswain takes. The sample does all this: its manifest names `kinds = ["web", "blocks"]`
and its package has a `web/` folder. Where the desktop app gives plugins a web view (FreeBSD, the
other BSDs and Linux), its *Web view* button switches to a page of the file, and the page's
*Table* button sends the message `blocks`, which switches back. In the terminal app, and in the
desktop app on macOS and Windows, the switch is refused and the table stays. Its `src/switch-tests.js` is
for Coxswain's own tests only: leave it out of yours. Build against the world `switcher` instead of `previewer` (`--world-name switcher`; `switcher-threads` with `Parallel` too); a plugin built for `previewer` as before keeps its kind. See [Switching the kind of
view](contract.md#switching-the-kind-of-view).

#### Which version of the package do I take?

The one with your Coxswain's version: each release publishes the package with its own number.
Until the contract is 1.0 it can change between minors, so stay on one minor and build your plugin
again when you move ([The contract](contract.md)).

#### The package cannot be found. What now?

The first release after the registry was set up brings it. Until then, or for a version between
releases, install it from a clone of Coxswain: `npm install ../coxswain/plugins/sdk-js`. The rest of this page
is the same.

#### Who publishes the package?

Coxswain's Release run on GitHub, after the release itself, from the release's commit. No
registry password or token is kept: npm trusts that one workflow for a few minutes, and shows with each
file which commit and workflow it came from.

#### Can I use TypeScript?

Yes: `jco componentize` bundles a `.ts` file as it does a `.js` one. The contract's types are
declared as modules (`coxswain:preview/types@0.2.0`) in `node_modules/coxswain-plugin/types/`.

#### Can I use npm packages in my plugin?

Those that need no Node.js and no network, yes: `--bundle` puts them into the component. The
plugin reads files only through `File`, never by a path.

#### How do I read a companion file?

Name it in the manifest's `companions` (`["*.idx"]` opens `name.idx` beside `name.ext`), then
`File.companion(1)` in the plugin. It is `undefined` when the file is not there.

---
[← Previous: A first plugin in Python](first-plugin-python.md) · [Next: A first plugin in Go →](first-plugin-go.md)
