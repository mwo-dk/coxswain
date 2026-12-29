[← README](../../README.md) · [Docs index](../README.md) · [Commands, the user menu and scripts](README.md)

# The user menu, F2

**F2** opens a menu of commands, each with a key of its own: one keystroke opens a terminal in
the active panel's folder, shows a file's SHA-256 or runs `git status`, `cargo test` or a zip of
the marked files. It comes with three entries made for your system; the last row, *Add your own
command…* (`+`), opens `config.toml` where your own go. Placeholders put the file under the
cursor or the marked files into a command.

![The desktop app's F2 menu titled Scripts in ~/projects/rocket with the cursor on Cargo.toml: SHA-256 of the file (h) and git status (s), the scripts Make thumbnails and Upload with a script icon and no key, Open the scripts folder with a folder icon, and Add your own command… with the key +; there is no desktop in the sandbox, so Open a terminal here is left out](../screenshots/commands-user-menu.png)
![The terminal app in Classic blue (NC): the User menu box over the panels with SHA-256 of the file (h), git status (s), the scripts Make thumbnails and Upload with no key, Open the scripts folder, and Add your own command… (+); with no desktop in the sandbox, Open a terminal here is left out](../screenshots/commands-user-menu-tui.png)

- [How to use it](#how-to-use-it)
- [The entries it comes with](#the-entries-it-comes-with)
- [Choosing the terminal](#choosing-the-terminal)
- [Your own entries](#your-own-entries)
- [Ready-made entries to copy](#ready-made-entries-to-copy)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on a file, or mark some ([Marking files](../panels/marking.md)).
2. Press **F2**, or pick *Menu* in the command list (**F9**).
3. Press an entry's key to run it at once, or move with **Up** and **Down** and press **Enter**.
   A click runs an entry in the desktop app. **Esc** closes the menu.

| Key | Desktop app | Terminal app |
|---|---|---|
| **F2** | Opens *Scripts*: the entries, then the [script files](scripts.md), *Open the scripts folder* and *Add your own command…* | Opens *User menu*: the same rows |
| An entry's key | Runs it | Runs it |
| **+** | Opens `config.toml` at `[[user_menu]]` | Opens `config.toml` at `[[user_menu]]` |
| **Up**, **Down**, **Enter** | Move, run | Move, run |
| **Esc** | Closes | Closes |

## The entries it comes with

Until you have entries of your own, F2 offers these. Each is made for the system it runs on and
for what is installed there, and an entry that does not fit is left out, not shown broken: no
terminal without a desktop, no hash on a folder or `..`, no `git status` outside a repository.

| Key | Label | Does | Shown |
|---|---|---|---|
| `t` | Open a terminal here | A new terminal window in the active panel's folder: the one you chose ([below](#choosing-the-terminal)), else the system's | When a terminal is found (below) |
| `h` | SHA-256 of the file | The SHA-256 of the file under the cursor, shown with its name (`wait`) | On a file |
| `s` | git status | `git status` (`wait`) | In a git repository, with git installed |

The commands per system when no terminal is chosen (the first one installed is taken):

| System | Open a terminal here | SHA-256 of the file |
|---|---|---|
| FreeBSD | `$TERMINAL`, else the first of `x-terminal-emulator`, foot, Alacritty, kitty, WezTerm, Ghostty, Konsole, GNOME Terminal, Ptyxis, Console (`kgx`), Xfce Terminal, MATE Terminal, LXTerminal, QTerminal, Terminator, Tilix, urxvt, st, xterm | `sha256 -- %f`, else `sha256sum -- %f`, else `cksum -a sha256 -- %f` |
| NetBSD, OpenBSD | the same | the same |
| illumos | the same | `digest -v -a sha256 -- %f`, else `sha256sum` |
| Linux | the same | `sha256sum -- %f`, else `shasum -a 256 -- %f` |
| Android (Termux) | not offered: Termux is the terminal | `sha256sum -- %f` |
| macOS | `open -a Terminal %d` | `shasum -a 256 -- %f` |
| Windows | Windows' *Default terminal application*: Windows Terminal (`start "" wt -d .`) or the console (`start "" powershell`); when it is *Let Windows decide*, Windows Terminal when installed, else the console | `certutil -hashfile %f SHA256` |

On the BSDs, illumos and Linux the terminal is only offered on a desktop (`$WAYLAND_DISPLAY` or
`$DISPLAY` set), not on a text console or over ssh. It is started with `nohup … &`, so it stays
open when Coxswain quits. `$TERMINAL` is taken when the program it names is installed. A
terminal Coxswain knows is told the folder with its own flag (below), so one that keeps a
single process running (kitty, WezTerm, GNOME Terminal) opens there too.

## Choosing the terminal

*Open a terminal here*, and *Open in your git tool* (**Alt+G**) when it opens a terminal, use the
terminal you choose under **Settings → Behaviour → Programs → Terminal**, in both apps. The list
holds *Automatic: …* (what opens when none is chosen, named), the terminals found on this
machine, and *Another command…*, which shows a field (desktop app) or a line to type in
(terminal app) for a command of your own. In `config.toml` it is the top-level key `terminal`:
a name from the table below (any case; the name Settings shows works too), or a command, `{dir}`
being the folder. Leave it out for *Automatic*.

| System | Found | Name | Opens in the folder with |
|---|---|---|---|
| FreeBSD, the other BSDs, illumos, Linux | on `PATH` | `foot` | `foot --working-directory=<folder>` |
| | | `alacritty` | `alacritty --working-directory <folder>` |
| | | `kitty` | `kitty --directory <folder>` |
| | | `wezterm` | `wezterm start --cwd <folder>` |
| | | `ghostty` | `ghostty --working-directory=<folder>` |
| | | `konsole`, `qterminal` | `--workdir <folder>` |
| | | `gnome-terminal`, `ptyxis`, `kgx`, `xfce4-terminal`, `mate-terminal`, `lxterminal`, `terminator`, `tilix` | `--working-directory=<folder>` |
| | | `urxvt` | `urxvt -cd <folder>` |
| | | `st`, `xterm`, `x-terminal-emulator` | started in the folder |
| macOS | in `/Applications` or `~/Applications` (Terminal always) | `terminal` (Terminal) | `open -a Terminal <folder>` |
| | | `iterm2` (iTerm2) | `open -a iTerm <folder>` |
| | the app there, else on `PATH` | `ghostty`, `alacritty`, `kitty`, `wezterm` | `open -na Ghostty --args --working-directory=<folder>` and the like, or the program on `PATH` with the flags above |
| Windows | on `PATH` (cmd and Windows PowerShell always) | `wt` (Windows Terminal) | `wt -d .` |
| | | `pwsh` (PowerShell 7) | `pwsh -WorkingDirectory .` in a new console |
| | | `powershell` (Windows PowerShell), `cmd` | started in the folder, in a new console |
| | | `alacritty`, `wezterm` | `alacritty --working-directory .`, `wezterm start --cwd .` |

On Windows the folder is always `.`, the folder the terminal starts in, so no folder name is
ever on a line that `cmd.exe` or Windows Terminal reads: a name with `&` in it could run what
follows. A command of your own gets `.` for `{dir}` there too; elsewhere `{dir}` is the folder,
quoted for the shell.

When *Open in your git tool* runs a terminal tool (lazygit, tig) in a new window, it is put after
the terminal's own flag for a program (`-e`, `--`, `-x`, or none for kitty and foot); on a Mac
Terminal and iTerm2 type the line into their new window. With a command of your own, the tool
follows your command after the flag its first word's terminal takes (`-e` for one Coxswain does
not know).

```toml
terminal = "ghostty"                      # by name
# terminal = "footclient -D {dir}"        # a command of your own
```

## Your own entries

Each entry is a `[[user_menu]]` table in `config.toml` ([Configuration](../reference/configuration.md)):

The quickest way in is **F2** then **+** (*Add your own command…*): `config.toml` opens in your
editor at its `[[user_menu]]`. When it has none yet, a commented example is written at its end
first: the entries F2 comes with on this system, and one more to start from. Take the `#` off
the lines of an entry to use it. Nothing else in the file is touched, comments included.

```toml
[[user_menu]]
key = "c"                 # the key that runs it inside the menu
label = "cargo test"      # what the menu shows
command = "cargo test"    # run with the shell in the active panel's folder
wait = true               # wait for Enter afterwards (terminal app), show the output (desktop app)
when = "file"             # optional: only on a file ("file") or in a git repository ("git")
```

Your own list **replaces** the entries F2 comes with. To keep them, take them over from the
commented example (or `coxswain --dump-config`) next to yours. `user_menu = []` leaves F2 with
only *Add your own command…* (and the scripts, in the desktop app).

The editor is the one **F4** uses ([Viewing and editing](view-and-edit.md)): in the terminal app
`editor`, `$VISUAL` or `$EDITOR`, else the [built-in editor](editor.md); in the desktop app `editor`, or
the default application for `.toml` files. Editors that take `+line` (vi, Vim, Neovim, nano,
Emacs, micro, mg, joe, kak, mcedit and others) open at the `[[user_menu]]` line; others open
the file at the top. Once you save, the next **F2** lists the new entries; no restart.

In `command`:

| Placeholder | Becomes |
|---|---|
| `%f` | The name of the file under the cursor: the name only, since the command runs in its folder. A name that starts with `-`, `+`, `!`, `(`, `)`, `@`, `|`, `\`, `&` or `~`, or has a `:` or `=` in it (which a program may take for a host or a protocol, `host:file`, or awk for a variable, `x=1`), comes as `./name` (`.\name` on Windows), so the program does not take it for an option; so does every name in an entry that [asks first](#your-own-entries), so a name run as the program (`%f`, `timeout 30 %f`) is never a program of that name on your PATH. On `..` the entry does not run |
| `%d` | The panel's folder, as a full path; on Windows `.`, the same folder, as the command runs there |
| `%s` | The marked files as full paths, separated by spaces; when nothing is marked, the name under the cursor |
| `%%` | A single `%` |

An entry that uses `%f` or `%s` needs a file to put there. On `..`, in an empty panel, or for
`%s` with nothing marked and no file under the cursor, it does not run: the terminal app's
status line and the desktop app's status bar say *Not run: this command uses %f or %s, and
there is no file under the cursor or marked.* So `rm -rf %d/%f` on `..` never becomes
`rm -rf` of the folder itself. An entry with only `%d` (or a literal `%%f`) runs anywhere.

Each is quoted for the shell when it needs it: `'it'\''s here.txt'` on the BSDs, illumos, Linux and macOS.
Names of only letters, digits and `-_./+,:@` stay as they are. On Windows a name that needs
quotes, has a `,` in it or is a number goes in as `"%COXSWAIN_0%"`, a variable that holds it: cmd.exe expands a `%PATH%` even
inside quotes, so a file named `%USERPROFILE%.txt` would otherwise become another name. The
terminal app shows the line with the names in. On the BSDs, illumos, Linux and macOS a name is
handed to the shell as an argument, a value it only expands (the line starts with
`COXSWAIN_0=${1}` and has `"${COXSWAIN_0}"` in the name's place), so names with spaces, quotes or `$(…)` in them stay one word.
Inside your own `"…"` Coxswain closes them before the name and opens them again after it, so the name stays part of that word (`git commit -m "Update %f"`).

**An entry hands the name to the program as one word, and a program that runs its arguments
will run it.** `python3 %f` runs the file; `vim %f` opens it. The name itself never becomes
part of the command: the shell only ever expands it as a value. But your entry can still give
it to a program that reads it as code (`eval %f`, `echo %f | sh`, `sh -c "vim %f"`), and a file
named `$(touch x)` would then run `touch x`.

**So an entry runs at once only when Coxswain can tell that no name reaches such a program;
any other entry asks first.** A dialog titled with the entry's label says *This entry may give a
file’s name to a program that reads it as code* and shows the exact command, names and all.
**Enter** or **Run** (**y** in the terminal app) runs it; **Esc**, **Cancel** (**n**) leaves
it. It asks every time, because the names change: look at them before you run it. In an entry
that asks, `%f` comes as `./name` where it starts a word, so a name is never taken for a program
on your PATH. Inside a plain word (`small_%f`) it stays as it is; after `=`, joined to an option
(`-o%f`, `--input=%f`) or with a `:` or `=` in the name, it keeps `./`.

An entry runs at once only when it is written in plain words that Coxswain reads in full, and
each name goes to a program on a short list, with only the options known to run nothing. The
silent set is kept small on purpose: an option or a `+…` word next to a name may make the
program run something with the name in it (`vim -c '!chmod +x %%' %f`, `less '+!wc %%' %f`),
so everything else asks.

| Runs at once | Asks first |
|---|---|
| Commands joined by `\|`, `&&`, `\|\|`, `;` or `&`, words of plain characters, `'…'` without a placeholder, `"…"` without `$`, a backquote or `\`, and redirections (`vim %f 2>/dev/null`, `ls %d \| sort`) | Anything else on the line: `$` (also `$HOME`, `"$f"`), `$(…)`, backquotes, `\`, `(…)`, `{…}`, a loop, `if`, `case`, a function, a comment, `<(…)`, `>(…)`, a line break, a variable set before a command (`FILE=%f make`) |
| An editor, viewer or player with the name and nothing more (`vim %f`, `less %f`, `mpv %f`, `zathura %f`, `xdg-open %f`, `code %d`; Vim also with `-R`, `-d` or `-p`) | The same with any other option or `+…` word (`vim -c …`, `vim +10 %f`, `less +…`, `emacs -nw %f`, `emacs --eval …`, `mpv --fs %f`, `feh -A …`), and any program not on the list (`kak %f`, `soffice %f`, `mytool %f`) |
| File tools and readers with the options listed for them: `ls -la`, `cp -a`, `mv -f`, `rm -rf`, `mkdir -p`, `chmod +x`, `cat -n`, `head -n 5`, `tail -f`, `wc -l`, `sort -n`, `uniq -c`, `grep -r`, `rg -i`, `cut -d . -f 1`, `du -sh`, `diff -u`, `sha256sum --`, `shasum -a 256 --`, `cksum -a sha256 --`, `echo`, `printf '%%s\n'`, `notify-send` | Any other option, and those that read names from a file or run a program: `file -f`, `sort --files0-from`, `xz --files`, `zstd --filelist`, `rg --pre`, `ag --pager`, `less -k`, `highlight --plug-in`, `bat --pager`, `man -P`; `printf` with anything but `%s` in its format |
| Archives: `tar czf x.tgz %s`, `tar xf %f`, `tar -xf %f -C %d`, `zip -r marked.zip %s`, `unzip %f -d %d` | tar's `-I`, `-F`, `-T`, `--files-from`, `--to-command` and the like, also in a bundle (`tar cTf %f x.tar`); a name as tar's first word; `zip -TT`; `unzip -o` (unzip reads a name as a pattern: `*.zip` would overwrite from every zip); `7z` |
| `make` and `git` with no placeholder (`make test`, `git status`): your own line, run in the panel's folder as you would by hand | `make` and `git` with any name (`make -f %f`, `make -C %d`, `git add %f`, `git log -- %f`, `git -C %d status`, `git commit -m "Update %f"`): both run what a folder holds (a makefile, `.git/config`'s `core.fsmonitor` or hooks), and with a name Coxswain cannot tell which folder that is |
| A script of your own run by a shell or an interpreter, the names after it (`sh script.sh %f`, `python3 tool.py %f`, `deno run x.ts %f`), or by its path (`./script.sh %f`, `~/bin/thumbs %s`, with the `~` outside quotes) | A shell or an interpreter with anything but a script first: `sh -c`, whatever its code (the words after the code reach it too: `sh -c 'find "$@"' _ . -exec …`), `python3 -c %f`, an option (`python3 -m json.tool %f`), or nothing (`sh %f`); a script by a quoted `~` (`"~/bin/x" %f`), which the shell does not expand: that is `./~/bin/x`, in the folder |
| A terminal with the name only as the folder it opens in (`gnome-terminal --working-directory=%d`, `kitty --directory %d`, `foot -D %d`, `open -a Terminal %d`), beside it only `--app-id`, `--class`, `--title` or `--profile` with a fixed value, `--tab`, `--window`, `--new-tab`, `--new-window`, `--maximize`, `--fullscreen` and `--single-instance` | A terminal with any other word: a command (`xterm -e …`, `-- …`, `foot -D %d vim`, `gnome-terminal --command="vim %f"`), `kitty +runpy`, `kitty @ launch`, a short option that is not that terminal's folder option (`xterm -d %d`: the display), and `%s` as the folder (`foot -D %s`) |
| `%s` as plain words of the program (`cp %s %d`, `zip -r marked.zip %s`, `cp -t %d %s`) | `%s` as an option's value, joined to an option or as a redirection's target (`sort -o %s`, `tar cf %s x`, `--directory=%s`, `vim %f > %s`, `sort < %s`): `%s` is one word per marked file, and the second would be a word of its own, an operand or a program to run |
| Known wrappers with the options they are known to take (`sudo -u bob vim %f`, `nice -n 5`, `nohup`, `timeout 30`, `flock l`, `env -i`, `strace -o log`) | A wrapper's option Coxswain does not know (`sudo -s`, `sudo -X`, `flock -c`, `env -S`), and programs that run what they are given: `eval`, `.`, `source`, `xargs`, `watch`, `ssh`, `find -exec`, `sed`, `awk`, `tmux` and the like |
| After a command with a name, only `echo`, `printf`, `true`, `false`, `sleep` or `notify-send`, by those names (`vim %f; echo done`), or in the same pipe a reader that takes what comes in as data (`ls %d \| grep sh`, `sort`, `cut`, `tr`, `wc`) | Any other command after one with a name, which might read a file the first wrote (`echo %f > x; sh x`, `cp %f %f.bak; vim %f`, `cd %d && make`); in a line with a name, a command that keeps code for later or changes how the rest is read (`trap`, `alias`, `unalias`, `eval`, `set`, `export`, `readonly`, `declare`, `typeset`, `local`, `unset`, also behind a wrapper: `nice trap …`), one that starts with a keyword or `time` (`! …`, `if …`), and one that only sets variables (`PATH=.; vim %f`); a pipe into anything else (`\| sh`, `\| xargs rm`, `\| awk …`, `\| cpio`, `\| tar -T -`) |
| Something in the background only at the end of the line (`mpv %f &`); in a pipe, in front of the name, only readers (`cat x \| grep -c y \| echo %f`) | Something in the background before the end of a line with a name (`sh x & echo %f > x`), and in front of a name in a pipe any other program, as the two run at the same time (`tail -f x \| sh \| echo %f > x`) |
| A file named by a placeholder read as input by a reader (`cat < %f`) | Read by anything else (`sh < %f`, `xargs rm < %f`) |
| A program by its exact name (`vim`, `sort`; an interpreter also with its version, `python3.12`) | The same name written another way (`Sort`, `VIM`, `vim1`, `SH`) |
| A pattern that starts with a path, where a name may stand (`vim ./*.txt`, `tar cf ../out.tar ./*`, `ls /tmp/*.log`): it stands for the folder's names as `%s` does | Any other pattern, and one where a name may not stand (`make ./*`, `perl -ne 'print' ./*`, `sh ./*`); any other pattern (`vim *.txt`, `tar cf ../out.tar *`): a file named `--checkpoint-action=exec=…` or `+!cmd` would be read as an option; and a pattern in one word with a placeholder (`sort *%f`) |

**Some entries do not run at all.** Where Coxswain cannot follow how the shell reads the line
around a name, it could not show you what runs: a placeholder after a here-document (`<<`), inside
`'…'` or after `\`, or in quotes left open. Such an entry says *%f stands where Coxswain cannot
tell how the shell reads it…* on the status line and runs nothing; give the name to a program as
an argument instead. On Windows an entry on a file whose name is not valid text does not run
either: *Not run: a name here is not valid text…*. Elsewhere it does
([below](#what-happens-with-a-name-that-is-not-valid-text)).

Coxswain's lists only decide between running at once and asking, and what is not on them asks:
a program Coxswain does not know may run what it is given, so an entry that gives it a name shows
its command first. The safe form for
anything else is a script of your own, run as `./script.sh %f`. `%%` may stand anywhere (`printf '%%s\n' %f`). On Windows an entry
with a placeholder inside its own `"…"` does not run (cmd.exe would expand a `%PATH%` in the
name there), except `%d`, which is `.`.

**On Windows** the same rule and the same dialog hold, read as `cmd.exe` reads the line, and more
asks there:

| Runs at once on Windows | Asks first on Windows |
|---|---|
| The programs and options of the table above with a name as a word of its own (`vim %f`, `tar czf x.tgz %s`, `python tool.py %f`), also `notepad %f`, `type %f` and `certutil -hashfile %f SHA256` | A name given to any other program: `powershell -Command … %f`, `cmd /c … %f`, `start "" %f`, `call`, `copy`, a shell (`bash x.sh %f`) and a script by its path (`.\x.bat %f`), as a batch file puts a name into its lines as text |
| Commands joined by `&`, `&&` or `\|\|`; `\` in a path (`tar -xf %f -C C:\out`) | Any `^`, `'` or `;`, any `%` that is no placeholder (`%CD%`, the folder's name, or `%%`), and any pipe (`echo %f \| sort`), whose sides `cmd.exe` reads a second time |
| `%d`, which is `.` and so no name (`code %d`, `make -C %d`) | A name right after a `\` or next to a quote or another name (`D:\backup\%f`, `%f"x"`, `%f%f`), where the quotes around it may shift; a word that starts with `/` in a line with a name (`sort /r %f`); any pattern (`del *.tmp`); and any entry on a file whose name has a character that an older program may be given as a plain one, such as the wide quote `＂` as `"` |

**An entry trusts the folder it runs in, as running its command there by hand would.** The rules
above cover the names Coxswain puts in for `%f`, `%d` and `%s`. They cannot cover what the shell
or a program finds in the folder by itself:

- **Names the folder lists itself.** A pattern (`tar czf x.tgz *`, `rm *`), a substitution
  (`for f in $(ls)`) or a program that reads a listing (`ls | tar -T -`) gets the folder's names
  as the shell or that program sees them, and a file named `--checkpoint-action=exec=…` or
  `-rf` is then an option. Coxswain asks first for a placeholder written into such a pipe
  (above), but not for a line without one. Write `./*` for the folder's files (`tar czf x.tgz ./*`), put `--`
  before the names where the program takes it, and use `find . -print0 | xargs -0 …` in a
  script for a listing.
- **What the folder configures.** A tool run in the folder (`git`, `make`, an editor, a build
  tool) runs what the folder sets up: git runs the repository's hooks, its `core.fsmonitor` and
  its configured filters, `make` reads its makefile, an editor its modelines. An entry with a name
  for `git` or `make` asks first; one without (`git status`, `make test`) runs at once, as typing
  it in that folder would: it is your line, run where you are, and no name of the folder's goes
  in. Run such an entry only in folders you trust, as you would the tool by hand.

## Ready-made entries to copy

Paste any of these into `config.toml` (**F2**, **+**). Pick keys that are free in your menu.

```toml
[[user_menu]]
key = "z"
label = "Zip the marked files"
command = "zip -r marked.zip %s"
wait = true

[[user_menu]]
key = "o"
label = "Open the folder in VS Code"
command = "code %d"

[[user_menu]]
key = "a"
label = "tar.gz the folder"
command = "tar -czf ../\"$(basename \"$PWD\")\".tar.gz ."
wait = true

[[user_menu]]
key = "c"
label = "cargo test"
command = "cargo test"
wait = true
```

*tar.gz the folder* writes `<folder>.tar.gz` next to the folder, in its parent; it uses the
shell's `$PWD` and `$(…)`, so it is for the BSDs, illumos, Linux and macOS. On Windows, `tar` is there
too (Windows 10 and later): `command = "tar -czf ..\\folder.tar.gz ."`.

## What you see

- **The menu:** titled *Scripts* in the desktop app and *User menu* in the terminal app. Each row
  is the label with its key at the right; in the desktop app entries have a terminal icon, script
  files a script icon, *Open the scripts folder* a folder and *Add your own command…* a plus.
  [Script files](scripts.md) and *Open the scripts folder* have no key.
- **Running:** the same as a line typed on the [command line](command-line.md#what-you-see). In the
  terminal app the panels step aside, the terminal shows `folder> command` and its output, and
  with `wait = true` it ends with `-- press Enter --`. In the desktop app the status line says
  *Running git status… · Esc stops* (**Esc** or **Stop** ends it) and the preview pane then shows the output under the label and *Command output*.
  An entry without `wait` that prints nothing (*Open a terminal here*) shows no output.
- **Asked first:** an entry that may give a file's name to a program that reads it as code
  opens a dialog titled with its label, with *This entry may give a file’s name to a program
  that reads it as code…* and the exact command below it. **Enter** or **Run** (**y** in the
  terminal app) runs it, **Esc** or **Cancel** (**n**) leaves it. Every character of the
  command is shown: one that shows nothing of its own (a line break, an escape, a zero-width space)
  as `\u{…}`. In the terminal app the command is cut by width alone; in the desktop app it sits in a box that scrolls.
  Until all of it has been on screen (in the desktop app, the box scrolled to its end), **Enter**
  and **Run** run nothing and the status line says *Enter runs nothing yet: enlarge the window to
  see the whole command.* The desktop app runs the entry only if its command is still the one
  shown: if the folder changed meanwhile, it runs nothing.
- **Add your own command…:** the terminal app steps aside for the editor and comes back when it
  closes; the desktop app starts the editor in its own window.
- Afterwards both panels are read again.

## Settings and config.toml

The menu is edited in `config.toml`, reached with **F2**, **+**. The terminal *Open a terminal
here* opens is the one Settings item: **Settings → Behaviour → Programs → Terminal**, the key
`terminal` ([Choosing the terminal](#choosing-the-terminal)).

| Key | Type | Default | Means |
|---|---|---|---|
| `[[user_menu]]` `key` | text, one character | required (`""` for none) | The key that runs the entry inside the menu |
| `[[user_menu]]` `label` | text | required | What the menu shows |
| `[[user_menu]]` `command` | text | required | The shell command, with `%f` `%d` `%s` `%%` |
| `[[user_menu]]` `wait` | true/false | `false` | Terminal app: wait for **Enter** before the panels return. Desktop app: show the output even when there is none |
| `[[user_menu]]` `when` | `"file"` or `"git"` | none (always) | Offer the entry only on a file, or only in a git repository |
| `user_menu` left out | – | the entries above | No `[[user_menu]]` at all: the entries F2 comes with |
| `[keys]` `user_menu` | list of keys | `["F2"]` | The key that opens the menu |
| `terminal` | text | none (automatic) | The terminal *Open a terminal here* opens: a name (`"ghostty"`, `"wt"`) or a command, `{dir}` the folder |

The shell is `sh -c` on the BSDs, illumos, Linux, Termux and macOS, in both apps, whatever your
`$SHELL` is, and `cmd /S /C` on Windows: the names are quoted for `sh`, and fish, nushell, xonsh
or elvish read quotes otherwise, so a file name could end the quoting and run what follows it.
Only the line you type on the terminal app's [command line](command-line.md#the-shell) runs in
your `$SHELL`.
The same holds for **F3** and **F4** with a viewer or editor of your own, **Enter** on a program,
and a command of your own in `[git] tool`.

## In the terminal app

The same entries, the same keys and placeholders. Differences: the menu is titled *User menu*;
it lists the [script files](scripts.md) too, without icons; the command has the real
terminal, so `less`, `vim` and prompts work; and `wait = true` holds the output on screen until
you press **Enter**. The desktop app shows a command's output in the preview pane, and with
`wait = false` only when there is some. *Add your own command…* uses the terminal app's editor
there and the desktop app's `editor` (or the default application) here.

## Questions

#### Where did the git entries go?

*git log*, *git diff (file)* and *git blame (file)* used to be in F2. Git is built into both
apps now: **Ctrl+G** opens the history of the file or folder under the cursor as folders, one
per commit, with each commit's diff in the preview ([Git history as folders](../panels/git-history.md));
**Alt+B** lists the branches and **Alt+W** the worktrees ([Git branches](../panels/git-branches.md));
**Alt+C** shows the git config ([Git config](../panels/git-config.md));
the git line at the bottom of the panel shows the branch and what changed ([Git in the panels](../panels/git.md)).
*git status* stays, as `s`, inside a repository. To have the others back, add them yourself:
**F2**, **+**, then for example `command = "git log --oneline --graph --decorate -50"`.

#### My entries replaced the built-in ones. How do I keep both?

A `[[user_menu]]` in your config replaces the whole built-in list. **F2**, **+** on a config
without entries writes them into it, commented out: take the `#` off those you want. Or copy
them from `coxswain --dump-config`.

#### Why is *Open a terminal here* not in my menu?

It is left out when there is nothing to open: on the BSDs, illumos and Linux when no terminal
from the list above is installed and `$TERMINAL` names none, or when there is no desktop
(neither `$WAYLAND_DISPLAY` nor `$DISPLAY` is set: a text console, ssh); in Termux, which is the
terminal already. Choose yours under **Settings → Behaviour → Programs → Terminal**
(*Another command…* takes any command, `{dir}` the folder), or set `$TERMINAL`
(`export TERMINAL=footclient`).

#### How do I make Coxswain open Ghostty?

**Settings → Behaviour → Programs → Terminal**, then *Ghostty* from the list: it is there when
Ghostty is installed (on a Mac in `/Applications` or `~/Applications`, elsewhere on `PATH`). The
setting is saved at once; **F2**, **t** then opens Ghostty in the panel's folder
(`--working-directory=`), and *Open in your git tool* opens lazygit or tig in Ghostty too. In
`config.toml` it is `terminal = "ghostty"`. Any other terminal works the same way, or with
*Another command…* and a command of your own, `{dir}` being the folder.

#### I chose a terminal and Windows still opens another one.

A console program (PowerShell, cmd) opens in whatever Windows' *Default terminal application*
says (Settings → System → For developers → Terminal in Windows 11): with *Windows Terminal* there,
choosing `powershell` opens PowerShell in a Windows Terminal tab. Choose *Windows Console Host*
there for a console window of its own, or choose Alacritty or WezTerm in Coxswain, which open
their own windows.

#### Why does my terminal open in my home folder and not in the panel's folder?

A terminal that keeps one process running for all its windows (a `footclient` server, kitty
with `single-instance`, WezTerm with a GUI already open) starts each window in its own folder
unless it is told the folder. Coxswain tells the terminals it knows with their own flag (the
table above); for a command of your own put `{dir}` where your terminal takes the folder, as in
`footclient -D {dir}`.

#### Why does *SHA-256 of the file* not show?

It is offered only with the cursor on a file: not on a folder, not on `..`, and not inside an
archive or a history, where the file is not on disk. And only when the system has a SHA-256 tool
(table above).

#### Why do *git status* and my own entries come and go?

An entry with `when = "git"` shows only when the panel's folder is in a git repository (a
`.git` in it or a folder above), and one with `when = "file"` only with the cursor on a file.
Entries without `when` are always there.

#### I added an entry but F2 does not show it.

Save the file: the next **F2** reads `config.toml` again. If the menu stays the same, the file
does not parse (the terminal app says why when it starts); a commented `# [[user_menu]]` line
does nothing until the `#` is gone. And once you have one entry of your own, the built-in ones
are gone unless you list them too.

#### Why does %f give only the name?

The command runs in the panel's folder, where the name is enough. Use `%d/%f` for the full
path, or `%s`, which gives full paths of the marked files.

#### What does %s give when nothing is marked?

The name under the cursor, as `%f` does. With files marked it gives their full paths, whatever
the cursor is on.

#### Why does my entry say *Not run* on `..`?

It uses `%f` or `%s`, and `..` is no file to put there; an empty panel is the same, and `%s`
also needs a marked file or a file under the cursor. Before, the placeholder became nothing,
so `rm -rf %d/%f` removed the folder itself. Move the cursor onto a file, mark some, or use
`%d` for the folder.

#### What happens with a name that is not valid text?

On Linux, the BSDs and illumos a file name may hold bytes that are not UTF-8 (a file from an old
system or a broken archive). The panel shows such a byte as `�`, and another file may really be
called that. The program gets the name byte for byte, for `%f`, `%s`, `%d`, your scripts, the
editor and the viewer, so it works on the file under the cursor and never on the other one. In
the dialog that asks first, and in the line printed before a command runs, the byte is shown by its
number, `a\xffb`. The command line holds text only: **Ctrl+Enter** does not add such a name and
says so on the status line. The desktop app shows such a file and refuses
to run anything on it
([why](../panels/the-screen.md#the-desktop-app-shows-a-file-and-refuses-everything-i-do-with-it-why)):
use the terminal app there.

#### Should I put quotes around %f?

There is no need: Coxswain quotes each name itself. Double quotes are fine (`git commit -m
"Update %f"` keeps the name in that one word); single quotes are not: an entry with a
placeholder inside `'…'` asks first, and the program gets the text `"${COXSWAIN_0}"`, not the
name. Write `git diff -- %f`, not `git diff -- '%f'`.

<a id="why-does-my-entry-say-a-name-would-be-read-as-code"></a>

#### Why does my entry ask before it runs?

Coxswain could not tell that no name reaches a program that reads it as code: the line has
something it does not read in full (a `$`, `$(…)`, a loop, a comment), or a name goes to a
program that runs what it is given (`eval`, `sh -c`, `xargs`, `ssh`, a terminal's `-e`), into a
pipe to one (`| sh`), or to a program with an option Coxswain does not list for it (`vim -c`,
`emacs -nw`): an option may make the program run something with the name in it. A file named
`$(touch x)` could run `touch x` there. The dialog shows the exact command with the names in:
**Enter** runs it, **Esc** leaves it. To make an entry run at once, hand the name to a program
on the list as a plain argument (`vim %f`), or write a script and run it as `./script.sh %f`.
See the table under [Your own entries](#your-own-entries).

#### Is a pipe to `sh -c '…'` safe when the code in it is my own?

No. `echo %f | sh -c 'exec sh'` holds only your code, but that code reads the names from its
input and runs them. So a name written into a pipe to any shell asks first, whatever its code.

#### Why does it ask every time, and not only once?

The names are different each time, and a name is what could run. Each time the dialog shows the
command as it will run, so a strange name (`$(…)`, a `;`) is there to see before anything runs.

#### My entry uses fish (or zsh) syntax and fails.

Entries run in `sh`, whatever your `$SHELL` is: the names that `%f`, `%d` and `%s` put in are
quoted for `sh`, and another shell would read those quotes otherwise. Call your shell yourself
and pass the names as arguments: `command = "fish -c 'for f in $argv; echo $f; end' -- %s"`.
Such an entry asks before it runs, as Coxswain does not read fish's code.

#### Can an entry have an upper-case key?

Yes: `key = "T"` runs with **Shift+T** in both apps, and `t` stays free for another entry. Keys
typed with **Shift** on your keyboard, such as `+` on many layouts, run as typed.

#### Can two entries have the same key, or none?

With the same key, the first one runs. With an empty `key = ""`, the entry has no key and is
picked with the arrows and **Enter**.

#### Why does `git blame` show all at once in the desktop app?

The desktop app gives commands no terminal, so `less` has nothing to page on and passes the text
through; the preview pane shows it all and you scroll there. In the terminal app `less` pages it.

#### Can I run a command on the other panel's folder?

There is no placeholder for it. Swap the panels (**Ctrl+U**) or make the other panel active
(**Tab**) first, or use an absolute path in the command.

---
[← Previous: The command line and its output](command-line.md) · [Next: Scripts →](scripts.md)
