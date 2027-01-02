[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Separate programs

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: see
> [Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins).

A plugin can be a separate program instead of a WebAssembly component (`kind = "program"` in
[the manifest](manifest.md#the-plugin-table)). This is for languages that do not build
components well, such as Java or Julia, and for programs that exist already. It speaks
[the same contract](contract.md), carried as JSON lines over its standard input and output.
Coxswain checks every answer the same way.

A program is not sealed as a WebAssembly plugin is, so Coxswain runs it in **the system's
sandbox**: there it reads its own folder, the system's libraries and the files Coxswain hands it,
and nothing else. It cannot open your files, use the network or start other programs. If it
needs more, you can **trust** it in Settings → Plugins; it then runs without a sandbox, with your
rights. NetBSD, illumos and Android have no sandbox for programs, so there **no program
runs**, trusted or not: Coxswain refuses to install one and says why.

## Contents

- [The sandbox](#the-sandbox)
- [Trusting a program](#trusting-a-program)
- [How a program is started](#how-a-program-is-started)
- [The wire](#the-wire)
- [The values](#the-values)
- [Limits](#limits)
- [When a program fails](#when-a-program-fails)
- [Questions](#questions)

## The sandbox

A program you have not trusted runs in the sandbox of the system Coxswain runs on. It is the
same for both apps and for `coxswain --plugin test`.

| System | The sandbox | What the program may read |
|---|---|---|
| FreeBSD | Capsicum's capability mode. Coxswain starts the runtime linker (`/libexec/ld-elf.so.1 -f`) on the program's open file, with its folders as handles (`LD_LIBRARY_PATH_FDS`), each held to looking up and reading (`cap_rights_limit`), so nothing can be created, written, renamed or removed through them | Its own folder, `/lib`, `/usr/lib` and `/usr/local/lib`, for its libraries only; no path at all |
| OpenBSD | `unveil` for the disk: its own folder and the system's libraries, for reading, and to the program nothing else is there; `pledge` for the rest: the promises `stdio` and `rpath` alone. Both are set before the program starts, hold from its first instruction, and cannot be widened | Its own folder, `/usr/lib`, `/usr/local/lib`, `/usr/libexec/ld.so` and `/var/run/ld.so.hints`; the time zone's files, through the system's C library |
| NetBSD, illumos, Android | **None, so no program runs there,** trusted or not ([why](#why-does-no-program-run-on-netbsd-illumos-and-android)) | Nothing |
| Linux | Landlock for the disk, and a seccomp filter that allows only the system calls a program needs | Its own folder, `/usr`, `/lib`, `/lib64`, `/lib32`, `/bin`, `/sbin`, `/nix/store`, `/etc/ld.so.cache`, `/etc/localtime`; `/dev/null` and `/dev/urandom` (not `/dev/zero`, whose shared maps would be memory no limit counts); the details of any file (whether it is there, its size and times) and where a link points (`readlink`, a handle opened with `O_PATH`), but not its contents |
| macOS | The system's sandbox, with a profile that denies everything else, applied by `/usr/bin/sandbox-exec` | Its own folder, `/usr/lib`, `/usr/share`, `/System/Library`, the system's cryptex (`/System/Cryptexes`, where macOS 13 and later keep the system libraries), `/Library/Apple`, `/private/var/db/dyld`, `/private/etc/localtime`; `/dev/null`, `/dev/urandom` and `/dev/random`; no other volume under `/System/Volumes`; the details of any file (whether it is there, its size and times) and where a link points, but not its contents, and no folder's list of names; the names in `/` (dyld needs them), nothing below |
| Windows | An AppContainer of its own, with no capabilities, in a job that allows one process. It runs from a copy of the plugin's `plugin.toml`, entry and `web\` in the AppContainer's own folder (`%LOCALAPPDATA%\Packages\coxswain.plugin.<hash>`), every file and folder of which Coxswain holds to reading and running for it, `AC\Temp` too; no permission of your folders is changed. A new copy is made beside the old one when the plugin's files change, and the old one goes once no program runs from it; all of it goes with the plugin, and after `coxswain --plugin test`. What Windows keeps for each AppContainer outside that folder stays writable for it: its own part of the registry and its own named objects (events, pipes), which no other program reads | Its own copy, and what Windows lets every AppContainer read, such as `C:\Windows` |

On each of them the program:

- **cannot open your files.** It reads the file it shows through Coxswain, by number, as before
  ([The wire](#the-wire)). Nothing in the sandbox can write to the disk, nor change a file's
  size, mode, owner, times or extended attributes by its path (on Windows but its own part of
  the registry, above).
- **cannot use the network.** On Linux it can make no socket but a connected Unix stream pair of
  its own (`socketpair`), and send to no address; the same on OpenBSD; on FreeBSD, macOS and
  Windows it cannot connect or bind one.
- **cannot start another program.** It may make threads, but no process (on FreeBSD its limit
  of processes is 0), and no program can be run from it (FreeBSD, OpenBSD, Linux, macOS).
  On FreeBSD, where root may start processes past any limit, a Coxswain running as root does
  not sandbox programs: they run only once trusted. On Linux Landlock lets it run only its own
  file and its loader (`PT_INTERP`), and only a loader that is a plain file under `/lib`,
  `/lib64`, `/usr/lib`, `/usr/lib64` or `/nix/store`; a program naming any other does not start.
- **cannot reach other processes:** no signals to them (on Linux not even one aimed through a
  file's owner, `F_SETOWN`; on OpenBSD it may signal its process group, which is its own alone, and write to the system's log), no debugging, no reading their memory. But on macOS a sandboxed
  program can still read the command lines and environment your other programs started with
  (`kern.procargs2`) and their details (`kern.proc`): macOS's sandbox does not keep it from
  them. So Coxswain keeps its own keys out of reach there:
  - a program in the sandbox is started by a helper, `/bin/sh` with an empty environment, so
    its parent holds nothing to read; the program itself gets no variables at all (through
    `env -i`). The helper stops the program when Coxswain ends, however it
    ends (within a second);
  - a key Coxswain reads from a variable (`meaning_key_env`, `ask_key_env`, a store's
    `access_key_id_env`, `secret_key_env`, `session_token_env` or `connection_string_env`) is
    read once, as the settings load, and kept in memory; its value is then overwritten with
    zeros where Coxswain's environment holds it, and the variable is removed, so neither
    Coxswain's own command line and environment nor any program it starts holds it. The search
    helper is handed the two search keys over a pipe, not in its environment.

  What is left: the variable's name stays readable, only its value is gone; the key is in the
  environment of the program that started Coxswain (your shell, launchd), and of any other
  program that has it, until Coxswain has read its settings. And everything started from
  Coxswain on a Mac no longer has that variable: a terminal, a user-menu command, a script, an
  editor. Name a variable of its own in the setting (`COXSWAIN_OPENAI_KEY`, say), not one other
  programs need, such as `OPENAI_API_KEY`. A name with `=` in it (a key pasted in its place) and
  the system's own `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `TERM`, `TMPDIR`, `LANG`, `DISPLAY` and `SSH_AUTH_SOCK` count as unset. So on a
  Mac, while an untrusted plugin may run, do not give other programs a password or token on
  their command line or in their environment. Of the other kernel values (`sysctl`) it reads
  only those a program needs to start: the hardware's (`hw.*`), the system's version and kind,
  the host's name and its own CPU type.
- **on Linux, makes only the system calls a program needs.** The filter is a list of what is
  allowed, measured on C, Go and Rust programs; any other call, a new one too, is refused with
  `EPERM`. Among those refused: reading or setting extended attributes and watching files
  (`inotify`, `fanotify`), which Landlock does not cover.

**It fails closed.** When the sandbox cannot be set up (a Linux kernel without Landlock, or
older than 6.2, whose Landlock cannot refuse truncating a file; a FreeBSD kernel without Capsicum, a system call refused, a missing `sandbox-exec`), the program
does not run. The preview says *… cannot run in this system's sandbox (why): it runs only once you
trust it in Settings → Plugins*, and Settings shows it as *not trusted: does not run*.

**What it means for a program:** it must be a native program that needs nothing but its own
folder, the system's libraries and its stdin and stdout. On FreeBSD and Linux it must be a binary
(ELF): a `#!` script does not run in the sandbox (on Linux, because the script names its own
interpreter, which the sandbox would then have to let run), only once trusted. A program that needs more, such as a Java program
reading its runtime from elsewhere, or one that writes temporary files, runs only once trusted.

## Trusting a program

| Where | What you do | What you see |
|---|---|---|
| Install | Install the program from a folder or a `.zip`, as any plugin. | The install shows its kind, *a separate program: it runs in this system's sandbox …*, and *It runs in the sandbox: it cannot open your files, use the network or start other programs …*. Where the sandbox cannot be set up: in red, *This system has no sandbox for programs: it does not run until you trust it …*. On NetBSD, illumos and Android it is not installed: *… is a separate program and this system has no sandbox for it: it does not run here*. |
| Desktop app, Settings → Plugins | Tick **Trust it: run it without a sandbox** under the plugin. | A red line asks first. **Trust it** confirms, **Cancel** keeps it untrusted. Untick the box to take the trust back; that does not ask. |
| Terminal app, Settings → Plugins | Go to the **Trust it** row under the plugin and press **Space** or **Enter**. | The line at the bottom asks first. **Y** confirms, **Esc** keeps it untrusted; **Enter**, or a key held down, does not answer. On a trusted program, Space or Enter takes the trust back at once. |
| `config.toml` | Written by Settings: `[plugins] trusted = [{ id = "<id>", program = "<SHA-256>", manifest = "<SHA-256>", web = "<SHA-256>" }]` | The plugin's row reads *trusted: runs without a sandbox*. Untrusted, it reads *not trusted: runs in the sandbox*, or in red *not trusted: does not run* where the sandbox cannot be set up. |

- **Trust is for the files you trusted.** Settings keeps the SHA-256 of the program's entry
  file, of its `plugin.toml` and of its `web/` folder (each file's path, length and bytes)
  beside its id. Each time it is started, Coxswain hashes them again; when any changed (another
  file put in its place, a manifest edited, a page in `web/` changed), it is not trusted: it
  runs in the sandbox again, or not at all where that cannot be set up, and its row says so.
- **The folder holds nothing else.** A program's version folder may hold only `plugin.toml`, its
  entry and `web/`. Anything else beside them (a library the program would load, another
  program) is not hashed, so Coxswain refuses to trust the program, or to start it, in the
  sandbox or not, while it is there; the preview names the file it found, so a stray
  `.DS_Store` or `Thumbs.db` can be removed. The entry must be a plain file, not a link (on
  Windows no reparse point of any kind); on Windows it must end in `.exe`.
- **What the program itself loads from elsewhere is not pinned.** Libraries of the system, or
  files a trusted program reads outside its folder, are not hashed. An untrusted program runs in
  [the sandbox](#the-sandbox), which reads only its folder and the system's libraries.
- **The file checked is the file that runs.** On FreeBSD, illumos, Linux and Android Coxswain
  hashes the entry from the file it has opened and runs that same open file (`fexecve`, on Linux
  `execveat`), so another file put in its place between the check and the start is not the one
  that runs. There a `#!` script needs `/dev/fd` (on FreeBSD, `fdescfs` mounted). On Windows the
  file stays open, with no other program allowed to write, rename or delete it, until the
  program has started. macOS and OpenBSD cannot run an open file, so there it is started by
  its path. Coxswain compares the path's device, inode and change time with those of the file it
  hashed, just before the start and once more after it, and a program whose file was swapped or
  written in between is not started, or stopped before it is handed anything: *its file changed
  since it was checked*. What that does not see is a folder above the file swapped for that moment
  and back, and on macOS in the sandbox a swap after the second look, as a helper starts the
  program there; what was put in its place then runs in the sandbox.
- **A change in the moment between the check and the start is not seen** on FreeBSD and Linux where
  another program may write to the file then: they do not start a file someone still holds open for
  writing, but do start one written and closed in that moment. A `#!` script can also change after
  its start, until its interpreter has read it. A page in `web/` is read from the disk each time
  the preview asks for it, on every system, so a change to it after the check is shown, for as long
  as the preview is open. Any program
  that can write to the plugins folder as you can also write its own trust into `config.toml`, so
  keep both yours alone.
- **A trusted program is read in full at every start,** and no answer is remembered, so a change
  made before that check is seen, whatever the file's times say. One you have not trusted is not
  hashed, as it stays in the sandbox. In Settings → Plugins the terminal app shows *Loading…* on
  the trust row until the program has been read; if that check fails, the row starts with `[?]`,
  and **Space** or **Enter** tries again.
- **Keep a trusted program small if it reads many files:** Find and Ask start it once for each
  file, and on a fast laptop the check takes about 4 ms at 5 MB and about 75 ms at 100 MB, so 40
  seconds or 12 minutes for 10,000 files.
- **A config.toml with a mistake trusts nothing.** When `config.toml` cannot be read, or has a
  mistake anywhere, no program runs unsandboxed until it is mended.
- **Two Coxswains writing trust at once** (the terminal app and the desktop app) take turns:
  every change to `config.toml` holds a lock on `config.toml.lock` beside it, so neither change is
  lost.
- **Installing the plugin again,** a new version or the same one, drops the trust. Removing it
  drops the trust as well.
- **Until you trust it,** it runs in the sandbox. Where it cannot, a preview of one of its files
  says that it runs only once you trust it, and names Settings → Plugins; Find and Ask leave its
  files for a later scan.
- **`coxswain --plugin test <package> <files>`** runs a program without being trusted, because
  you asked for that run, in the sandbox where the system has one, as an untrusted program runs.
  It prints a line that says which.

## How a program is started

- **The entry:** the manifest's `entry`, a plain file in the package. On Windows it must end in
  `.exe`: a `.bat` or a `.cmd` would run through `cmd.exe`, so those are refused at install.
  Installing makes the entry readable and runnable for you alone (the BSDs, illumos, Linux and
  macOS).
- **Never through a shell, and with no arguments.** On macOS a program in the sandbox is
  started by a helper, `/bin/sh` with an empty environment, which only passes on a stop and the
  program's end ([The sandbox](#the-sandbox)); no shell reads the program's path or input.
- **An empty environment:** no variables at all. On Windows it gets only `SystemRoot`, which
  DLLs need to load, and in the sandbox `APPDATA`, `LOCALAPPDATA`, `TEMP`, `TMP` and
  `USERPROFILE`, each naming its AppContainer's own folder, which Windows needs to start it
  there; in FreeBSD's sandbox the runtime linker gets `LD_LIBRARY_PATH_FDS`.
- **The working folder:** the plugin's installed version folder, where its `plugin.toml` is.
- **Handles:** stdin, stdout and stderr are pipes. On the BSDs, illumos, Linux and macOS every
  other handle closes when the program starts, but for one on FreeBSD, illumos, Linux and
  Android: its own entry file, open for reading only, as the program is started from it
  (`fexecve`) and a `#!` script's interpreter reads it. On Windows Coxswain starts it with a
  list of the handles it inherits, the three pipes alone, and suspended: it runs only once its
  job holds it.
- **One process is one session:** one open preview, or one file read for Find and Ask. The
  process is stopped when the preview closes, after five minutes with no input, when it
  passes a cap, and when Find and Ask stop reading (a Stop). A program reads each file in one
  process: [text on several threads](contract.md#text-on-several-threads) is for sealed
  plugins only.
- **Stopping:** Coxswain stops it by its own process ID, never a group. On Windows a job object
  also ends anything it started. Elsewhere, a trusted program that starts others must stop them
  itself when its stdin closes; a sandboxed one starts none.
- **If Coxswain ends first,** the program's stdin closes. A program should end when it reads
  the end of its input. On FreeBSD and Linux it is stopped then too (a parent-death signal),
  and on Windows by its job. On OpenBSD one in the sandbox that goes on all the same is ended by the
  system after an hour of processor time, and one that only sleeps stays until you stop it; only its
  private memory is limited then, as nothing watches it any more.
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
   | `switched` | `kind` | a `view`: asked right after the program answered a `next` of `Switch`, not when the switch is refused ([switching](contract.md#switching-the-kind-of-view)) |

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
| What one answer holds | 64 MiB and 1,000,000 strings once decoded, as for a WebAssembly plugin: each string counts its bytes and 24 more, each array or object 24, each number eight bytes (what a `u64` takes), but one byte in a list of bytes (`Tile`, `state`, `shares`), so a 32 MiB tile still fits; `proposed`'s bytes count eight each, within its 1 MiB | The same |
| A request for a file | 4 KiB, its line | The same |
| A read | 1 MiB | The session ends |
| Memory | 1 GiB: the address space on FreeBSD; on OpenBSD private memory, and in the sandbox Coxswain also watches what it has in memory, the files it maps included, not what is swapped out; private memory on Linux, with its main stack held to 8 MiB, and Coxswain also watches its anonymous memory, in memory or swapped out, its shared memory in memory, and its page tables (in the sandbox a shared anonymous map, and one that grows down as a stack, is refused outright); on macOS Coxswain watches its footprint, and a footprint that cannot be read counts as past the cap; on Windows it is a job's limit. A program whose memory cannot be limited is not started | Its next allocation fails, and most programs end then: *the plugin stopped: the program ended (…)*. Past what Coxswain watches, Coxswain stops it, between calls too: *the plugin ran out of memory* |
| Shared memory (FreeBSD, in the sandbox) | None to keep: a `shm_open` or `memfd_create` object is memory no limit counts. Coxswain looks four times a second for a handle or a map of one, and for a Unix socket held at two looks in a row, as a handle may be on its way in it: so no `socketpair` in the sandbox there, which some runtimes make for signals (Tokio with its `signal` feature). The system refuses a program that would keep Coxswain from looking (`procctl`), and one Coxswain cannot look at is stopped too. A lock shared between processes cannot be made (one a user) | *the plugin ran out of memory* |
| Threads, in the sandbox | 512, on FreeBSD, OpenBSD, Linux and macOS: each holds memory of the system's and one of your tasks. Coxswain looks four times a second | The same |
| Processor time between calls, in the sandbox | 10 seconds (five calls' worth), filled again by your keys, clicks and scrolls | *the plugin took too long* |
| Processor time in all (OpenBSD, in the sandbox) | An hour, set by the system so that one left behind ends | The system ends it: *the plugin stopped: the program ended (…)* |
| Open handles | 64 in the sandbox, on FreeBSD, OpenBSD, Linux and macOS: each pipe or socket holds memory of the system's that no memory limit counts. A trusted program keeps your limit | Opening one more fails |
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

#### Does a program need my trust?

Not on FreeBSD, OpenBSD, Linux, macOS and Windows: there it runs in the system's sandbox
([The sandbox](#the-sandbox)), which keeps it from your files, the network and other programs.
Trust it only when it needs more; it then runs without a sandbox, with your rights. On NetBSD,
illumos and Android no program runs, trusted or not.

#### Why does no program run on NetBSD, illumos and Android?

A program that is not sealed needs a sandbox of the system's, and there Coxswain has none. NetBSD
has no call by which a program without root's rights gives up the disk, the network and new
processes for good: `chroot` needs root, its security models (`kauth`) are a kernel module's
work, and it has neither FreeBSD's Capsicum nor OpenBSD's `pledge`. For illumos (its privileges)
and Android nothing is built. Trust alone would be the only way to run one there, for
everyone and every program, so Coxswain runs none: the install, Settings → Plugins, the preview and
`coxswain --plugin test` say *… is a separate program and this system has no sandbox for it: it
does not run here*. A [WebAssembly plugin](security.md) runs on NetBSD and illumos, sealed as everywhere.

#### Why does my program fail in the sandbox but work when I test it by hand?

In the sandbox it can read only its own folder and the system's libraries, write nothing, make
no network connection and start no program. A program that reads a runtime from elsewhere,
writes a temporary file or starts a helper fails there: the preview shows how it ended
(*the plugin stopped: the program ended (…)*), and `coxswain --plugin test <its folder> <a file>`
prints what it wrote to stderr. Make it work with its folder alone, or trust it.

#### Why does my Rust program panic when it sleeps on FreeBSD?

`std::thread::sleep` uses `clock_nanosleep`, which FreeBSD's capability mode refuses, and Rust then
panics. Wait with `std::thread::park_timeout`, a channel's `recv_timeout`, or `poll` instead.

#### Why does a program say it cannot run in this system's sandbox?

The sandbox could not be set up, so the program does not run: on Linux, a kernel without
Landlock (or with it turned off) or older than 6.2, or a seccomp filter refused; on OpenBSD, a release
before 7.8; on FreeBSD, a kernel without Capsicum, or `security.bsd.unprivileged_proc_debug` set to 0 (an option of the installer's hardening
menu), with which Coxswain cannot see what memory a program holds; on macOS, no `/usr/bin/sandbox-exec`. The message names the cause. Coxswain never falls
back to running it unsandboxed; trusting it in Settings → Plugins does that, if you choose.

#### Why does a program I trusted stop working after an update?

Trust is for the copy you trusted, by the hashes of its entry and its manifest. Installing the
plugin again, or a new version, drops it, and a changed file no longer matches, so new code
never runs on the old trust. Tick **Trust it** again in Settings → Plugins.

#### Why did all my programs stop running at once?

`config.toml` has a mistake, or cannot be read. Trust is then taken as empty rather than as it
was read before. Settings names the line with the mistake; mend it and the programs run again.

#### Can a program see the file's path?

No. It asks for file 0 by number and gets its bytes. It runs in its own folder with no
environment, so nothing in its input names a path. In the sandbox it could not open the path
anyway; a trusted program can still look around your disk by itself.

#### How do I see what my program writes to stderr?

Run `coxswain --plugin test <its folder> <a file>`. It prints the first 64 KiB of what the
program wrote to stderr in each call, each line marked `|`. Its stdout is the wire, so it must
hold nothing but the contract's lines.

#### Can I test a program from its .zip?

Not before it is installed: a program runs from a folder. Test its unpacked folder, or install
it and test it by its id.

---
[← Previous: The contract, preview.wit](contract.md) · [Next: Interactive previews, one contract →](interactive.md)
