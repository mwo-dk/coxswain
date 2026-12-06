[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# The manifest, plugin.toml

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: see
> [Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins).

Every plugin has a `plugin.toml` beside its entry file: who made it, what it reads, where it
runs. Coxswain shows it before installing, and uses it to choose which plugin reads a file.

The manifest is a trust boundary, so its parser is strict: anything not named on this page is
refused, never ignored, and every refusal of a field names it, as
`plugin.toml, reads[0].extensions[1]: named twice` (a refusal of the whole file, such as a TOML
error, reads `plugin.toml: …`).

## Contents

- [An example](#an-example)
- [The plugin table](#the-plugin-table)
- [Reads](#reads)
- [What is refused anywhere](#what-is-refused-anywhere)
- [How a file finds its plugin](#how-a-file-finds-its-plugin)
- [Questions](#questions)

## An example

```toml
[plugin]
id = "foo-reader"
name = "Foo reader"
publisher = "Example Ltd"
version = "1.2.0"
contract = "0.1"        # the major.minor of plugin.wit it was built against
kind = "wasm"           # or "program"
entry = "foo.wasm"      # the file in the package that runs
systems = ["linux"]     # left out: every system
permissions = ["cache"] # a private cache store

[[reads]]
id = "foo"
name = "Foo drawings"
extensions = ["foo"]
magic = [{ offset = 0, bytes = "464f4f21" }]
companions = ["*.fooidx"]
```

## The plugin table

| Field | Required | What it is | Refused when |
|---|---|---|---|
| `id` | yes | The plugin's folder name and how commands name it | Empty, over 64 bytes, anything but lower-case letters, digits and `-`, starting or ending with `-`, or a name Windows keeps for devices (`con`, `nul`, `com1`, …) |
| `name` | yes | Shown in the install dialog and in lists | Empty, over 128 bytes, or a [shown text](#what-is-refused-anywhere) rule broken |
| `publisher` | yes | Who made it, as the plugin says. Coxswain shows it marked *not checked* and never presents it as verified | As `name` |
| `version` | yes | Three numbers, as `1.2.0`; the folder it is installed in | Not three numbers, or a number with a leading zero or over nine digits |
| `contract` | yes | The `major.minor` of [the contract](contract.md) it was built against | Not two numbers; before 1.0 not this Coxswain's own minor (`0.1`); from 1.0 another major or a newer minor |
| `kind` | yes | `wasm`, a sealed WebAssembly component; or `program`, a separate program | Anything else. Programs are parsed but not installed yet ([#1203](https://github.com/mwo-dk/coxswain/issues/1203)) |
| `entry` | yes | The file that runs, in the same folder | Not a plain file name (letters, digits, `.`, `_`, `-`; no folders, no `..`, not starting with `.` or `-`, not ending with `.`), over 128 bytes, `plugin.toml` itself, a device name, or not ending in `.wasm` (lower case) for `kind = "wasm"`; `plugin.toml` is refused in any case |
| `systems` | no | The systems it runs on, as Rust spells them: `freebsd`, `dragonfly`, `openbsd`, `netbsd`, `illumos`, `solaris`, `linux`, `android`, `macos`, `windows`. Left out: every system | Empty, a name not in that list, a name twice |
| `arch` | programs only | The architectures a program is built for: `x86_64`, `aarch64`, `x86`, `arm`, `riscv64`, `powerpc64`, `loongarch64`, `s390x` | Given for WebAssembly, missing or empty for a program, a name not in the list, a name twice |
| `permissions` | no | `cache`: a private cache store, handed in as a handle (not built yet) | Anything else, a permission twice |
| `content` | no | The version of the text it gives Find and Ask, 1 and up (1 when left out). Raise it when that text changes: every store then reads again the files the plugin read, and only those (a new `version` with the same `content` reads nothing again) | Not a whole number from 1 to 1000000 |

A plugin that does not name this system (or, for a program, this architecture) is refused when
it is installed or tested, saying what it is made for.

## Reads

One `[[reads]]` entry for each file type the plugin reads, at least one and at most 32.

| Field | Required | What it is | Refused when |
|---|---|---|---|
| `id` | yes | Handed to the plugin as `kind`, so it knows which format it was given | As the plugin's `id`; two reads with one id |
| `name` | yes | The file type's name, shown | As `name` above |
| `extensions` | one of these two | Lower case, without the dot, at most 16 bytes each, at most 64 | Upper case, a dot, other characters, twice in one read; claimed by an earlier read without magic bytes to tell them apart |
| `magic` | one of these two | Bytes the file has at an offset: `{ offset = 0, bytes = "89504e47" }`, at most 8 entries; any one matching is enough | An offset over 4096, bytes not 1 to 64 in hexadecimal; fewer than 4 bytes in an entry when the read gives no extensions (too few would claim most files) |
| `companions` | no | Files opened beside the file, as `*.ext`: the file's own name with that extension, in the same folder; handed in as files 1, 2, … in this order, up to the first one that is missing; at most 16 | Not of the form `*.ext`, an extension rule broken, twice |

## What is refused anywhere

- A file over 64 KiB, or not UTF-8.
- TOML that does not parse, an unknown field or table, a field of the wrong type. TOML's own
  message is shown, with any character that could disguise it replaced.
- In shown texts (`name`, `publisher`, a read's `name`): control characters, direction marks and
  overrides, zero-width and invisible characters, fillers that draw as nothing, private-use
  characters (a font could draw anything there), more than 4 combining marks on one letter or one
  at the start, spaces at either end, two spaces together, and any space but the plain one (tabs,
  line breaks, wide spaces). Right-to-left letters themselves are allowed; Coxswain sets
  each text apart when it shows it, so they cannot reorder the line around them.

## How a file finds its plugin

For a file, the reads are tried in the manifest's order. A read takes the file when its extension
is one of `extensions` (or none are given) and, when `magic` is given, one of its entries matches
the file's first bytes. The first read that takes it wins. `coxswain --plugin test` uses the same
rule and says which read took each file.

In the apps, Coxswain's own viewers come first, its text viewer too: a file that is text goes to
a plugin only when the user gave its type to that plugin or ticked *also for text files* under
the read's part in Settings → Plugins ([Plugins in the apps](using.md#file-types)). A text
format told by magic bytes (a game record, say) works once that tick is set. Several plugins
that read one type: the first by id, until the user chooses.

## Questions

#### Why is the publisher not verified?

There are no signed packages yet. Anyone can write any name, including one that looks like
another (letters from other scripts, or symbols such as ✔). The install shows the publisher
marked *not checked*; trust a plugin by where you got it.

#### Why must the version be three numbers?

It is a folder name on the disk (`plugins/<id>/<version>/`) and the install compares it with the
one installed. Three plain numbers can be neither a path nor misread.

#### Can two reads share an extension?

Yes, when both give `magic` bytes and they differ: the magic tells the files apart. Without that,
the second read is refused.

#### Why was my manifest refused with "named twice"?

A value appears twice where it must be unique: an extension in one read, a read id, a system, an
architecture, a permission or a companion; or an extension an earlier read claims too, without
magic bytes to tell the two apart. The field in the message is the second one.

---
[← Previous: A first plugin in Rust](first-plugin-rust.md) · [Next: The contract →](contract.md)
