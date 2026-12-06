[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# The security model

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: see
> [Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins). Before
> one does, the whole framework gets a security review of its own
> ([#1206](https://github.com/mwo-dk/coxswain/issues/1206)).

A plugin reads files that may come from anyone, and is itself code from someone you may not know.
The model assumes both can be hostile: a plugin cannot reach anything it was not handed, cannot
hold Coxswain up, and cannot pass off its output or its manifest as something else.

## Contents

- [What a plugin can reach](#what-a-plugin-can-reach)
- [The sealed WASI](#the-sealed-wasi)
- [What a plugin cannot do](#what-a-plugin-cannot-do)
- [Limits on every call](#limits-on-every-call)
- [What comes back is checked](#what-comes-back-is-checked)
- [Installing is a boundary too](#installing-is-a-boundary-too)
- [Compiled once, and kept](#compiled-once-and-kept)
- [What is not covered yet](#what-is-not-covered-yet)
- [Questions](#questions)

## What a plugin can reach

| It can | How |
|---|---|
| Read the file it is asked about | `read(0, offset, length)`, read-only, at most 1 MiB a call |
| Read that file's companions | Files 1, 2, …: only those its manifest names, beside the file, up to the first one that is missing |
| Learn their sizes | `size(file)` |
| Compute | Within its fuel and memory |
| Write to stdout and stderr | Into one buffer: the first 64 KiB are kept for `coxswain --plugin test`, the rest dropped |
| Read a clock | Its own: it starts at 0 with each call and moves only as the plugin reads it or waits |
| Get random numbers | From the system, at most 1 MiB a call |

That is all. The plugin is a WebAssembly component run by wasmtime, compiled with Cranelift. Its
linker holds the contract's `host` interface and a [sealed WASI](#the-sealed-wasi), nothing else.

## The sealed WASI

Toolchains for other languages (TinyGo, componentize-js, componentize-py, componentize-dotnet)
make components that import WASI 0.2 for their runtimes: stdio, clocks, random, the
environment, files and sockets. Coxswain gives every one of those imports, sealed so that none
reaches anything:

| WASI | What the plugin gets |
|---|---|
| Environment and arguments | None; no working folder |
| stdin | Closed at once |
| stdout, stderr | One buffer, the first 64 KiB kept, the rest counted and dropped |
| Terminal | None |
| `exit` | Ends the call, as an error |
| Monotonic clock | The plugin's own: 0 when the call starts, one microsecond on at each reading; a wait (a sleep) passes at once and moves it on to the wait's end. No real time, so nothing can be timed with it |
| Wall clock | 1 January 2000, 00:00 UTC, plus that clock |
| Random | The system's randomness, at most 1 MiB a call (TinyGo's components do not load without it) |
| Files | No preopened folder, so no file or folder can be opened |
| Sockets | A network with which every TCP or UDP socket and every name lookup is refused (*access denied*) |

Nothing in it blocks, so the wall time keeps counting in the plugin's own code. Each WASI call
costs fuel as a read does (a thousand, and one per 8 bytes it moves), from a budget of its own as
large as the call's fuel, since the host cannot reach the plugin's: a plugin that calls WASI can
use at most twice its fuel. The
handles it gives out (streams, waits, the network) are counted: at most 10,000 at once. A
component that imports a function or type outside the contract and WASI 0.2 (`wasi:http`, a
newer WASI, anything else) is still refused at install. The tests run a TinyGo plugin
(`plugins/samples/tinygo/`) that tries each way out and checks that it gets nothing.

## What a plugin cannot do

- **Open a file or a folder, or learn a path.** It gets numbers, not names. A folder handed in
  by mistake is refused before the call.
- **Reach the network, the real time, the environment or another process.** Its WASI is
  [sealed](#the-sealed-wasi): no folders, every socket refused, no environment, a clock of its
  own. A component importing a function or type outside the contract and WASI 0.2 is refused when
  it is loaded (at install), naming the import.
- **Keep anything between calls.** Every call gets a fresh instance and fresh memory.
- **Write anything.** Files are opened read-only, and there is no call that writes.
- **Run on threads of its own or share memory.** Threads and shared memory are left out of the
  engine's build; a component with a second memory is refused at load, or when the call starts.

## Limits on every call

| Limit | Default | When it is passed |
|---|---|---|
| Fuel | 5,000,000,000 (about one per instruction; reads cost by their size) | *the plugin ran out of fuel* |
| Memory | 256 MiB, all memories together | *the plugin ran out of memory*; the next call starts afresh |
| Wall time | 10 seconds | *the plugin took too long* |
| Stack | 512 KiB of wasm stack, on a thread of its own | A trap, never a crash of Coxswain |
| Size of the `.wasm` | 64 MiB, checked before compiling; no function over 512 KiB of code ([why](#compiled-once-and-kept)) | Refused at install, or at load |
| Compiling | 60 seconds, in a process of its own, on every core | That process is stopped; *compiling took longer than 60 s* |
| Tables and instances | 8 tables, 100,000 elements, 16 instances | Refused |
| WASI handles | 10,000 at once | A trap |
| Output | 64 KiB of stdout and stderr kept | The rest is dropped; the call goes on |

A trap (a panic, `unreachable`, a stack overflow, a read over 1 MiB) ends the call with an error,
never the program. `coxswain --plugin test` shows the fuel and memory each file used.

## What comes back is checked

- While the result is copied out of the plugin's memory, its strings and lists are counted: past
  64 MiB the call fails before Coxswain allocates the rest.
- Then every limit and shape of [the contract](contract.md#limits) is checked: rows, columns,
  sizes, tree depths, board shapes, piece numbers, a PNG's header and pixel size.
- A plugin's error message is cut to 1 KiB, its control and direction characters replaced, so it
  shows as one plain line.
- When the apps preview through plugins ([#1199](https://github.com/mwo-dk/coxswain/issues/1199)),
  the texts a plugin returns will be shown with control and direction characters replaced, and an
  SVG drawn only as an image, its scripts, links and outside references removed. Today only
  `coxswain --plugin test` shows them, its lines with those characters replaced.

## Installing is a boundary too

- A package is a folder, or one `.zip`; only `plugin.toml` and its entry file are read, both plain
  files (a link is refused, never followed), within their sizes.
- A `.zip` must be a plain zip (nothing before or after it, no zip64, a directory that adds up,
  its two headers of each file agreeing), and every entry in it is checked before one is
  unpacked: at most 64, plain files and folders only, none locked, printable ASCII names that are
  a path on every system (no `..`, no device name such as `NUL`), none twice. Only the two files
  are unpacked, each counted against its cap as it is, so a zip bomb stops there
  ([A package as one .zip](install-and-test.md#a-package-as-one-zip)).
- [The manifest's parser](manifest.md) refuses anything it does not know, and every text that
  could disguise itself (control, direction, invisible, private-use characters). Its `id`,
  `version` and `entry` are plain names, so none can reach outside the plugin's folder.
- The plugin must name this system, and its entry must load in the host, so a forbidden import is
  refused now, not at first use.
- The install dialog shows the manifest with each text set apart (so right-to-left letters cannot
  reorder the line), the publisher marked *not checked*, and asks first. An installed plugin is
  replaced only when you agree.
- Remove deletes the plugin's own folder and nothing else; a link in its place is left alone.
- Nothing is downloaded: installing is by hand, from a folder or a `.zip` you give.

## Compiled once, and kept

Cranelift turns a plugin into machine code once, when it is installed, and Coxswain keeps that
code in its cache folder (`plugins/`, a row of [Disk use](../reference/disk-use.md#the-rows)), so
a preview starts at once.

- **In a process of its own.** The app starts itself again to compile, hands it the `.wasm` and
  stops that process, by its own PID, after 60 seconds. A plugin built to make Cranelift work for
  minutes holds up nothing: its install fails with *compiling took longer than 60 s*.
- **The caps, measured** ([#1216](https://github.com/mwo-dk/coxswain/issues/1216)). The smallest
  components of other languages' toolchains embed their interpreter:

  | Toolchain | `.wasm` | Largest function | Compiled, one core / every core | Kept |
  |---|---|---|---|---|
  | componentize-py 0.25 | 18 MB | 417 KiB | 24-27 s / 3 s | 40 MB |
  | jco 1.18 (componentize-js) | 12 MB | 168 KiB | 24-31 s / 4-5 s | 43 MB |
  | Rust (`wasm32-unknown-unknown`), the sample | under 1 MB | under 128 KiB | well under 1 s | |

  So the cap is 64 MiB for the `.wasm` and 512 KiB for one function, compiled on every core.
  Cranelift's time grows about with the square of a function's size, which is why there is a
  function cap at all. A program that cannot start that process (a library using Coxswain's
  core) compiles in its own, under the old caps of 8 MiB and 128 KiB.
- **Trusted only when wholly ours.** wasmtime runs whatever machine code it is given back, so a
  kept file is used only when it is a plain file (a link is never followed) in Coxswain's own
  folder, named after its key, and its header (Coxswain's mark, the key in full, the length and
  the SHA-256 of the code) matches before wasmtime sees a byte. The key is made of the plugin's
  SHA-256, Coxswain's version and the engine's settings, so a file never serves another plugin,
  another version or another engine. Anything else in its place is deleted and the plugin
  compiled again. Files are written under a temporary name and renamed, so none is seen half
  written.
- **Bounded.** One kept plugin is at most 256 MiB, the folder 1 GB: past it the oldest go.
  Removing a plugin deletes its compiled code too; **Clear** in Disk use deletes all of it.

## What is not covered yet

- **Separate programs** are not installed yet. They will run in the system's sandbox where it has
  one, and with a trust warning ([#1203](https://github.com/mwo-dk/coxswain/issues/1203),
  [#1204](https://github.com/mwo-dk/coxswain/issues/1204)).
- **OpenBSD and NetBSD** have no engine yet ([#1198](https://github.com/mwo-dk/coxswain/issues/1198)).
- **Reading a hung network file system** can hold a call past its wall time: the deadline is
  checked in the plugin's code, not inside a read.
- **No signed packages** and no catalogue: the publisher is what the plugin says.

## Questions

#### Can a plugin read my other files?

No. It reads the file it was handed and that file's companions, by number, and has no way to name
any other file.

#### Can a plugin send my data somewhere?

No. It has no network (every socket and name lookup is refused), no files to write and no other
process; what it returns goes only to Coxswain's own panes, after being checked.

#### Why does a plugin get random numbers but not the time?

The time would let it measure how long things take, the first step of timing attacks; random
numbers tell it nothing about your machine. TinyGo's runtime imports random numbers, so without
them its plugins would not load.

#### What happens when a plugin hangs or loops?

Its fuel runs out, or its 10 seconds pass, and the call ends with an error. Coxswain goes on.

#### Why does installing a plugin take a few seconds?

That is Cranelift compiling it, once, in a process of its own, so that every preview after it
starts at once. A Rust plugin takes well under a second; one from componentize-py or
componentize-js, which carries a whole interpreter, a few seconds on a machine with several
cores. See [Compiled once, and kept](#compiled-once-and-kept).

#### Does the engine install signal handlers in Coxswain?

Yes: wasmtime's own, for SIGSEGV, SIGILL and SIGFPE, with which it turns a plugin's
out-of-bounds access into a trap. Turning them off would need its Spectre mitigations off too.
They act only on faults in the plugin's compiled code; any other fault goes on to Coxswain's
usual handling.

---
[← Previous: The contract](contract.md) · [Next: Installing and testing a plugin →](install-and-test.md)
