[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Battery

While a laptop runs on its battery, the [search helper](helper.md) does not read files, hash them,
make vectors or [transcribe speech](transcripts.md): it waits until the mains is back, so search does not drain the battery. Searching
itself goes on as usual.

![Settings at Finding files: Names, Files on this machine; Words, Files read: 129 · waiting: 129 · 424 KB on disk, under it Paused while the machine runs on its battery., and the buttons Read now and Pause…; Meaning and Ask off with their Set up… buttons](../screenshots/search-battery-paused.png)

## How to use it

Nothing to do. To read anyway, on battery:

1. Open *Settings → Finding files* (**Ctrl+,** in the desktop app, **F12** in the terminal app).
2. Press **Read now** on the *Words* line (or under *Details → Background reading*). The helper reads the backlog at full speed, without rests, until it is
   done, and makes the vectors too. Transcribing still waits for the mains.

The terminal app's Settings have the same **Read now** ([below](#in-the-terminal-app)).

## What you see

| Where | What |
|---|---|
| *Settings → Finding files* | Under the *Words* line of the status: *Paused while the machine runs on its battery.*, with **Read now** beside it; the same under the *Speech* line while [transcripts](transcripts.md) wait |
| Find | The count line's ` · 412 still to read` stops counting down |

The name index, the file watcher and every search work as usual.

## How it knows

Whether the machine is on battery is asked at most every thirty seconds:

| System | Asks |
|---|---|
| FreeBSD | `sysctl hw.acpi.acline`: `0` is on battery; without ACPI power reporting, never |
| NetBSD | envstat(8): an `acpiacad` adapter whose `connected` is `FALSE` (`OFF` from older envstat); without one, never |
| OpenBSD | `sysctl hw.power`: `0` is on battery |
| illumos | `kstat -p acpi_drv:0:power`: `system power` is `battery`; without that kstat (servers), never |
| Linux | `/sys/class/power_supply`: a supply of type `Battery`, and no mains supply `online`; without a mains entry, a battery that is `Discharging` |
| Termux on Android | `termux-battery-status` (Termux:API), when it is installed: `UNPLUGGED` is on battery; else as on Linux ([Termux](../systems/termux.md#clipboard-and-battery-termuxapi)) |
| macOS | `pmset` |
| Windows | The system's power status |

## Settings and config.toml

None: there is no key to read on battery all the time. **Read now** reads anyway, until the
backlog is done.

## In the terminal app

The same helper, so the same pause. Its Settings (**F12** → *Finding files*) say *Paused while
the machine runs on its battery.* under the *Words* line; **Enter** on that line is **Read now**.
Elsewhere (the panels, Find) nothing says so: the backlog simply waits.

## Questions

#### My desktop PC says it is paused for battery.

It reports a battery (a UPS can look like one). Press **Read now**, or check what
`/sys/class/power_supply` lists: a `Battery` with no mains supply `online`.

#### Does search stop working on battery?

No. Names, text and meaning are all searched as usual. Only reading new and changed files, hashing
them, making vectors and transcribing speech wait.

#### I pressed Read now on battery. Does it stay on?

Until the backlog is done. After that, new files wait for the mains again.

#### Does a file it cannot read keep it paused?

Not once it has been tried. Whether anything waits is asked when the pause begins (and again
after a change the watcher followed), and after that only whether the mains is back. A file
dated in the future, or one that was tried and could not be read for its hash, does not count:
with nothing else to do, the *Paused while the machine runs on its battery.* line goes away. A
file the helper has not tried yet (it started on battery) still counts until it is tried, with
the rest, once the mains is back.

#### Does the file watcher still follow changes on battery?

Yes, for names: a new file is found by name within a second. Its text is read once the mains is
back.

#### Why does it check only every thirty seconds?

Asking costs a little each time, and a pause that starts half a minute late costs nothing.

---
[← Previous: Reading when the machine is idle](idle-reading.md) · [Next: Search settings →](settings.md)
