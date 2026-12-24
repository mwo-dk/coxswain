[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Installing and testing a plugin

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: the commands on
> this page exist only in a terminal app built with `--features plugins`. Both apps built that way
> also have [Settings → Plugins](using.md) and preview files through the plugins installed.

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

On OpenBSD and NetBSD, where wasmtime does not run, plugins run in wasmi, an interpreter: the
same commands, the same plugins and limits, nothing compiled at install, and slower
([On OpenBSD and NetBSD: interpreted](security.md#on-openbsd-and-netbsd-interpreted)).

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
`.zip` holding the same. The folder holds `plugin.toml`, [the manifest](manifest.md), and the
entry file it names, such as `csv-preview.wasm`; a plugin that gives a web view (`"web"` in its
`kinds`) has its `web/` folder there too, which is copied with it (at most 48 files, 16 MiB in
all, four folders deep, plain files and folders only). Nothing else in the folder is read or
copied.

### A package as one .zip

A `.zip` holds `plugin.toml` and its entry either at its top or in one folder there
(`csv-preview-1.0.0/plugin.toml`, as zipping the folder makes it), with the `web/` folder beside
them for a plugin that gives a web view; a readme or a licence beside them is allowed and left
out. The `.zip` is read into memory whole (at most 65 MiB) and every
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

Only `plugin.toml`, its entry and, for a plugin with a web view, the files of `web/` are
unpacked, each against its cap (64 KiB, 64 MiB, and 16 MiB for `web/` in all) as it is unpacked,
so a zip bomb, or an entry whose stated size is false, stops at the cap. Then the same checks as
for a folder follow.

Before anything is written, Coxswain checks the package:

| Check | Refused with |
|---|---|
| Both files are plain files (the folder's, or the `.zip` itself), and so is everything in `web/` | *is a link or not a plain file*: a link is never followed |
| A plugin with `"web"` in its `kinds` has a `web/` folder within its caps | *This plugin gives a web view, but its package has no web/ folder*; *A plugin's web/ folder holds at most 48 files, 16 MiB in all, four folders deep* |
| `plugin.toml` is at most 64 KiB, the entry at most 64 MiB | *is larger than …* |
| The manifest passes its parser | the field and the rule, as `plugin.toml, plugin.version: must be three numbers, as 1.2.3` |
| A separate program's entry ends in `.exe` on Windows | *on Windows a program's entry must be an .exe* |
| It names this system in `systems` | *this plugin is made for linux, not for freebsd* |
| The component compiles within 60 seconds (no function over 512 KiB of code, 4,096 variables or 32,000 blocks and branches), and imports nothing but the contract and the sealed WASI | *the plugin cannot be loaded: …*, naming the import or the limit |

Then it shows the manifest, one line each: name, id, publisher, version, kind, *Views* (blocks
in both apps, its own web page in the desktop app, or *Desktop app only*), *Changes to files*
(*Never proposes any*, or *May propose changes to files*), systems, permissions and the file
types it reads. The publisher is what the plugin says; nothing checks
it. When a plugin of the same id is installed, each field that says something else now has what the
installed version says under it (*was: …*). Below the fields, a line each after `!`, comes what to
know first:

| Line | When |
|---|---|
| *It names Coxswain, but it is not part of Coxswain.* | Its id, its name, its publisher or a type it reads is called Coxswain, also in other letters that look the same |
| *Your choices for this plugin under File types are dropped with this install …* | You gave it types or ticked *also for text files*, and its name, its publisher or what it reads is not what you did that for ([Replacing a plugin](#replacing-a-plugin)) |
| *It will show .foo files, which … shows now.* | Another plugin shows a type no one chose for, and this one comes before it by its id |

Each text is set apart (Unicode isolation), so right-to-left letters in a name cannot
reorder the line. It asks:

```
Install this plugin? [y/N]
```

Only `y` (or `j`) installs; any other answer, or none, prints *Nothing was installed.* and exits
with 1. When a plugin of the same id is installed already, it asks instead
*sample 0.2.0 is installed. Replace it with 0.3.0? [y/N]*, and keeps the old one unless you
answer `y`.

### Replacing a plugin

An update by the same publisher, under the same name, that reads the same files, keeps what you
chose for the plugin. When its name, its publisher or anything it reads (its types, their
extensions and first bytes, its companion files) has changed, or the installed version cannot be
read, it may be another plugin under the same id: the types you gave it and its ticks for text
files are taken out of `config.toml` just before the new version is put in place, so it takes no
file you did not give it. Its parts you turned off stay off. Choose again under
[File types](using.md#file-types) afterwards. The same holds for a first install, when
`config.toml` still names that id. When `config.toml` cannot be changed, nothing is installed and
the reason is said.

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
back first. One install or removal runs at a time, whichever app or window starts it: each holds
`.lock` there, and one that has waited five seconds for another says *Another install or removal
of a plugin is under way: try again.*

## Listing and removing

`coxswain --plugin list` prints each installed plugin: id, version, name and folder. With none it
says *No plugins are installed* and names the folder. A folder there that is not a plugin's (no
version folder in it, or a manifest whose id or version is not the folder's name) is said on its
own line, and the command exits with 1.

`coxswain --plugin remove ID` deletes `plugins/ID/`, what a stopped install of that id left beside
it (`.old-ID`, `.new-ID`) and its compiled code in the cache folder (kept when another installed plugin has the
same `.wasm`), nothing else. An id that is not a plugin
id (such as `..`) or not installed is refused, and a link in its place is left alone.

## Testing a plugin on files

`coxswain --plugin test PLUGIN FILE...` runs a plugin as the apps would, on each file, without the
UI: a session for each app, the first view, the first part of each large block, and the text for
Find and Ask. `PLUGIN` is an installed id, a plugin's folder or its `.zip`, so an author can test a build
before installing it. An installed id comes first: to test a folder named like one, write
`./name`.

```
$ coxswain --plugin test plugins/target/sample-plugin notes.sample
sample 0.2.0: Runs on this system

notes.sample: read as sample
  companion notes.idx is not there: the plugin gets only the ones before it
  terminal: Blocks · table
    #1 split, 3
    #2 fields, 1
    #3 table, 3 columns, 2 rows
    #4 buttons, 2
  desktop: Blocks · table
    #1 split, 3
    #2 fields, 1
    #3 table, 3 columns, 2 rows
    #4 buttons, 2
  text for Find and Ask: 56 bytes
  the contract is kept
  fuel 33 490 of 5 000 000 000, memory 1.1 MB of 256 MB

all 1 files passed
```

(`notes.sample` is a file of the sample plugin's format: a first line `SAMPLE1 table`, then
lines of tab-separated cells, the first its columns.)

For each file it says:

- **which read took it:** the first `[[reads]]` entry whose extensions and first bytes match, as
  the panels will choose; a file no read takes is a failure, and is not handed to the plugin;
- **companions:** a companion the read names (`*.idx` beside `notes.sample`) that is not there is
  said; the plugin gets the companions before the first one missing;
- **a session in each app:** it opens the file as the terminal app does (80 × 24 cells, offering
  blocks) and as the desktop app does (800 × 600 pixels, offering a web view and blocks), and
  names the kind of view the plugin chose and its title, then each block of the first view by its
  id: a note and its lines, fields, a text and its lines, a table's columns and rows, a tree's
  roots, a picture's size, a pager's pages, a grid's size, buttons, a web view and its entry page.
  For a plugin that gives no view the terminal app draws (`kinds = ["web"]`), the terminal line
  says *Desktop app only* and no session is opened;
- **fetches:** for each large block it fetches the first part, as an app would on opening: up to
  five lines, rows, roots or step labels, the first page, the first tile. A fetch that works says
  nothing more;
- **text for Find and Ask:** it opens a text session as the search helper does, with the helper's
  smaller limits, walks `text` to its end and says how many bytes came;
- **the contract:** *the contract is kept*, or each call that failed, one a line after `- `,
  naming the app and the call (`terminal: open:`, `desktop: fetch from block 3:`, `text:`) and
  why: the plugin's own error message, a trap, running out of fuel or memory, a call past its
  10 seconds, or the first rule the answer broke and how many more;
- **fuel and memory:** the most one call used against its limits, so you see how close you are;
- **written to stdout and stderr:** what the plugin printed through WASI, from its first 64 KiB
  the first 100 lines, each after `| ` and with control and direction characters replaced; shown
  only when it printed something.

The test does not press buttons, pick, sort or step: events are the plugin's own to test. A
plugin that loops when it opens a file shows its three failures:

```
loop.smp: read as sample
  the contract is broken; these checks failed (at most 20 are named):
  - terminal: open: the plugin ran out of fuel
  - desktop: open: the plugin ran out of fuel
  - text: the plugin ran out of fuel
```

It checks first that the manifest names this system, as installing does. It exits 0 when every
file passed and 1 when one failed, so it fits an author's CI.

## Questions

#### Can I install from a `.zip`?

Yes: `coxswain --plugin install csv-preview.zip`, and `--plugin test csv-preview.zip FILE` runs it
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
it to a file (`zip -r csv-preview.zip csv-preview`), or let it pack (deflate). Empty files stored
this way are fine.

#### Why does install load the plugin?

So that a plugin importing anything outside the contract and the sealed WASI (`wasi:http`,
another interface) is refused when you install it, not the first time a file is previewed. Loading
also compiles it, once: Coxswain starts itself again (`coxswain --plugin-compile`, a process of its
own stopped after 60 seconds with four cores or more) and keeps the machine code in its cache folder, so previews start at
once. See [Compiled once, and kept](security.md#compiled-once-and-kept).

#### Can I install a separate program?

Yes, as any plugin, from a folder or a `.zip`. It then runs in the system's sandbox, where it
cannot open your files, use the network or start other programs
([The sandbox](programs.md#the-sandbox)). Where the system has no sandbox (OpenBSD, NetBSD, illumos), the install
warns in red that it does not run until you trust it: tick **Trust it** in Settings → Plugins
([Trusting a program](programs.md#trusting-a-program)). `coxswain --plugin test` runs a program
from its folder untrusted, in the sandbox where there is one, and says which.

#### Does `--plugin test` show every failed check?

It shows every call that failed, one a line. For a call whose answer broke the contract's rules
it names the first rule and how many more (*a button id "app:settings:plugins": not empty, and not
starting with "app:"*, or *… (and 2 more)*): fix that one and run it again. An answer over 64 MiB
is refused while it is lifted out of the plugin, before any rule is checked. The apps refuse an
answer that breaks any rule, as the test does.

#### My plugin works in the test, but a button does nothing in the app. Why?

The test opens the first view and fetches; it sends no events. Press the button in the app with
the preview open: an error from the plugin shows on the preview's status line, and a cap passed
stops the preview with *This preview stopped:* and why.

#### Where are the fuel and memory limits from?

They are the host's defaults for a call: 5,000,000,000 fuel (about one per WebAssembly
instruction; reading costs fuel by its size) and 10 seconds of wall time to open, 2 for every call after; and for a session,
256 MiB of memory for all the plugin's memories together and a store of 100 calls' worth of fuel
that the user's events fill up again. Find and Ask's text sessions get less: 1,000,000,000 fuel,
2 seconds and 64 MiB. [Limits](contract.md#limits) has all of them.

---
[← Previous: The security model](security.md) · [Next: Plugins in the apps →](using.md)
