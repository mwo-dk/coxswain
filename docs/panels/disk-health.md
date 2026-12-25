[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# Disk health

Beside [Space](space.md)'s map, the *Disk health* tab shows the state of the disk the folder is
on: a ZFS pool's health and its last scrub, a btrfs file system's unallocated space, disk errors
and last scrub, whether an SSD is trimmed, and how full the file system is. Beside each state it
says what to do and when, and gives the line to copy.

Coxswain only reads. It never runs a scrub, a balance, a TRIM or a repair: they need root, which
Coxswain never uses, and they load the disks, so you choose when they run. Nothing is read in the
background either: the state is read when Space opens, and again with **Ctrl+R**.

<!-- screenshot: space-health.png: the desktop app's Space in Nord on FreeBSD with the Disk health tab open beside the map: a ZFS pool, Pool zroot fine, Scrub due with its zpool scrub and sysrc lines and Copy, Pool space, Snapshots, TRIM -->

## Contents

- [How to use it](#how-to-use-it)
- [What it reads](#what-it-reads)
- [What to do, and when](#what-to-do-and-when)
- [In the terminal app](#in-the-terminal-app)
- [Notices](#notices)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## How to use it

1. Open Space on a folder: **Alt+U** (`space_view`), or *Space view* in the command list (**F9**)
   or the action menu (**Shift+F10**). In the desktop app also *Where the space goes* in a
   folder's preview or on a drive in the sidebar.
2. Go to *Disk health*, the third tab beside the map: click it, or press **Tab** until the lists
   have the focus and it is shown (map, *By type*, *Largest files*, *Disk health*). When
   something needs attention, the tab says so: a warning sign before its name in the desktop app,
   ` !` after it in the terminal app.
3. Each row has a mark, a title and what was read:

   | Mark | Desktop app | Terminal app | Means |
   |---|---|---|---|
   | Fine | a tick, green | `✓` | Nothing to do |
   | Due | a clock, yellow | `•` | Something to do soon: a scrub not run for over 35 days, or never; TRIM off on an SSD |
   | Needs attention | a warning sign, red | `!` | Something is wrong: a pool not ONLINE, errors found, a nearly full disk, btrfs running out of unallocated space |

4. Under each row: what the step does, when it is due, how long it takes, then *Run it yourself*
   with the line to copy, and where the system can schedule it, *Have the system run it by
   itself* with that line.
5. Copy a line: **Copy** beside it in the desktop app; in both apps **Enter** copies the chosen
   row's line to run and **s** the line that schedules it (the status line, or the line under the
   map, says *Copied: …*). Paste it into a terminal and run it there.

The first line of the tab names the file system and where it is mounted (*btrfs on /*).

## What it reads

Only what the system gives a user without root:

| File system | Systems | What is read | From |
|---|---|---|---|
| ZFS | FreeBSD, NetBSD, illumos, Linux, macOS with OpenZFS | The pool's state and the `status:` text when it is not ONLINE, read, write and checksum errors on its disks, the last scrub and its errors, how full the pool is, the space snapshots hold, `autotrim` | `zpool status <pool>`, `zpool get capacity,autotrim`, `zfs get usedbysnapshots` |
| btrfs | Linux | Unallocated space (what is not yet given to chunks), each disk's error counts, the last scrub and its errors | `/sys/fs/btrfs/<uuid>`, `btrfs scrub status` |
| ext4 | Linux | Errors the file system recorded | `/sys/fs/ext4/<device>/errors_count` |
| Any, on an SSD | Linux | Whether it is trimmed: the `discard` mount option, or `fstrim.timer` enabled | `/sys/class/block`, the mount's options, `/etc/systemd` |
| Any | Linux | SMART, the disk's own health record: only the line to read it, as it needs root | `smartctl` installed |
| Any | All | Free space; on ZFS the pool's fill instead | statvfs |

On OpenBSD, on NetBSD without ZFS, on macOS without OpenZFS and on Windows, the tab shows free
space only; the table below still says what to run there. An older ZFS without `autotrim` (NetBSD's)
shows no TRIM row.

The programs run in the C locale and only read; each may take four seconds at most.

## What to do, and when

The commands as Disk health gives them, for a pool `tank` or a file system mounted at `/`. On
OpenBSD it writes `doas` and on illumos `pfexec` where the others have `sudo`.

### ZFS

| What | How often | Why | Run it | Have it run by itself |
|---|---|---|---|---|
| Scrub | Once a month | Reads every block and repairs what it can from the pool's other copies, before a second fault makes the damage lasting. Minutes to hours; it slows the disks, so start it when the machine is idle | `sudo zpool scrub -- tank` | FreeBSD: `sudo sysrc -f /etc/periodic.conf daily_scrub_zfs_enable=YES` (periodic(8) scrubs each pool every 35 days); Linux: `sudo systemctl enable --now zfs-scrub-monthly@tank.timer` (offered only for a pool name of letters, digits, `:`, `_` and `.`, which systemd passes on unchanged); NetBSD and illumos: `0 3 1 * * /sbin/zpool scrub -- tank` in root's crontab (`crontab -e`; `zpool` by its full path only from `/sbin`, `/usr/sbin`, `/usr/local/sbin` or `/usr/local/zfs/bin`) |
| Check a pool that is not ONLINE | At once | A lost disk or damaged data: the action line of `zpool status` says what to do | `zpool status -v -- tank` (names the disk and the damaged files) | – |
| TRIM | Weekly, or all the time | Tells an SSD which blocks are free, so it stays fast and wears evenly. Seconds to minutes; hard disks need none | `sudo zpool trim -- tank` | `sudo zpool set autotrim=on -- tank` |
| Keep space free | Always | ZFS slows down above 80 % full; Space shows what takes the room | – | – |
| Old snapshots | When they hold much | Space held only by snapshots comes back when they are destroyed ([ZFS snapshots](../files/zfs-snapshots.md)) | `zfs list -t snapshot -o name,used -s used -r tank/home` | – |

### btrfs

| What | How often | Why | Run it | Have it run by itself |
|---|---|---|---|---|
| Scrub | Once a month | Reads every block and checks its checksum, repairing from a second copy where there is one (RAID1, DUP). Minutes to hours; it slows the disk | `sudo btrfs scrub start -- /` | `sudo systemctl enable --now btrfs-scrub@-.timer` (the unit name is the mount point as `systemd-escape -p` writes it: `/home` is `home`), offered only where btrfs-progs installed `btrfs-scrub@.timer` (Arch does; Debian, Fedora and openSUSE do not: there the btrfsmaintenance package's `btrfs-scrub.timer`) |
| Filtered balance | When unallocated space runs low, not on a timer | When it runs out, btrfs says the disk is full while its chunks still have room; a balance packs half-empty data chunks together and frees theirs. Minutes to an hour; it loads the disk, so avoid it during heavy work | `sudo btrfs balance start -dusage=50 -- /` | btrfsmaintenance's `btrfs-balance.timer`, if you want one |
| Look at disk errors | When the counts are not 0 | btrfs keeps them until reset, so an old fault shows too: look at SMART and the cable, scrub, then reset with `btrfs device stats -z` | `sudo btrfs device stats -- /` | – |

*Low* is under 5 GB unallocated, or under a twentieth of a small file system.

### Any file system

| What | How often | Why | Run it | Have it run by itself |
|---|---|---|---|---|
| TRIM on an SSD (Linux) | Weekly | As above | `sudo fstrim -v -- /` | `sudo systemctl enable --now fstrim.timer` |
| Check ext4 errors (Linux) | At once | ext4 recorded damage | `e2fsck -f` on the device while it is not mounted: from a rescue system or at the next start | – |
| SMART (Linux) | Now and then, at once after disk errors | `-H` says whether the disk expects to fail, `-A` its wear and error counts | `sudo smartctl -H -A /dev/nvme0n1` | smartmontools' `smartd` |
| Keep a tenth free | Always | A nearly full file system slows down and fragments; under 10 % free is marked | – | – |
| TRIM on macOS | – | macOS trims Apple SSDs by itself; `sudo trimforce enable` turns it on for others | – | – |
| TRIM on Windows | Weekly | *Optimise Drives* trims SSDs by itself on a schedule | `defrag C: /L` in an administrator's prompt | *Optimise Drives* → *Change settings* |

## In the terminal app

The same tab, the third on the right after **Tab**: each row's mark and title, its state under it,
and for the chosen row (**↑** **↓**) its advice and lines, each after `$ `. The key line says
*Enter copies the line to run · s copies the line that schedules it · Tab the next list · Esc
closes*, and the line under the map *Copied: …* after a copy. The copy goes through the terminal
(OSC 52), as the first-run guide's lines do; in Termux, to Android's clipboard with Termux:API.

<!-- screenshot: tui-space-health.png: the terminal app's Space in Classic blue with Disk health on the right: a ZFS pool on FreeBSD, Scrub due with its zpool scrub line and the sysrc line under it -->

## Notices

After Space has read a disk, the status line (terminal app) or *Settings → Overview → What's new*
(desktop app) says once:

- for each row that needs attention: *Disk health: Scrub: Last on 2026-12-01, errors found: 3 on
  /. Space (Alt+U) → Disk health says what to do.* Once for each disk and row: a pool whose state
  changes (DEGRADED to FAULTED) or a new scrub that finds errors is said again, a fill or free
  space that only moves is not; one dismissed stays dismissed;
- when a program it would read with is missing (`btrfs`, `smartctl`, `zpool`): *Space's Disk
  health cannot read everything here: smartctl is not installed.*, with the install line to copy;
- when something can only be read by root: *Reading the disk's SMART record needs root, which
  Coxswain never uses: …*.

The tab itself always shows the state, dismissed or not.

## Settings and config.toml

Disk health has no settings of its own. It opens with Space (`[keys] space_view`, default
**Alt+U**) and reads again with **Ctrl+R** (`[keys] refresh`).

## Questions

#### Does Coxswain run the scrub or the balance for me?

No, never. A scrub, a balance, a TRIM and a repair need root and load the disks; Coxswain never
runs as root. Disk health shows the state and the line to copy (**Copy**, or **Enter**); you run
it in a terminal, or copy the second line (**s**) so that the system schedules it.

#### Why does it say reading something needs root?

On most systems only root may read a btrfs scrub's last result (`btrfs scrub status`) and a
disk's SMART record. The row says *Not known: reading it needs root*, or for SMART *The disk's own
health record: reading it needs root*, and gives the line that reads it with `sudo`.

#### Why is there no Disk health for my disk?

On OpenBSD, on NetBSD without ZFS, on macOS without OpenZFS and on Windows only free space is shown. A folder on a
network share or inside an archive has none: Space does not open there. The tab says *Nothing to
read for this folder's disk.* when no mounted file system holds the folder. A folder on a
tmpfs (`/tmp` on most Linux systems) shows that file system and its free space only, not the
disk under it: Coxswain asks the system which mount holds the folder.

#### Why is autotrim off on my ZFS pool not marked Due?

ZFS cannot tell Coxswain whether its disks are SSDs, so `autotrim` off is shown as fine, with the
advice and the lines to turn it on. On hard disks it does nothing.

#### Why is a scrub Due when the pool is fine?

A scrub more than 35 days old, or none at all, is marked *Due*: FreeBSD's periodic(8) scrubs
every 35 days by default, and monthly is the common advice for ZFS and btrfs. Run it, or have
the system schedule it with the second line.

#### Does it slow down opening Space?

It reads on its own thread while Space measures, and each program has four seconds at most; the
tab says *Reading the disk's state…* until it is done. Nothing is read when Space is closed. A
disk that does not answer (a network mount whose server has gone) is given 20 seconds, then the
tab says *Not known: the disk did not answer in time*. **Ctrl+R** while a read of that folder
is under way waits for that read instead of starting another.

#### Why is there no line to copy for my pool or mount point?

A name holding a control character (a newline, ^C) or, for a mount point, bytes that are not
UTF-8 gets no line: pasted into a terminal it would cut the line or name another path. Every
other name is quoted for the shell, and `--` comes before it.

---
[← Previous: Space: where the space goes](space.md) · [Next: Git in the panels →](git.md)
