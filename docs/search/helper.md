[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# The search helper

The index lives in a helper process that every window and terminal app shares: one index in
memory, one scan of the disk, one `search.db`. It starts with the first app and leaves ten minutes
after the last, or it can start with your session so it reads while no window is open.

![Settings at Finding files with Details → Background reading open: Background reading set to Only when the machine is idle, Start with my session, Read now and Pause…, the path /home/demo/.cache/coxswain/search.db with Show in panel, and Delete what was read (212 KB)](../screenshots/search-helper-session.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [How it works](#how-it-works)
- [Settings and config.toml](#settings-and-configtoml)
- [Check that it runs, and turn it off](#check-that-it-runs-and-turn-it-off)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

Nothing to do: the first app starts it and the others find it. A new window searches at once.

**Start it with my session:**

| Where | How |
|---|---|
| Desktop app | Tick *Settings → Finding files → Details → Background reading → Start with my session* |
| Terminal app | **F12** → *Finding files* → *Background reading* → *Start with my session* (**Space** or **Enter**); or `coxswain --index-service on`, `off` removes it, and `coxswain --index-service` alone prints `on` or `off` |

This registers the helper with the system:

| System | Registration |
|---|---|
| FreeBSD | An XDG autostart entry, `~/.config/autostart/coxswain-index.desktop`, which the desktop session starts at login; an rc.d script and a login-shell line are the other ways ([FreeBSD](../systems/freebsd.md#the-search-helper)) |
| NetBSD | An XDG autostart entry, as on FreeBSD; an rc.d script is the other way ([NetBSD](../systems/netbsd.md#the-search-helper)) |
| OpenBSD | An XDG autostart entry, as on FreeBSD; an rc.d script for `rcctl` is the other way ([OpenBSD](../systems/openbsd.md#the-search-helper)) |
| illumos | An XDG autostart entry, as on FreeBSD; on a server, the SMF service `application/coxswain-index` ([illumos](../systems/illumos.md#the-search-helper)) |
| Linux | A systemd user unit, `~/.config/systemd/user/coxswain-index.service`, with `Nice=10` and idle I/O |
| Linux, the Flatpak | An XDG autostart entry, `~/.config/autostart/coxswain-index.desktop`, that runs `flatpak run --command=coxswain-gui io.github.mwo_dk.Coxswain --index-helper --stay` at login ([Flatpak](../systems/flatpak.md#the-search-helper)) |
| macOS | A LaunchAgent, `~/Library/LaunchAgents/dk.mwo.coxswain.index.plist`, with `Nice` 10, which macOS lists under *System Settings → General → Login Items & Extensions* |
| Windows | A *Run* entry, `coxswain-index`, under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |

It then starts at login and stays, so the backlog is read before any window is opened. Unticking
it (or `off`) removes the registration and stops the running one; the helper goes back to
starting with the first app and leaving ten minutes after the last.

When it reads what has piled up, and pausing it: [Reading when the machine is idle](idle-reading.md).

## What you see

Nothing of its own while it works. Signs of it:

- Find's count line: ` · building index…`, ` · refreshing index`, ` · 412 still to read`.
- *Settings → Finding files*: the *Words* line, *Files read: 31,208 · waiting: 412 · 1.1 GB on
  disk*; *Details → Background reading* shows where `search.db` is. When it cannot be reached, the
  *Words* line says *Not running*, with **Start it** and the note *Background reading is not
  running, so the words in files cannot be searched now.*; **Read now** and **Delete what was
  read** are greyed out.
- In a process list: the app itself, started as `coxswain --index-helper` (or `coxswain-gui
  --index-helper`).
- While it starts (after a change in Settings that restarts it, or when one stopped), Find's
  count line says ` · building index…` and both apps go on drawing; neither waits for it. A
  helper that is still opening `search.db` or loading its model is waited for up to a minute
  before an app searches names by itself; one that runs but cannot be reached (on another machine
  that shares your home folder, say) for 5 seconds, or 15 with the session helper.

## How it works

- **One for all.** The helper is the app itself, started with `--index-helper`. It holds the
  [name index](names.md), reads [text](text.md), makes [vectors](meaning.md), and keeps
  [folder sizes](../panels/folder-sizes.md) and the hashes for [Duplicates](../files/duplicates.md),
  and [transcribes](transcripts.md) the recordings you choose.
- **Private.** The apps talk to it over a Unix socket, `index.sock` in the cache folder, which
  only you can open; each side asks the system for the other's user and hangs up on any other.
  On Windows it is a named pipe whose access list lets in your user alone, and no other machine.
  When the cache folder cannot hold a socket (a path too long for one, or a disk such as exFAT or
  a network share), the socket goes in a folder of yours alone in the session's runtime folder
  (`$XDG_RUNTIME_DIR/coxswain`) or the temporary folder (`coxswain-<your user id>`), and
  `helper.log` says where (and why a place was refused: such a folder that another user made
  first, or that others may enter, is never used). A helper whose socket is removed there (by a
  cleaner of the temporary folder) leaves within seconds, and the next app starts one. On top of
  that, two random tokens are in a file only you can read
  (`index.addr` beside it, with the socket's or pipe's name): a connection without the first
  token is dropped, and the helper answers with the second, so an app never takes another
  program for its helper. A connection has 5 seconds in all to bring the token, and at most 16
  may wait at once without it: for one more, the one waiting longest is closed. An app brings
  the token at once, and gives up on an answer to its hello that has not come whole within
  2 seconds. An app dials only while a helper holds `index.lock` beside it, and a helper removes
  the `index.addr` and `index.sock` a helper that was killed left behind as it starts. Before
  3.3.0 the helper listened on a loopback TCP port, which every user of the machine could reach.
- **Mixed versions across that change.** A 3.3.0 app that finds a helper of before 3.3.0 still
  running (on TCP) asks it to leave, and starts its own. When an older app that is still open
  starts its helper again each time, the 3.3.0 app stops asking after three and searches names by
  itself, and Ask's built-in chat model does not answer in it: close the older app, then start the
  3.3.0 one again. An app of before 3.3.0 cannot reach a
  newer helper: it searches names by itself, as with no helper, until it is restarted on the new
  version. Meanwhile it may try to start a helper (each leaves at once, with a line in
  `helper.log`), and with *Start with my session* on it may say the system did not start the
  helper, which is not so: restart that app.
- **Versions.** A helper steps down only for a newer app. An older app (from 3.3.0 on), still
  open after an update, uses the newer helper when both speak the same protocol (a number in the hello that
  changes only when the requests and replies do). When they do not, the old app leaves the helper
  alone, starts none, searches names by itself, and a notice says once *Coxswain was updated to
  2.7.3: restart it to use background search*. Each of these decisions is a line in `helper.log`.
  Before 2.7.3 a helper stepped down for any other version, so an old window and a new helper
  took turns: the helper left for the old app, whose start brought the new version again.
- **Upgrades that move the program.** The session registration names the program it starts. An
  upgrade can remove that program: a Homebrew cask keeps the version in its path, and an AppImage
  can be moved or replaced by one with another name. When an app finds no helper answering and
  the registration is not the one it writes (another program, or an older version's), it registers itself instead (it rewrites
  the systemd unit, the LaunchAgent or the *Run* entry) and starts it. You see nothing but search
  working; *Start with my session* stays ticked. Before 1.29.0 the system kept trying the removed
  program, and both apps searched names only, without a word.
- **A name that stays.** From 1.29.1 the registration names the program by a link on your `PATH`
  when there is one (`coxswain-gui` or `coxswain`, as Homebrew puts in its `bin` folder), not by
  the versioned file it points to. After `brew upgrade` the link leads to the new version, so the
  helper that starts with your next login is already the new one, before you open the app.
- **An update that replaces the program.** A helper whose own program file is replaced by an
  update (a new app bundle, a package, a new binary in place) notices within about 5 seconds and
  leaves by itself, so systemd or launchd starts the new one in its place (it leaves with a
  failure code for that; a helper an app started is started again by the next app). On a Mac the
  Homebrew cask also stops it with `launchctl remove dk.mwo.coxswain.index` before an upgrade
  replaces `Coxswain.app`: before, macOS killed the old helper whose signed program had changed
  under it and showed a crash dialog for Coxswain. The LaunchAgent stays, so *Start with my
  session* stays ticked, and the next app you open starts the helper again. In the Flatpak and
  the AppImage the helper cannot see its program replaced (it runs from the sandbox or the
  mounted image, which stay as they were): the old helper stays until no app has asked it for a
  while, or a newer app says hello. An Ask answer being written when the helper leaves stops
  there; ask again.
- **When the system does not start it.** With *Start with my session* on, an app that finds no
  helper asks systemd or launchd to start it (`systemctl --user start coxswain-index`, `launchctl
  kickstart`), and again three seconds later. If none answers eight seconds on, the app starts one
  that stays until you log out, and a notice says so once: *Start with my session is on, but
  macOS did not start the search helper, so Coxswain started it until you log out*, with where to
  allow it. Search works either way. On a Mac this happens when *Allow in the Background* is off
  for Coxswain, or a managed Mac does not allow background items.
- **Its log.** The helper writes when it starts, when and why it leaves, and what failed into
  `helper.log` in the cache folder (`~/Library/Caches/coxswain/` on a Mac, `~/.cache/coxswain/`
  on Linux), readable by you alone. It is emptied when it passes 1 MB. On Linux, systemd keeps
  the session helper's lines in the journal instead: `journalctl --user -u coxswain-index`.
- **Without it.** If the helper cannot be reached, each app indexes names by itself; text search
  and meaning then wait for the helper. An app on its own index looks for the helper again every
  30 seconds, and when one answers (a helper that was slow to start), it uses it from then on and
  stops its own index. Before 2.37.1 it went on by itself until it was restarted.
- **Settings.** A change under *Finding files* starts a new helper
  with the new settings.

## Settings and config.toml

| Settings item | Where it is kept | Default |
|---|---|---|
| *Finding files → Details → Background reading → Start with my session* | Not in `config.toml`: the systemd unit, LaunchAgent or *Run* entry itself | Off |

## Check that it runs, and turn it off

| System | What *Start with my session* registers | Check that it runs | Turn it off |
|---|---|---|---|
| FreeBSD | An XDG autostart entry, `~/.config/autostart/coxswain-index.desktop` | `pgrep -lf index-helper` | Untick it, or `coxswain --index-service off`; the running helper stays until you log out |
| NetBSD, OpenBSD, illumos | The same entry | `pgrep -lf index-helper` (illumos: `pgrep -fl index-helper`) | The same |
| Linux | A systemd user service, `coxswain-index.service` | `systemctl --user status coxswain-index` | Untick it, or `coxswain --index-service off` |
| Linux, the Flatpak | An XDG autostart entry, `~/.config/autostart/coxswain-index.desktop` | `flatpak ps` lists `io.github.mwo_dk.Coxswain` with no window open | Untick it; the running helper stays until you log out |
| macOS | A LaunchAgent, `~/Library/LaunchAgents/dk.mwo.coxswain.index.plist` | `launchctl print gui/$(id -u)/dk.mwo.coxswain.index` | Untick it, or `coxswain --index-service off` |
| Windows | A *Run* entry for your user in the registry | Task Manager → *Startup apps* lists Coxswain | Untick it, or `coxswain --index-service off`, or disable it in Task Manager |

The [guided setup](setup.md#keep-reading-in-the-background) offers it as its last step but one.

## In the terminal app

The same helper, shared with the desktop app. Its Settings have the same *Start with my
session* (**F12** → *Finding files* → *Background reading*), and `coxswain --index-service
on|off` does what the checkbox does. `coxswain --paths` prints where the index, the search store and the model are.

## Questions

#### Is Coxswain running in the background after I close it?

Yes, the helper, for ten minutes, so the next window starts searching at once. Then it exits. With
*Start with my session* it stays for good.

#### How do I stop the helper?

Close every Coxswain window and wait ten minutes. With *Start with my session* on, untick it (or
`coxswain --index-service off`), which also stops the running one. Do not kill it by name: an app
still running would start another.

#### Why start it with my session?

So the first pass over your files, and the vectors for search by meaning, are done while no
window is open. Otherwise reading happens only while an app runs and ten minutes after.

#### Can another user on the machine search my files through it?

No. The helper listens on a Unix socket in your cache folder, which no other user can open, and
it asks the system which user each connection comes from and hangs up on any other; on Windows
its named pipe lets in your user alone and no other machine. A connection must also bring the
token, which is in a file only you can read. A program of yours that connects without it is
dropped after 5 seconds at most, and when 16 such connections wait, the oldest is closed for a
new one, so none can use up the helper's files, keep it running, or keep your apps out by
holding connections open. The other way round, a program of theirs cannot pose as your helper:
an app dials only while your helper runs, only the socket in your folder (checking that it runs
as you) or, on Windows, the pipe named in your file, and takes only an answer that brings the
second token from that file. Before 3.3.0 the helper listened on a loopback TCP port: any user
could connect, and only the token kept them out. For the same reason an app run as another user
(`sudo coxswain` with your home folder, say) does not use your helper, nor yours its: it
searches names by itself.

#### Two windows are open. Are my files read twice?

No. Both use the one helper: one scan, one store, one index in memory.

#### After an update, background search stopped while an old window was open. Why?

Before 2.7.3 a helper stepped down for an app of any other version. With a window of the old
version still open after `brew upgrade` (or a replaced AppImage), the new helper left for the old
window, the old window's start ran the new version again through the link on your `PATH`, and that
one left again: `helper.log` shows *an app of version 2.2.0 came: leaving for its helper* over and
over, and the old window ended up searching names alone. From 2.7.3 the helper stays: an older
window uses it, or, when it cannot talk to it, searches by itself and says *Coxswain was updated
to …: restart it to use background search* (status line in the terminal app, *Settings → What's
new* in the desktop app). Close the old window, or restart Coxswain, and everything uses the new
helper. The decision is the helper's, so windows of versions before 2.7.3 are served too.

#### Why are there two `coxswain-gui --index-helper --stay` processes?

From an AppImage, yes: the AppImage's own runtime stays to serve the packed files (its program is
the `.AppImage` file), and it starts the app inside (its program is under `/tmp/.mount_…`). They
are one helper. `<defunct>` `coxswain-gui` processes under an app were helpers that had left;
from 2.7.3 the app waits for them, so none stays.

#### After an update, the index was built again. Why?

The helper of the old version stepped down for the new one, which loaded the saved index and
refreshed it. The text in `search.db` stays.

#### Search inside files and meaning stopped after an upgrade. Why?

Before 1.29.0: *Start with my session* was on, and the upgrade removed the program the
registration started (a Homebrew path with the old version in it, a moved AppImage). The helper
could not start, so Find found names only: words, meaning and *Ask* found nothing, and
Settings said *The search helper is not running, so text cannot be
searched now.* From 1.29.0 the first app you open registers itself and starts the helper. On an
older version, untick and tick *Start with my session* again, or run `coxswain --index-service off`
then `on`.

#### Start with my session is on, but background reading does not start. Why?

The system did not start the helper, or started it and it left. From 2.1.2 the app then starts it
itself (Find searches words again, and *Settings → Finding files* shows *Files read*), and a
notice in the status line (terminal app) or under *Settings → What's new* (desktop app) says why
and where to allow it. To see what happened:

| System | Look at |
|---|---|
| Linux | `systemctl --user status coxswain-index` and `journalctl --user -u coxswain-index` |
| macOS | `launchctl print gui/$(id -u)/dk.mwo.coxswain.index`: `state = running` and its `pid`, `runs` (how often it started), `last exit code`; and `~/Library/Caches/coxswain/helper.log` |

On a Mac, turn on **System Settings → General → Login Items & Extensions → Coxswain → Allow in the
Background**, then untick and tick *Start with my session* again (or `coxswain --index-service off`
then `on`). Before 2.1.2 the LaunchAgent ran the helper as a background job, which macOS keeps on
the efficiency cores with its disk reads throttled: it ran, but the backlog barely moved. The first
app of 2.1.2 you open rewrites the LaunchAgent without that.

#### After updating on a Mac, macOS said Coxswain crashed. Why?

It was the search helper of the old version, still running from inside the app the update
replaced: macOS stops a program whose signed file changed under it and reports that as a crash.
Nothing was lost, and launchd started the new helper at once. Since 2.36.0 the Homebrew cask stops
the helper before it replaces the app, and a helper whose program was replaced leaves by itself
within about 5 seconds. A cask installed before 2.36.0 still upgrades once without the stop, as
Homebrew runs the old cask's steps for that upgrade.

#### What is in helper.log?

One line per start (`helper starts, process 70973`), why it left (*no app asked for a while*, *an
app asked it to*, *another helper runs*, *an update replaced its program*, *an app of the newer version 2.7.3 came*), an older app it
serves or cannot serve, an app that found a newer helper it cannot talk to, and errors, such as a search store that could not be
opened, each with the time. Nothing about your files, except the whole text of an error an app's
status line said in short (*Could not open: No permission*), which can name the file it was about.

#### Find said *Words in files did not come in time*. Why?

The helper took the search and had not answered after ten seconds: it was loading a model (an
embedding server starting, say) or reading a very large store. Find shows the names it found
at once, and words and meaning are left out of this search. Select **Try again** (or type
another letter) once the helper has settled. The search is not sent twice: the app closes the
line, and the helper leaves out the rest of that search (words, then meaning) instead of
finishing it for nobody.

#### I changed `[search]` by hand. How do I make the helper take it?

Make any change in Settings, or close every window and wait ten minutes; with the session helper,
`coxswain --index-service off` then `on`.

---
[← Previous: Built-in models](models.md) · [Next: Reading when the machine is idle →](idle-reading.md)
