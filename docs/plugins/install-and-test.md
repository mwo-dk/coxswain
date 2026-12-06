[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Installing and testing a plugin

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: the commands on
> this page exist only in a terminal app built with `--features plugins`. Both apps built that way
> also have [Settings → Plugins](using.md), and no preview uses an installed plugin yet
> ([#1199](https://github.com/mwo-dk/coxswain/issues/1199)).

These commands install a plugin into your own plugins folder, list and remove what is installed,
and run a plugin on files without the UI, checking what it returns against the contract. Nothing
they do leaves the machine.

## Contents

- [Building Coxswain with plugins](#building-coxswain-with-plugins)
- [The commands](#the-commands)
- [Installing](#installing)
- [Listing and removing](#listing-and-removing)
- [Testing a plugin on files](#testing-a-plugin-on-files)
- [Questions](#questions)

## Building Coxswain with plugins

From a clone of the repository:

```
cargo build --release -p coxswain --features plugins
```

The program is `target/release/coxswain`. Without the feature, `coxswain --plugin …` says
*this coxswain is built without plugins: build it with --features plugins* and does nothing.

On OpenBSD and NetBSD the WebAssembly engine is not built yet
([#1198](https://github.com/mwo-dk/coxswain/issues/1198)): install and test refuse every plugin
there with *plugins cannot run on this system yet*.

## The commands

`coxswain --help` in a build with plugins ends with these lines:

```
  --plugin install PATH    install a plugin from its folder (plugin.toml and its entry file)
                           or from one .zip holding them: shows what it is and asks first;
                           replaces one installed only when you agree
  --plugin list            the plugins installed, and where
  --plugin remove ID       remove an installed plugin: its own folder only
  --plugin test PLUGIN FILE...  run a plugin (an installed id, a folder or a .zip) on files without the
                           UI: what it read each as, what came back, whether the contract
                           is kept, the fuel and memory used; exit 1 when one failed
```

## Installing

`coxswain --plugin install PATH` takes a plugin's folder (or the `plugin.toml` in it), or one
`.zip` holding the same. The folder holds two files: `plugin.toml`, [the manifest](manifest.md),
and the entry file it names, such as `csv-reader.wasm`. Nothing else in the folder is read or
copied.

### A package as one .zip

A `.zip` holds `plugin.toml` and its entry either at its top or in one folder there
(`csv-reader-1.0.0/plugin.toml`, as zipping the folder makes it); a readme or a licence beside
them is allowed and left out. The `.zip` is read into memory whole (at most 16 MiB) and every
entry in it is checked before anything is unpacked. Any one of these refuses the whole package,
with *PATH is refused as a plugin package:* and the reason:

| Refused | Why |
|---|---|
| Anything before the zip, between its files or after its end record, zip64, a name that is no UTF-8, or a directory holding more entries than its end record counts | *it is no plain zip*: such a zip can read one way in one tool and another way in the next |
| More than 64 entries, folders counted | a package is two files and a few beside them |
| A name that is not printable ASCII, or has `..`, `.`, an empty part, a leading `/`, a `\`, a `:`, one of `<>"\|?*`, a part ending in `.` or a space, or a device name (`CON`, `NUL`, `CONIN$`, `COM0` to `COM9`, `LPT1` … with any ending) | on every system alike, so a package refused on Windows is refused everywhere |
| A link, a device or a pipe (by the entry's type bits, whichever system wrote it) | only plain files and folders are packages |
| A folder by its name that is a file by its type bits, or the other way round | the two must agree |
| An entry locked with a password | nothing in a package is secret |
| The same name twice, also in another case (`plugin.toml` and `PLUGIN.TOML`), or a file that is also another entry's folder (`a` and `a/b`) | a case-blind disk would hold one |
| No `plugin.toml` at the top or one folder down, or more than one | which manifest counts must be plain |
| The entry not beside `plugin.toml` | the manifest names a file, not a path |
| A file whose local header or data descriptor says another name, method, CRC or size than the directory, carries a name or sizes of its own in its extra field, or whose deflate stream ends before its packed bytes or unpacks to another size or CRC | *the two headers of … say different things* |
| A file stored (not packed) with its sizes written after it (a data descriptor), unless it is empty | *… is stored with its sizes written after it*: its end could only be told from the directory |
| A compression method other than stored or deflate | as the archives code reads them |

Only `plugin.toml` and its entry are unpacked, each against its cap (64 KiB and 8 MiB) as it is
unpacked, so a zip bomb, or an entry whose stated size is false, stops at the cap. Then the same
checks as for a folder follow.

Before anything is written, Coxswain checks the package:

| Check | Refused with |
|---|---|
| Both files are plain files (the folder's, or the `.zip` itself) | *is a link or not a plain file*: a link is never followed |
| `plugin.toml` is at most 64 KiB, the entry at most 64 MiB | *is larger than …* |
| The manifest passes its parser | the field and the rule, as `plugin.toml, plugin.version: must be three numbers, as 1.2.3` |
| The plugin is a WebAssembly component | separate programs cannot be installed yet |
| It names this system in `systems` | *this plugin is made for linux, not for freebsd* |
| The component compiles within 60 seconds (no function over 512 KiB of code, 4,096 variables or 32,000 blocks and branches), and imports nothing but the contract and the sealed WASI | *the plugin cannot be loaded: …*, naming the import or the limit |

Then it shows the manifest, one line each: name, id, publisher, version, kind, systems,
permissions and the file types it reads. The publisher is what the plugin says; nothing checks
it. Each text is set apart (Unicode isolation), so right-to-left letters in a name cannot
reorder the line. It asks:

```
Install this plugin? [y/N]
```

Only `y` (or `j`) installs; any other answer, or none, prints *Nothing was installed.* and exits
with 1. When a plugin of the same id is installed already, it asks instead
*sample 0.1.0 is installed. Replace it with 0.2.0? [y/N]*, and keeps the old one unless you
answer `y`.

The plugin goes to `plugins/<id>/<version>/` in Coxswain's data folder:

| System | Folder |
|---|---|
| FreeBSD, the other BSDs, illumos, Linux | `~/.local/share/coxswain/plugins/` (or under `$XDG_DATA_HOME`) |
| macOS | `~/Library/Application Support/coxswain/plugins/` |
| Windows | `%APPDATA%\coxswain\plugins\` |

Its files are written (and flushed to the disk) to `.new-<id>` beside the others first, then
moved into place; a replaced plugin is moved aside to `.old-<id>` meanwhile and deleted last. An
install that fails halfway leaves the plugin that was there as it was; one stopped halfway (the
machine switched off) leaves the old copy in `.old-<id>`, and the next install of that id puts it
back first.

## Listing and removing

`coxswain --plugin list` prints each installed plugin: id, version, name and folder. With none it
says *No plugins are installed* and names the folder. A folder there that is not a plugin's (no
version folder in it, or a manifest whose id or version is not the folder's name) is said on its
own line, and the command exits with 1.

`coxswain --plugin remove ID` deletes `plugins/ID/` and its compiled code in the cache folder, nothing else. An id that is not a plugin
id (such as `..`) or not installed is refused, and a link in its place is left alone.

## Testing a plugin on files

`coxswain --plugin test PLUGIN FILE...` runs a plugin as Coxswain would, on each file, without the
UI. `PLUGIN` is an installed id, a plugin's folder or its `.zip`, so an author can test a build
before installing it. An installed id comes first: to test a folder named like one, write
`./name`.

```
$ coxswain --plugin test target/sample-plugin notes.sample
sample 0.1.0: Runs on this system

notes.sample: read as sample
  companion notes.idx is not there: the plugin gets only the ones before it
  table: sample
    2 × 1/1
    a | b
    1 | 2
  the contract is kept
  fuel 18 302 of 5 000 000 000, memory 1.1 MB of 256 MB

all 1 files passed
```

For each file it says:

- **which read took it:** the first `[[reads]]` entry whose extensions and first bytes match, as
  the panels will choose; a file no read takes is a failure, and is not handed to the plugin;
- **companions:** a companion the read names (`*.idx` beside `notes.sample`) that is not there is
  said; the plugin gets the companions before the first one missing;
- **what came back:** the kind and the title, then the first lines (for a table: its columns by
  the rows given, out of the total it states, then the column names and the first rows);
- **the contract:** *the contract is kept*, or every check that failed, one a line after `- `
  (1,001 rows, a tree that skips a depth, a PNG without its header; at most 20 are named; a
  result over 64 MiB comes as that list's only line, since it is refused while it is lifted), a
  trap, running out of fuel or memory, a call past its 10 seconds, or the plugin's own error
  message;
- **fuel and memory:** what the call used against its limits, so you see how close you are.
- **written to stdout and stderr:** what the plugin printed through WASI, from its first 64 KiB
  the first 100 lines, each after `| ` and with control and direction characters replaced; shown
  only when it printed something.

It checks first that the manifest names this system, as installing does. It exits 0 when every
file passed and 1 when one failed, so it fits an author's CI.

## Questions

#### Can I install from a `.zip`?

Yes: `coxswain --plugin install csv-reader.zip`, and `--plugin test csv-reader.zip FILE` runs it
without installing. Zip the folder holding `plugin.toml` and the entry, or the two files
themselves. Every name in it is checked first ([A package as one .zip](#a-package-as-one-zip)),
and only those two files are taken.

#### Why was my `.zip` refused though it unpacks fine?

A check above failed for an entry the plugin does not even need: a link, a name with `:` (a
Windows stream) or an entry locked with a password anywhere in it refuses the whole package,
while the `__MACOSX/` folder a Mac adds passes. Zip only the plugin's folder, with `zip -r` and
without `-y` (which stores links as links).

#### Why is my `.zip` refused as "stored with its sizes written after it"?

The tool that made it wrote a file without packing it and put its sizes after its bytes, as
`zip - … > x.zip` does when it writes to a pipe. Such a file's end can only be told from the zip's
directory, so another tool could read it differently, and a package must read one way only. Zip
it to a file (`zip -r csv-reader.zip csv-reader`), or let it pack (deflate). Empty files stored
this way are fine.

#### Why does install load the plugin?

So that a plugin importing anything outside the contract and the sealed WASI (`wasi:http`,
another interface) is refused when you install it, not the first time a file is previewed. Loading
also compiles it, once: Coxswain starts itself again (`coxswain --plugin-compile`, a process of its
own stopped after 60 seconds with four cores or more) and keeps the machine code in its cache folder, so previews start at
once. See [Compiled once, and kept](security.md#compiled-once-and-kept).

#### Can I install a separate program?

Not yet. Programs come with their own sandbox and a trust warning
([#1203](https://github.com/mwo-dk/coxswain/issues/1203),
[#1204](https://github.com/mwo-dk/coxswain/issues/1204)); until then install refuses them.

#### Does `--plugin test` show every failed check?

Up to 20, in the order they were found (the title, then the content from its start), one a line.
Past a count limit only the count is named: a table of 1,500 rows says *more than 1000 rows*, and
the rows past the 1,001st are not looked at. More than 20 broken rules are cut to the first 20;
fix those and run it again. A result over 64 MiB is refused while it is lifted out of the plugin, before
any rule is checked, so it shows that one line alone. Previewing refuses a result that breaks any
rule, as the test does.

#### Where are the fuel and memory limits from?

They are the host's defaults: 5,000,000,000 fuel (about one per WebAssembly instruction; reading
costs fuel by its size) and 256 MiB of memory for all the plugin's memories together, 10 seconds
of wall time. [The design](design.md) explains why.

---
[← Previous: The security model](security.md) · [Next: Plugins in the apps →](using.md)
