[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Separate programs

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: see
> [Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins).

A plugin can be a separate program instead of a WebAssembly component (`kind = "program"` in
[the manifest](manifest.md#the-plugin-table)). This is for languages that do not build
components well, such as Java or Julia, and for programs that exist already. It speaks
[the same contract](contract.md), carried as JSON lines over its standard input and output.
Coxswain checks every answer the same way.

A program is not sealed. Coxswain has no sandbox for programs yet
([#1204](https://github.com/mwo-dk/coxswain/issues/1204)), so a program runs only once you
**trust** it in Settings → Plugins. It then runs with your rights: it can read and change your
files, use the network and start other programs.

## Contents

- [Trusting a program](#trusting-a-program)
- [How a program is started](#how-a-program-is-started)
- [The wire](#the-wire)
- [The values](#the-values)
- [Limits](#limits)
- [When a program fails](#when-a-program-fails)
- [Questions](#questions)

## Trusting a program

| Where | What you do | What you see |
|---|---|---|
| Install | Install the program from a folder or a `.zip`, as any plugin. | The install shows its kind in red, with *It does not run until you trust it*. |
| Desktop app, Settings → Plugins | Tick **Trust it: run it without a sandbox** under the plugin. | A red line asks first. **Trust it** confirms, **Cancel** keeps it untrusted. Untick the box to take the trust back; that does not ask. |
| Terminal app, Settings → Plugins | Go to the **Trust it** row under the plugin and press **Space** or **Enter**. | The line at the bottom asks first. **Y** confirms, **Esc** keeps it untrusted; **Enter**, or a key held down, does not answer. On a trusted program, Space or Enter takes the trust back at once. |
| `config.toml` | Written by Settings: `[plugins] trusted = [{ id = "<id>", program = "<SHA-256>", manifest = "<SHA-256>", web = "<SHA-256>" }]` | The plugin's row reads *trusted: runs without a sandbox*. |

- **Trust is for the files you trusted.** Settings keeps the SHA-256 of the program's entry
  file, of its `plugin.toml` and of its `web/` folder (each file's path, length and bytes)
  beside its id. Each time it is started, Coxswain hashes them again; when any changed (another
  file put in its place, a manifest edited, a page in `web/` changed), it does not run, and its
  row reads *not trusted* again.
- **The folder holds nothing else.** A program's version folder may hold only `plugin.toml`, its
  entry and `web/`. Anything else beside them (a library the program would load, another
  program) is not hashed, so Coxswain refuses to trust the program, or to start it, while it is
  there; the preview names the file it found, so a stray `.DS_Store` or `Thumbs.db` can be
  removed. The entry must be a plain file, not a link (on Windows no reparse point of any kind);
  on Windows it must end in `.exe`.
- **What the program itself loads from elsewhere is not pinned.** Libraries of the system, or
  files the program reads outside its folder, are not hashed. The sandboxes of
  [#1204](https://github.com/mwo-dk/coxswain/issues/1204) are for that.
- **The file checked is the file that runs.** On FreeBSD, illumos, Linux and Android Coxswain
  hashes the entry from the file it has opened and runs that same open file (`fexecve`), so
  another file put in its place between the check and the start is not the one that runs. There
  a `#!` script needs `/dev/fd` (on FreeBSD, `fdescfs` mounted). On Windows the file stays open,
  with no other program allowed to write, rename or delete it, until the program has started.
  On macOS the file is hashed and then started by its path: a program that can write to the
  plugin's folder can swap the file in that moment.
- **A config.toml with a mistake trusts nothing.** When `config.toml` cannot be read, or has a
  mistake anywhere, no program runs until it is mended.
- **Installing the plugin again,** a new version or the same one, drops the trust. Removing it
  drops the trust as well.
- **Until you trust it,** a preview of one of its files says that it runs only once you trust
  it, and names Settings → Plugins. Find and Ask leave its files for a later scan.
- **`coxswain --plugin test <package> <files>`** runs a program without being trusted, because
  you asked for that run. It prints a line that says so.

## How a program is started

- **The entry:** the manifest's `entry`, a plain file in the package. On Windows it must end in
  `.exe`: a `.bat` or a `.cmd` would run through `cmd.exe`, so those are refused at install.
  Installing makes the entry readable and runnable for you alone (Linux, the BSDs, illumos and
  macOS).
- **Never through a shell, and with no arguments.**
- **An empty environment:** no variables at all. On Windows it gets only `SystemRoot`, which
  DLLs need to load.
- **The working folder:** the plugin's installed version folder, where its `plugin.toml` is.
- **Handles:** stdin, stdout and stderr are pipes. On Linux, the BSDs, illumos and macOS every
  other handle closes when the program starts, but for one on FreeBSD, illumos, Linux and
  Android: its own entry file, open for reading only, as the program is started from it
  (`fexecve`) and a `#!` script's interpreter reads it. On Windows it may also get a handle Coxswain
  marked to be inherited by another program it starts at that moment; the sandbox
  ([#1204](https://github.com/mwo-dk/coxswain/issues/1204)) passes the three pipes alone.
- **One process is one session:** one open preview, or one file read for Find and Ask. The
  process is stopped when the preview closes, after five minutes with no input, when it
  passes a cap, and when Find and Ask stop reading (a Stop). A program reads each file in one
  process: [text on several threads](contract.md#text-on-several-threads) is for sealed
  plugins only.
- **Stopping:** Coxswain stops it by its own process ID, never a group. On Windows a job object
  also ends anything it started. Elsewhere, a program that starts others must stop them itself
  when its stdin closes.
- **If Coxswain ends first,** the program's stdin closes. A program should end when it reads
  the end of its input. On FreeBSD it is stopped then too, and on Windows by its job.
- **A program that leaves a child of its own** holding its stdout or stdin open never holds a
  call up: each read and write waits until the call's deadline at most.

## The wire

Every message is one line of JSON that ends with `\n`.

1. **Coxswain sends a call.** `call` names the contract's function. The other fields are its
   arguments, named as in [`preview.wit`](contract.md):

   | `call` | Its fields | The answer's `ok` |
   |---|---|---|
   | `open` | `kind`, `offer`, `state` | `[kind, view]` |
   | `open-text` | `kind` | `null` |
   | `event` | `event` | a `next` |
   | `fetch` | `block`, `revision`, `want` | a `chunk` |
   | `text` | `cursor` | `[text, next cursor or null]` |
   | `proposed` | `offset`, `length` | the bytes, as an array of numbers |
   | `decided` | `saved` | a `next` |

2. **The program may ask for files before it answers,** as often as it needs to:

   | The program sends | Coxswain answers |
   |---|---|
   | `{"size":0}` | `{"size":1234}`, or `{"size":null}` when there is no such file |
   | `{"read":[0,4096,65536]}`: file, offset, length (at most 1 MiB) | `{"read":n}`, then the file's n raw bytes after that line; `{"read":null}` when there is no such file or the offset is past its end |

   File 0 is the file shown. Files 1 and up are its companions, as for a WebAssembly plugin. The
   program never learns a path.

3. **The program answers the call:** `{"ok":…}`, or `{"error":"a short message"}`. The message is
   shown to the user, cut to 1 KiB. For `fetch`, the error `stale` means the block's revision
   has changed.

An exchange for a file of 11 bytes:

```text
→ {"call":"open","kind":"foo","offer":{"app":"Terminal","kinds":["Blocks"],"language":"en-GB","width":80,"height":24},"state":null}
← {"size":0}
→ {"size":11}
← {"read":[0,0,1048576]}
→ {"read":11}
→ hello
  world
← {"ok":["Blocks",{"title":"11 bytes","blocks":[{"id":1,"revision":0,"block":{"Text":{"lines":{"Exact":2},"language":"","wrap":false,"header":null}}}],"focus":null,"busy":false,"ask":null,"status":"","state":[]}]}
→ {"call":"fetch","block":1,"revision":0,"want":{"Lines":{"start":0,"end":2}}}
← {"ok":{"got":{"Lines":[[{"text":"hello","role":"Plain","link":null}],[{"text":"world","role":"Plain","link":null}]]},"marks":[],"numbers":[]}}
```

`→` is from Coxswain, `←` from the program. The eleven bytes `hello\nworld` follow
`{"read":11}` as they are, not as JSON.

## The values

The values are the types of [`preview.wit`](contract.md), in the JSON form of the Rust types
Coxswain makes from that file. Coxswain does not copy them by hand, so they cannot drift from
the contract.

| In the `.wit` | In JSON | Example |
|---|---|---|
| A record | An object; each field's name with `-` written `_` | `table-block` → `{"columns":[…],"rows":{"Exact":10},"sorted":null,"query":null}` |
| A variant case with a value | `{"Case": value}`, the case's name in UpperCamelCase | `{"AtLeast":500}`, `{"PickFile":"Choose the index"}` |
| A variant case without one, an enum value | `"Case"` | `"Same"`, `"Blocks"`, `"Plain"` |
| A tuple | An array | `[3, true]` |
| An option | The value, or `null` | |
| A list | An array; `list<u8>` is an array of numbers | `"state":[1,2,3]` |
| `marks` (flags) | An array of the names set | `["Selected","Hit"]` |
| A string | A JSON string, UTF-8 | |

Unknown fields are ignored. A missing field, a wrong type or an unknown case breaks the wire
(see [When a program fails](#when-a-program-fails)).

## Limits

| Limit | Value | When it is passed |
|---|---|---|
| `open` with the reads it makes | 10 seconds | The program is stopped: *the plugin took too long* |
| Every call after that | 2 seconds (`fetch`, `event`, `text` …); 2 seconds for each file of Find and Ask | The same |
| The session's call time | 100 calls' worth. Your keys, clicks and scrolls fill it again; ticks and the web view's own messages do not, and each takes at least a twentieth of a call. | The same |
| One answer | 160 MiB of JSON, and 128 levels of nesting | *the plugin stopped*: the session ends |
| A read | 1 MiB | The session ends |
| Memory | 1 GiB: private memory on Linux and OpenBSD, the address space on FreeBSD, NetBSD and illumos, a job's limit on Windows; on macOS Coxswain watches its footprint | Its next allocation fails, and most programs end then: *the plugin stopped: the program ended (…)*. On macOS Coxswain stops it: *the plugin ran out of memory* |
| Core files | None | |
| stderr | The first 64 KiB of each call are kept for `--plugin test`; the rest is read and dropped | The program goes on |
| Preview sessions | 4 of one plugin at once | The fifth preview says to close one |

Every answer is then checked against the contract's own limits, as a WebAssembly plugin's is:
rows, columns, sizes, ids, revisions ([The contract](contract.md)).

## When a program fails

| What happens | What you see | What Coxswain does |
|---|---|---|
| It ends, or closes its output | *the plugin stopped: the program ended (exit status: 3)* | The session ends; the preview offers to open it again |
| It writes a line that is not the contract's JSON, or more than one value on a line | *the plugin stopped: an answer that is not the contract's JSON: …* | It is stopped, as the wire cannot be trusted after that |
| It takes longer than its call may | *the plugin took too long* | It is stopped |
| It answers with an error | Its message | The call fails; the session goes on |
| It answers with values that break the contract | *the plugin broke the contract: …* | The call fails; the session goes on |

## Questions

#### Why does a program need my trust when a WebAssembly plugin does not?

A WebAssembly plugin is sealed: it reaches only the files it is handed. A program is a native
program, and Coxswain cannot stop it from opening your files or the network until programs run
in the system's sandbox ([#1204](https://github.com/mwo-dk/coxswain/issues/1204)).

#### Why does a program I trusted stop working after an update?

Trust is for the copy you trusted, by the hashes of its entry and its manifest. Installing the
plugin again, or a new version, drops it, and a changed file no longer matches, so new code
never runs on the old trust. Tick **Trust it** again in Settings → Plugins.

#### Why did all my programs stop running at once?

`config.toml` has a mistake, or cannot be read. Trust is then taken as empty rather than as it
was read before. Settings names the line with the mistake; mend it and the programs run again.

#### Can a program see the file's path?

No. It asks for file 0 by number and gets its bytes. It runs in its own folder with no
environment, so nothing in its input names a path. A trusted program can still look around your
disk by itself.

#### How do I see what my program writes to stderr?

Run `coxswain --plugin test <its folder> <a file>`. It prints the first 64 KiB of what the
program wrote to stderr in each call, each line marked `|`. Its stdout is the wire, so it must
hold nothing but the contract's lines.

#### Can I test a program from its .zip?

Not before it is installed: a program runs from a folder. Test its unpacked folder, or install
it and test it by its id.

---
[← Previous: The contract, preview.wit](contract.md) · [Next: Interactive previews, one contract →](interactive.md)
