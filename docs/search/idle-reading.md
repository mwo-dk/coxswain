[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Reading when the machine is idle

The [search helper](helper.md) has work that takes long: the first reading of your files, their
checksums, the vectors of search by meaning, [transcripts of speech](transcripts.md). It does that
only while other programs leave the machine alone, at a low priority, and you can pause it by hand.
Searching is as quick as always, and a file you just saved is read within a minute or so.

![Settings at Finding files in Nord: Words, Files read: 0 · waiting: 329 · 212 KB on disk, under it Waiting until the machine is idle., with the buttons Read now and Pause… beside it](../screenshots/search-idle-waiting.png)

## Contents

- [Choose when it reads](#choose-when-it-reads)
- [Pause it by hand](#pause-it-by-hand)
- [What you see](#what-you-see)
- [What counts as idle](#what-counts-as-idle)
- [What each system can say](#what-each-system-can-say)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## Choose when it reads

*Settings → Finding files → Details → Background reading* (**Ctrl+,** in the desktop app, **F12** in
the terminal app, where **Space** goes to the next choice), and step 6 of the
[setup guide](setup.md#keep-reading-in-the-background):

| Choice | What happens to what has piled up |
|---|---|
| **Only when the machine is idle** (the default) | Read once other programs have left the machine alone for about three minutes; stops within seconds when they need it |
| **Gently, all the time** | Read at once, at a low priority, resting as long as it works: about half speed |
| **Full speed** | Read at once without rests, still at a low priority |

On [battery](battery.md) it waits in all three. **Read now** beside the *Words* line reads
everything at once, whatever is chosen; recordings that wait to be transcribed go on too, except on battery.

## Pause it by hand

A pause holds everything: what has piled up, and files you save as well.

| Where | How |
|---|---|
| Both apps, any panel | **Shift+F10** → *Pause background reading…*, or **F9** → the same |
| *Settings → Finding files* | **Pause…** beside **Read now** on the *Words* line (terminal app: **Delete** on that line, or **Enter** when nothing waits) |
| A shell or a script | `coxswain --reading pause`, `coxswain --reading pause 2h` (`90m`, `1d`, or `tomorrow`), `coxswain --reading resume` |

The menu offers *For an hour*, *Until 06:00 tomorrow* and *Until I say go on*, and while it is paused
**Go on** first. A pause for a time ends by itself. It outlives the helper and the apps: a helper that
starts finds it. **Read now** ends it too, and so does **Read every file again** on the *Meaning* line
([when a model changed under its name](servers.md#the-model-changed-under-its-name-what-now)). Between midnight and four, *tomorrow* is the same morning.
A Coxswain of before 3.3.0 that is still open keeps its own helper, which knows no pause: the apps and
`coxswain --reading` then add *An older Coxswain that is still open reads on: close it to stop that too.*

## What you see

| Where | What |
|---|---|
| *Settings → Finding files*, the *Words* line | *Waiting until the machine is idle.*, or *Background reading is paused until 2026-12-28 16:05.* |
| The same, the *Speech* line | *Waiting until the machine is idle.* while recordings wait |
| Find | The count line ends in *waiting until the machine is idle* or *paused by hand* |
| *What's new* (the notices) | Once, when a thousand files or more have waited for a day |

## What counts as idle

Every few seconds the helper asks the system how much the *other* programs do; its own work and that of
the programs it starts are taken off. The machine is idle after three minutes in a row in which they

- kept less than half of one processor core busy, however many cores there are (less still on a
  machine with one or two);
- read and wrote less than 20 MB a second, and kept no disk busy half the time;
- left the graphics card less than half busy, where the system says so.

So one busy core of 32 is enough to make it wait, and the short gaps between the runs of a benchmark do
not count. When its own work cannot be told from another program's (a [model server](servers.md) on this
machine, or a container of docker's) it holds still now and then for a clear look.

It stops between two files, two batches of vectors or two parts of a checksum. A program it started
(OCR, LibreOffice, Whisper) is ended, and that file is read again later. What was read, hashed or given its
vectors stays, but for the vectors of the last few files, which are made together. A document that Coxswain reads itself is finished first: seconds, for a PDF of thousands of
pages longer. While it transcribes in a container of docker's, or in any container on macOS or Windows,
only the end of a part (some minutes) gives the clear look: pause it by hand there before a benchmark.

The low priority is for the work that takes long, which never holds the search store meanwhile. Your
searches are answered at the normal priority and never wait for it, nor do your questions to
[Ask](ask.md) and *Translate this page*, also while reading is paused by hand. While the
[built-in chat model](ask-builtin.md) answers, what waits to be read waits on, except after **Read now**
and with `background = "full"`.

## What each system can say

| System | How busy it is | The helper's low priority |
|---|---|---|
| FreeBSD | Processor and disks | The programs it starts; its own threads run as usual |
| NetBSD, OpenBSD | Processor and disks | As on FreeBSD |
| illumos | Processor and disks | Its own threads and the programs it starts |
| Linux | Processor and disks; AMD graphics cards | The same, disk use too |
| Termux on Android | Android does not say: it reads *Gently, all the time* | As on Linux |
| macOS | Processor | Its own threads (the *utility* class) and the programs it starts |
| Windows | Processor | Its own threads and the programs it starts, disk use too |

## Settings and config.toml

| Setting | `config.toml` | Values |
|---|---|---|
| *Background reading* | `[search] background` | `"idle"` (the default), `"gentle"`, `"full"`; anything else is `"idle"` |

```toml
[search]
background = "gentle"
```

A pause is no setting: it is the file `reading.paused` in the
[cache folder](../reference/where-things-are-kept.md).

## Questions

#### Will it disturb a benchmark?

No: the benchmark's first seconds make the helper wait, and it does not start again in the gaps between
runs. To have it still from the first second, pause it around the benchmark:

```sh
coxswain --reading pause 2h
sleep 10
./my-benchmark
coxswain --reading resume
```

The ten seconds let it end what it is in the middle of. With the time given, reading goes on by itself
should the script stop half way.

#### Why does it say Waiting until the machine is idle?

Another program used the processor or a disk within the last three minutes: a build, a video, a page
with an animation. Press **Read now** to read what waits at once, or choose *Gently, all the time*.

#### My machine is never idle. Is anything read?

Files you save are, within a minute or so. The rest waits; after a day with a thousand files or
more a notice says so, once. **Read now** or *Gently, all the time* reads them.

#### I updated from a version that always read. What changed?

The default: it was what *Gently, all the time* is now. Nothing already read is read again.

#### Does waiting cost anything?

Next to nothing: a few counters asked every five seconds, and the search store is left alone. With a
model on Ollama, that server is asked every ten minutes which weights it has, paused or not: no file is
read for it.

#### Is a new file found while it waits?

By name within a second. By its words within a minute or so, unless it is paused by hand or the laptop
is on its battery. When more than 500 files change at once (a source tree unpacked), the rest of them
wait like the backlog. Its vectors come when the machine is idle.

---
[← Previous: The search helper](helper.md) · [Next: Battery →](battery.md)
