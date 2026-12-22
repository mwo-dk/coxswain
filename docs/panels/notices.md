[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# Notices and what's new

The window's title says which version runs. Tips tell you of
search you could turn on and of the git history once you are in a repository, and after an
upgrade you can read what the new version brought. The desktop app counts all of this on its
*Settings* button and lists it under *Settings → Overview → What's new*; the terminal app says one thing at
a time in its status line, lists the same under *Settings → Overview* (**F12**), and has
`coxswain --whats-new`. Nothing is listed there twice.

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

![The desktop app's window in Cyber with coxswain X.Y.Z in its title bar, two panes on the home folder, the command line with the Settings button and its count, and the F-key bar](../screenshots/panels-title.png)

## How to use it

**The title** needs nothing: it reads `Coxswain X.Y.Z`, the version. The desktop app sets it
on its window, and on Linux on the title bar GTK draws too (which otherwise kept the title it
was made with). The terminal app sets it as the terminal's title. What can be searched, which
the title also said before 1.41.0, is now the first footer line of
[Find](../search/find-file.md#what-you-see): *563 files indexed · text of 112 files · meaning for 112*.

**What's new, in the desktop app:**

1. Look at **⚙ Settings** at the right of the command line row. A number after it counts the
   tips you have not dismissed plus the versions whose changes you have not read. Its tooltip
   says *Settings · Ctrl+, · What's new: 3, under Overview*.
2. Click it: Settings opens at *Overview*, as **Ctrl+,** does, and *What's new* is there.
   *Overview* in the list on the left shows the same count. `coxswain-gui --settings=overview`
   starts there.
3. Under *For you*, click **Show me** on a tip to go to the Settings area that does it, or
   **Dismiss** to not see it again. Both take it off the list for good. A tip about a faster or
   better model has a second place, Find and *Finding files*: **Show me** leaves it there,
   **Dismiss** silences it there too ([below](#i-dismissed-a-tip-by-mistake-can-i-get-it-back)).
4. Read the versions below, each change of a version in a paragraph of its own. Click a page name
   in them to open that page of these docs on GitHub, in your browser.
5. **Esc** or **Close** closes Settings.

**What's new, in the terminal app:** after an upgrade the status line says once
`Coxswain X.Y.Z is installed: coxswain --whats-new says what it brought`. Run
`coxswain --whats-new` in a shell, or press **F12**: *Settings → Overview* lists what the
versions you have not read brought. Move the cursor onto a version: the box at the bottom says
what it brought. A version with more than the box holds shows its start, ending in *…*, and the
line *Enter shows all of it in the viewer.*; **Enter** opens the whole text, its links written
out, in the built-in viewer with long lines wrapped, and **Esc** there goes back to Settings.

| Key, click or command | Desktop app | Terminal app |
|---|---|---|
| See what is new | Click **⚙ Settings** while it shows a count | **F12** (*Settings → Overview*), or `coxswain --whats-new` |
| A version whole | Shown whole; Settings scrolls | **Enter** on the version: the built-in viewer |
| Every version | *Earlier versions: 54* under *What's new* folds them open | `coxswain --whats-new all` |
| Act on a tip | **Show me**: opens the right Settings area | Run the command it names |
| Dismiss a tip | **Dismiss** (tooltip *Not shown again*) | Nothing to do: shown once, it counts as seen |
| A problem with search | Click it in the status line: it opens the Settings area; **×** dismisses it | Shown once in the status line |

Two notices say once that a default changed in the desktop app, for a setting you never set:
*Right-click now opens the action menu* and *Typing letters now jumps to the first name that starts
with them* (with the key of the command line). Each has **Show me**, which opens the setting, and
**Dismiss**.

## What you see

![Settings at Overview, scrolled to What's new: For you with the meaning tip (Show me, Dismiss) and the tesseract install line (Copy, Show me, Dismiss), then the 2.0.0 notes](../screenshots/whats-new.png)

**The Settings button.** *⚙ Settings* with a small number after it, in the accent colour (in
Cyber, a green outline around green figures). No number: nothing new.

**What's new**, the last part of *Settings → Overview*, from top to bottom:

- **For you**: every tip not dismissed, one per row, its text, then **Show me** (when a Settings
  area does it) and **Dismiss**. Not there when no tip is left.
- **The versions you have not read**, newest first: the version in bold, its date, the mark
  *new*, then what it brought in plain words with the docs pages it names as links. When you
  have read them all, the newest version is shown instead, without *new*.
- **Earlier versions: N**, folded: a click opens every older version, back to the first.

The versions come from the changelog at the bottom of the [README](../../README.md#changelog),
built into the app, so *What's new* needs no network and is in English in every language. The docs
links go to GitHub only when you click one. The versions count as read once *What's new* has been in
sight: the count on the button drops, and the *new* marks go next time.

**The tips**, in this order:

| Tip | When | Show me opens |
|---|---|---|
| *Icons: do you see a folder and a file (…)? If boxes show, choose plain characters in Settings (F12) → Looks → Icons and git glyphs, or install a Nerd Font and set it as the terminal's font.* (with the line that installs one, where Coxswain knows it) | Terminal app only, once: `config.toml` has no `glyphs` line, on a new install and after an update alike | – ([Glyphs and fonts](../customise/glyphs-and-fonts.md#how-to-use-it)) |
| *Coxswain 2.0 renamed keys in config.toml, your comments kept: [keys] mkdir → new_folder, …* | The first start of 2.0 rewrote a `config.toml` of 1.x, once | *Settings → Keys* ([Renamed in 2.0](../reference/configuration.md#renamed-in-20)) |
| *Search inside files has stopped: …* | A scan of the files failed; nothing further is read, and no vectors come, until one works. Dismissed, it comes back with another reason | *Settings → Finding files* |
| *Start with my session is on, but macOS did not start the search helper, so Coxswain started it until you log out. …* (on Linux: *systemd*) | The system was to start the registered helper and did not within eight seconds, so this app started one. The text says where to allow it (on a Mac: *System Settings → General → Login Items & Extensions → Coxswain → Allow in the Background*) and how to see why (`launchctl print gui/$(id -u)/dk.mwo.coxswain.index`, `helper.log`; `systemctl --user status coxswain-index`) | *Settings → Finding files* ([The search helper](../search/helper.md#start-with-my-session-is-on-but-background-reading-does-not-start-why)) |
| *Search by meaning cannot read what files are about: …* | The server did not answer, or refused (a model that is not pulled) | *Settings → Finding files → Details → Meaning* ([servers](../search/servers.md)) |
| *Coxswain X.Y.Z is installed: coxswain --whats-new says what it brought* | Terminal app only: the first start after an upgrade (not the first start ever). The desktop app counts the version on its button instead | – |
| *New: Ctrl+G on a file or folder in a git repository shows its history, commit by commit* | A folder of a git repository has been opened (the key is yours from `[keys]`) | Nothing: it only tells, so it has **Dismiss** only ([Git history](git-history.md)) |
| *New: your files are on ZFS. Alt+Z on a folder lists its snapshots: browse them as folders, compare a file with now, copy back what was* | Your home folder is on a ZFS dataset (FreeBSD, illumos, Linux with ZFS); the key is yours from `[keys]` | Nothing: **Dismiss** only ([ZFS snapshots](../files/zfs-snapshots.md)) |
| *New: search by meaning finds files about your words, in any language. Turn it on* | Text search is on and has files, and search by meaning is off. Terminal app: *…in any language: coxswain --meaning on* | *Settings → Finding files → Details → Meaning* |
| *Search by meaning now uses your Mac's GPU (Metal): about 6× faster* | The built-in model runs on a Mac's GPU; the factor is what the probe measured when the helper started | *Settings → Finding files → Details → Meaning* ([on a Mac's GPU](../search/meaning.md#on-a-macs-gpu)) |
| *Search by meaning runs on the CPU: …* | On a Mac, the built-in model could not use the GPU, with the reason (*this Mac has no Metal GPU to use*, *the GPU failed: …*). Not shown when you chose *Use the CPU only* | *Settings → Finding files → Details → Meaning* ([on a Mac's GPU](../search/meaning.md#on-a-macs-gpu)) |
| *Qwen3 14B runs on the processor here: about 110 s to the first word. qwen3:8b on Ollama runs on your graphics card (…) and answers far sooner.* | Ask's built-in chat model runs on the processor while a server here runs a model on the graphics card, or it takes 10 s or more to its first word. Once per model chosen; the line stays in Settings as long as the choice does | *Settings → Finding files → Details → Ask* ([When it is a poor choice here](../search/ask-builtin.md#when-it-is-a-poor-choice-here)) |
| *The built-in model reads meaning on the processor here. bge-m3:latest on Ollama runs on your graphics card (…) and reads your files far sooner.* | Search by meaning uses the built-in model on the processor while a server here runs an embedding model on the graphics card | *Settings → Finding files → Details → Meaning* ([servers](../search/servers.md)) |
| *Video and sound need GStreamer's good plugins to play here. Install them with: …* (the line for this system; without one, the package names). In an AppImage: *This AppImage plays video and sound only with GStreamer plugins where Debian and Ubuntu keep them, and there are none. …* | Desktop app on the BSDs and Linux, when GStreamer's good plugins are not found | Nothing: **Dismiss** only ([Media](../previews/media.md)) |
| *No Chinese, Japanese or Korean font is installed, so their letters may show as boxes. Install one with: …* | Desktop app on the BSDs and Linux, in Chinese, Japanese or Korean, when `fc-list` finds no font for the language | Nothing: **Dismiss** only ([Chinese, Japanese and Korean](../customise/languages.md#chinese-japanese-and-korean)) |
| *No font for this language is installed, so its letters may show as boxes. Install one, for example …*, in Persian, Armenian or Georgian (*هیچ قلمی برای فارسی نصب نیست…*) | Desktop app on the BSDs and Linux, in Persian, Armenian or Georgian, when `fc-list` finds no font for the language | Nothing: **Dismiss** only ([Persian, Armenian and Georgian](../customise/languages.md#persian-armenian-and-georgian)) |
| *This machine has NVIDIA GeForce RTX 4070, but no model server answers, so search by meaning and Ask run the built-in models on the processor. A local Ollama would run them on the graphics card with CUDA, much faster: … Install: curl -fsSL https://ollama.com/install.sh \| sh* | Search by meaning or Ask uses a built-in model, the machine has a graphics card (not a Mac) and no model server answers. The desktop app adds **Copy** for the command; Coxswain never runs it | *Settings → Finding files → Details → Ask*, or *Meaning* when Ask has no built-in model ([A graphics card and no server](../search/setup.md#a-graphics-card-and-no-server)) |
| *Found OneDrive, Dropbox: files that are only online are found by name only, so nothing is downloaded. Change in Settings* | The helper found files only in the cloud, and `cloud` is not `"all"`. Terminal app: *… cloud = "all" in config.toml reads them* | *Settings → Finding files* ([Cloud files](../search/cloud-files.md)) |
| *To look inside it, install 7-Zip: pkg install 7-zip* (the line for this system; without one, *… install 7-Zip from 7-zip.org and put it on PATH.*) | *Open disk images, CHM and CBR like folders* is on and no 7-Zip (`7zz` or `7z`) is installed. The desktop app adds **Copy** | *Settings → Behaviour* ([Disk images](../files/disk-images.md#what-it-needs)) |
| *Install tesseract to search the words in scans, screenshots and pictures: sudo apt install tesseract-ocr* (the line for this system; without one, the text ends at *pictures*) | Text search is on and the helper found no tesseract. The desktop app adds **Copy** for the line; Coxswain never runs it | *Settings → Finding files* ([Installing what is missing](../search/scans.md#installing-what-is-missing)) |
| *A folder sync that has ended set aside 214 files (1.2 MB) it replaced or deleted, and the bin cannot take them here, so they are still in …* | A [folder sync](../files/compare-folders.md#where-did-my-replaced-files-go) cut short left its *.coxswain-sync-…* folder where the bin cannot take it (Windows, a disk without a bin); once per folder | *Settings → Privacy and updates → Disk use*, scrolled to *Your own files, kept aside by Coxswain* (`disk_yours`) |
| *Read other formats with Apache Tika is on, but neither podman nor docker is installed: install one to read OneNote, XPS, CHM and Outlook files.* | `[search] tika` is on and neither podman nor docker is installed (or `[preview] container = "off"`) | *Settings → Finding files* ([Other formats with Apache Tika](../search/tika.md)) |
| *Transcribe speech is on, but cannot run here: …* with why (no whisper.cpp and no podman or docker, a download that failed) | `[search] whisper` is on and the helper cannot transcribe | *Settings → Finding files* ([Transcripts of speech](../search/transcripts.md)) |
| *macOS: Coxswain lists the bin only with Full Disk Access (…); without it the bin opens in Finder. Files cannot be put back from Coxswain, only deleted for good.* | On a Mac, once the bin has been looked at (the sidebar reads it every 30 seconds) | Nothing: **Dismiss** only ([The bin](../files/bin.md#which-bin-on-each-system)) |
| *In the Flatpak, Coxswain sees only its own bin, not the system's: …* | In the Flatpak, once the bin has been looked at | Nothing: **Dismiss** only ([The bin](../files/bin.md#which-bin-on-each-system)) |
| *Plugins cannot run on this system yet: there is no engine for them here. Coxswain shows and searches files without them.* | Coxswain built with plugins (`--features plugins`) on OpenBSD or NetBSD, which have no engine for them yet; once | Nothing: **Dismiss** only ([Installing and testing a plugin](../plugins/install-and-test.md#building-coxswain-with-plugins)) |
| *In Termux: run termux-setup-storage once, and Alt+F1 lists your phone's folders (shared storage, Downloads, DCIM …)* | Terminal app in Termux, before `~/storage` exists. The terminal app copies nothing; run the line yourself | Nothing: run it in Termux ([Termux](../systems/termux.md#your-phones-folders)) |
| *In Termux: pkg install termux-api and the Termux:API app put copied lines on Android's clipboard and tell the search helper when the phone runs on its battery* | Terminal app in Termux, without `termux-clipboard-set` | Nothing ([Termux:API](../systems/termux.md#clipboard-and-battery-termuxapi)) |

**Problems in the status line.** The first two, a problem with search, also show in the desktop
app as a button at the right of the command line row, before *⚙ Settings*, with **×** beside it:
a click opens the Settings area. While an [update is available](../reference/updates.md), its
button takes that place and the problem waits. The other tips here are never in the status line of the
desktop app; a [feature tip](tips.md), once a day at most, is, when nothing else is.

**Terminal app:** one tip at a time in the status line, once, when no dialog is open and the index
is ready. A tip waits while you type on the command line or use quick search, and counts as seen
only once it has been drawn. [Pick mode](../reference/pick-mode.md) shows none: its status line says what is
asked for.

A tip dismissed, acted on or (in the terminal app) shown is not listed again, in either app; the
versions read are read in both. Only **Dismiss** silences a tip about a faster or better model:
after **Show me**, or once the terminal app's status line has shown it, it still stands in Find
and in *Settings → Finding files*. Both apps keep this in the shared state file
([What the apps remember](session.md)).

### `coxswain --whats-new`

```text
$ coxswain --whats-new
1.29.0  2026-10-04
  Search inside files and Ask have keys of their own: Shift+F7 … Find <https://github.com/mwo-dk/coxswain/blob/master/docs/search/find-file.md> · …
```

Each version is a line with its number and date, then its changes on one indented line, emphasis
taken out and each docs link written as the page's name followed by its address on GitHub. It
prints the versions not read yet, or the version you run when there are none, then counts them as
read. `coxswain --whats-new all` prints every version, newest first.

## Settings and config.toml

None. These tips cannot be turned off ([feature tips](tips.md) can); each is shown until it is dismissed or acted on in the desktop
app, once in the terminal app. The title cannot be changed. *Settings → Overview → What's new* only shows them.

## In the terminal app

The same tips and title. Differences: there is no count; tips come one at a time in the status
line, once, and name the command instead of a Settings area; after an upgrade a tip points to
`coxswain --whats-new`, which prints the versions in the shell. *Settings → Overview* (**F12**,
or **F9** → *Settings*) lists the tips not shown yet, where **Enter** opens the area that does it, and what
the versions you have not read brought. The title
is the terminal's (a terminal that does not show titles shows nothing).

## Questions

#### What does the number on the Settings button count?

The tips under *For you* that you have not dismissed or acted on, plus the versions after the
one you last read about. Click the button: *What's new* opens, the versions count as read, and the
number drops to the tips that are left. **Dismiss** or **Show me** takes those away.

#### Where did the tips in the status line go?

In the desktop app they moved to *Settings → Overview → What's new*, so the command line row stays quiet
and a tip waits there until you act on it. Only a problem with search (*Search inside files has
stopped: …*, *Search by meaning cannot read what files are about: …*) is still a button in the status line, and
it is in the list as well. The terminal app still shows one tip at a time in its status line.

#### How do I see what an upgrade brought?

Desktop app: click **⚙ Settings** while it shows a number, or *Settings → Overview → What's new*. The
versions you have not read are at the top, marked *new*. Terminal app: **F12** → *Overview*, or
`coxswain --whats-new` in a shell. In the terminal app, **Enter** on a version shows all it brought in the
built-in viewer; **Esc** comes back.

#### Why does a version end in "…" in the terminal app?

Its changes are longer than the box at the bottom of Settings holds at this terminal size (a
weekly release can bring a hundred). Press **Enter** on the version: the built-in viewer shows
all of it, and **Esc** goes back to Settings. The desktop app shows every version whole.

#### How do I read about older versions?

Under *Settings → Overview → What's new*, click *Earlier versions: N*. In a shell, `coxswain --whats-new all`. The same
table is at the bottom of the [README](../../README.md#changelog).

#### Does What's new go on the internet?

No. The changes are built into the app. Only a click on a docs link opens your browser at
GitHub. The [update check](../reference/updates.md) is separate.

#### I dismissed a tip by mistake. Can I get it back?

A tip about a faster or better model (Ollama on your graphics card, a larger model on a Mac, a
model for code), yes: *Settings → Finding files* keeps it listed as *(Silenced)*, with *Show
again* (terminal app: **Delete** on its row)
([how](../search/servers.md#why-does-it-say-a-server-would-be-faster-and-how-do-i-stop-it)). The
others not from the app: they are remembered in the state file. Each one's action is still there: *Settings → Finding files → Details → Meaning*, `coxswain --meaning on`, and so on.

#### I use both apps. Will I see each tip twice?

No. Both read and write the same state file, so a tip seen in one is seen in the other. The same
goes for versions: after `coxswain --whats-new`, or the terminal app's upgrade tip, the desktop
app no longer counts that version.

#### Where did "search: names · text" in the title go?

To Find's footer, where it is used: see [The screen](the-screen.md#where-did-search-names--text-in-the-title-go).

#### The title on Linux used to say just "Coxswain". Why the change?

GTK's title bar kept the title the window was made with. The desktop app now sets that bar's title
too, so the version shows on Linux as on macOS and Windows.

#### Why did the Ollama tip appear?

The built-in models run on your processor, the machine has a graphics card and no model server
answers. A local Ollama would run them on the card, much faster: see
[A graphics card and no server](../search/setup.md#a-graphics-card-and-no-server), and
[how to silence it](../search/servers.md#why-does-it-say-a-server-would-be-faster-and-how-do-i-stop-it).

---
[← Previous: The screen](the-screen.md) · [Next: Moving around and going to a folder →](moving.md)
