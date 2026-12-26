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
| `%f` | The name of the file under the cursor: the name only, since the command runs in its folder. A name that starts with `-` comes as `./-name` (`.\-name` on Windows), so the program does not take it for an option. Empty on `..` |
| `%d` | The panel's folder, as a full path; on Windows `.`, the same folder, as the command runs there |
| `%s` | The marked files as full paths, separated by spaces; when nothing is marked, the name under the cursor |
| `%%` | A single `%` |

Each is quoted for the shell when it needs it: `'it'\''s here.txt'` on the BSDs, illumos, Linux and macOS.
Names of only letters, digits and `-_./+,:@` stay as they are. On Windows a name that needs
quotes goes in as `"%COXSWAIN_0%"`, a variable that holds it: cmd.exe expands a `%PATH%` even
inside quotes, so a file named `%USERPROFILE%.txt` would otherwise become another name. The
terminal app shows the line with the names in. So names with spaces or quotes are safe, and
you need no quotes of your own around a placeholder.

A file name is passed as data: a program gets it as a name to open, never as code to run. It
is refused among a code-running program's options, or as the program such a program runs.

On the BSDs, illumos, Linux and macOS a name reaches the shell as a value it only expands:
`COXSWAIN_0='…'` is set at the start of the line, and `"${COXSWAIN_0}"` stands in the
placeholder's place (`${COXSWAIN_0}` inside your own `"…"`). A name that starts with `-`, `+`,
`!`, `(`, `)`, `@`, `|`, `\`, `&` or `~`, or holds a `:`, comes as `./name`, so no program reads it as an option, an
expression or a remote place (vim would run `+cmd`, find takes `!` as an operator, tar and scp
take `a:b` for another machine, 7-Zip takes `@list` for a list of names).

What this guards against: a file's name making an entry run something you did not write. An
entry that hands the file to an option that runs it (`make -f %f`, `fd -x %f`) runs that file,
as `./%f` does: that is your entry's choice, not the name's.

Coxswain then checks the whole line. A placeholder is accepted:

| Where | Example |
|---|---|
| An argument of a program that runs none of its arguments, whole, in a word or in `"…"`, after any of their options but not joined to one or after one that re-reads its value (ls, cp, mv, rm, cat, less, grep, tar, zip, vim, nvim, emacs, xdg-open, open, notify-send, the sha256 tools, test, cd, lp …) | `vim %d/%f`, `notify-send "Done: "%s`, `cd "%d/My Files"`, `cp -r %f x`, `wc -c %f`, `grep sh %f` |
| The folder a terminal opens in (`--working-directory`, `--workdir`, `--directory`, `--cwd`, `-cd`, `-D`), and the command it runs when that command passes these rules on its own | `foot --working-directory=%d`, `kitty --directory %d`, `xterm -e vim %f`, `foot vim %f` |
| A whole argument of any other program, also an option's value, but not joined to an option or after one that may take code | `mpv %f`, `ffmpeg -i %f out.mp4`, `pandoc -o out.pdf %f`, `nohup mpv "%f" &` |
| `git add`, `blame`, `commit`, `diff`, `log`, `mv`, `restore`, `rm`, `show`, `status`, and the message of `git commit -m` | `git diff -- %f`, `git commit -m "Update %f"` |
| After a script given to a shell or interpreter, with no option before the script | `python3 tool.py %f`, `sh script.sh %f`, `node x.js %f` |
| After a shell's `-c` with fixed code in `'…'` that quotes every variable (`"$1"`, `"$@"`; fish never splits them), holds no `$(…)`, `[[`, `((` or sh `for`, and whose commands pass these rules themselves, as its positional parameters | `sh -c 'vim "$1"' _ %f`, `fish -c 'for f in $argv; echo $f; end' -- %s` |
| The file itself, or a script run by its path, also behind `nohup`, `timeout`, `nice`, `sudo -u` | `./%f`, `~/bin/tool %f`, `timeout 30 %f` |
| `$EDITOR` / `$VISUAL` | `$EDITOR %f` |
| a program under your home folder, judged by its name | `$HOME/bin/python3 tool.py %f`, `~/bin/tool %f` |
| In a pipe, a `;`, `&&` or `\|\|` chain, a `( … )` or `{ …; }` group, or after a `$(…)` inside `"…"` that holds no `$` or backquote, when every command on the line is accepted | `ls %d \| sort`, `tar czf "b-$(date +%F).tgz" %s` |
| A variable's value before a command: FILE, FILES, FILENAME, NAME, DIR, FOLDER, TARGET, SRC, SOURCE, DEST, INPUT, OUTPUT, IN, OUT, WINEPREFIX, or one of your own with a lower-case letter | `FILE=%f ./x.sh` |

A placeholder is refused, and with it the whole line, when anything on the line is one of these:

| Refused | Why |
|---|---|
| perl, in any form, anywhere on the command (`firejail perl …` too) | its `-n`, `-p`, `-a`, `-F`, `<>` and `readline` open a name with an `open` that runs `cmd\|` |
| a shell or interpreter with an option before its script (`python3 -X dev x.py %f`), or a name in its code (`sh -c %f`, `python3 -c %f`) | the name would be code |
| `watch`, `ssh`, `su`, `xargs`, `parallel`, `at`, `batch`, `tmux`, `screen`, `script`, `flock`, `swaymsg`, `i3-msg`, `hyprctl`, `adb`, `mosh`, `autossh`, `watchexec`, `hyperfine`, `sg`, `sudo -s` or `-i`, `env -S`, `find -exec` or `-execdir`, and `nohup`, `timeout` or `nice` before one | they hand their words to a shell once more |
| `eval`, `source`, `.` | they run their words |
| a brace in the program word (`{perl,x.pl} %f`), a brace group's own `{` and `}` aside | bash, which is `/bin/sh` on some systems, expands it into another program |
| a program named by a variable or a pattern (`/bin/$X`, `python$V`, `/bin/s[h]`, `~/bin/$X`), `$EDITOR`, `$VISUAL` and a plain `$HOME/…`, `${HOME}/…` or `~/…` path aside | which program runs cannot be told |
| a name joined to an option (`mpv --script=%f`), or after an option that may take code (a short cluster with `c` or `e`, or a long one naming command, eval, exec, execute, expr, expression, script, run, init or rcfile: `foo -e %f`, `foo --run-script %f`), for a program Coxswain does not know | the option may run or load code |
| a name inside `'…'`, inside `$(…)`, `` `…` ``, `<(…)`, `>(…)`, a here-document or a here-string, after `\`, `((`, `[[` or `case` | the shell reads it again |
| a name after `let`, `declare`, `read`, `printf -v`, `test -v`, in a `printf` that converts numbers or in `test -eq` | bash works it out as a sum |
| a quoted text of several words holding a name, for a program that may run it (`watch "sh %f"`, `xterm -e "vim %f"`) | it is a command line |
| a name a terminal would run as its command, alone or in one quoted word (`xterm -e %f`, `xterm -e "vim %f"`, `terminator -x %f`) | xterm hands it to `sh -c` |
| also refused, though they may be safe: `ffmpeg -i %f %f.mp3` and `foo %f > %f.out` (a name with more in the word, for a program Coxswain does not know), `${EDITOR} %f`, `python3 -m tool %f`, `sh -c 'f=$1; …' _ %f`, `timeout 30 sh -c '…' _ %f` | Coxswain cannot tell; write a script of your own: `./script.sh %f` |
| a name after an option that re-reads its value: `--to-command`, `--use-compress-program`, `--pre`, `--compress-program`, `--pager`, `--rsh`, tar's `-I`, scp's `-S`, `-o ProxyCommand`, rsync's `-e`, or joined to `+` (`less +!%f`) | the value is split or handed to a shell |
| a shell's `-c` code with an unquoted `$1` (`sh -c 'vim $1' _ %f`) | sh splits the name into words |
| a `for` list or `set` taking a name when a variable on the line stands unquoted (`for f in %s; do tar tf $f; done`) | the variable splits the name; write `"$f"` |
| after a `for` list, `set` or a variable that took a name (`x=%f`), any `$…` on the line used where a name may not go: as the program (`for f in %s; do "$f"; done`), in code (`x=%f; sh -c "$x"`), into a pipe to a program that reads commands | Coxswain does not follow variables, so every one counts as a name |
| a name written into a pipe, by any command, also out of a group or a loop, to a program not known to run nothing (`echo ".import %f t" \| sqlite3 db`, `ls %d \| sh`, `basename %f \| xargs rm`); `ls %d \| sort`, `\| grep`, `\| head`, `\| wc` are fine | a line break in the name starts a command |
| a here-document or here-string on a line with a name; a file read with `<` into a program not known to run nothing on a line that writes a name with `>` (`echo %f > list; sh < list`) | the text is read as commands |
| any `$…` on a line with a name used where a name may not go (`cd %d; sh -c "$PWD"`, `read x <<< %f; $x`); `$EDITOR`, `$VISUAL` and a plain `$HOME/…` path as the program aside | Coxswain does not follow variables, so every one counts as a name |
| a name in a variable before `make` (`FILE=%f make`), and a program word holding `=` (`x+=/ls`) | make reads it as its own code; bash reads it as an assignment |
| a terminal's own option before the command it runs (`foot -T title vim %f`) | the option may take the next word, so what runs cannot be told |
| a name in a variable before a program that is not a plain data one (`LESSOPEN=%f`, also after `env`), and `%s` in any variable (`FILES=%s ./x.sh`) | the program reads the variable as code; several names split into commands |
| after a pipe on a line with a name, anything later on the line that may run what it reads (`echo %f \| (cd sub && sqlite3 x.db)`); a process substitution `>(…)` | the group or `if` after the pipe reads the name too |
| on a line that writes to a file (`> list`, `>&list`, `&>list`, `tee`, `-o`, `--output`, but not `>/dev/null`, `2>&1` or `>&-`), any command, before or after, the writing one too, that reads a file into a program that may run it (`echo %f > list; sh list`, `echo %f > list; sh list > out`); a command alone on its line is fine (`pandoc -o out.pdf %f`); `cat list`, `sort` and the like are fine | the file holds the name |
| on a line with a name: the current folder unquoted (`tar czf x.tgz $PWD`); any backquote; any `$(…)` outside `"…"` (`tar czf b-$(date +%F).tgz %s`), and one inside that holds `$` or a backquote; after `cd %d`, any unquoted variable | the entry runs in the panel's folder, so a substitution may print a name; write `tar czf "b-$(date +%F).tgz" %s` and `"$PWD"` |
| tar or bsdtar with any option outside those that only name data (`c x t r u f v z j J a p C T`, `--file`, `--directory`, `--exclude` and the like), also clustered in a first word without `-` (`tar xIf`) | many of tar's options run commands |
| a shell or re-reader anywhere on a command that also has an option running a command of its own (tar's `-I`, `-F`, `--to-command`, `--info-script`, `--new-volume-script`, `--checkpoint-action=exec=`, zip's `-TT`, `--unzip-command`, also abbreviated), and any name at all on such a command | that option runs it |
| a name after vim's `--remote…` options, or after kitty's own commands (`kitty +runpy`, `kitty @ launch`) | they run it as editor or kitty code |
| a name run as the program in any other form than alone, `./%f` or `%d/%f` (`""%f`, `x%f`), or behind a wrapper option Coxswain does not know (`sudo --bogus %f`) | which program runs cannot be told; alone it is given as `./name` |
| a name before a pipe into anything that names a shell (`… \| grep sh` too) | the text may be read as code |

The safe form for anything refused: write a script of your own and run it as `./script.sh %f`
(the name reaches it as `$1`), or hand the names to fixed code: `sh -c '…' _ %f`.

Such an entry stays in the menu but does not run: choosing it shows on the status line
*%f stands where a file’s name might not stay plain data, so this entry does not run…*, naming
the placeholder, where it may stand and the safe form. `%%` may stand anywhere
(`printf '%%s\n' %f`). A command for a terminal of your own (`{dir}`) and a git tool's command
(`%d`) follow the same placement rules; a terminal command that breaks them stays in F2 and says
why when chosen.

On Windows a placeholder must stand outside the command's own quotes (`notepad "%f"` does not
run: the status line says *%f is inside quotes in this command…*); `%d`, which is `.` there, may
stand in them.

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
  *Running git status…* and the preview pane then shows the output under the label and *Command output*.
  An entry without `wait` that prints nothing (*Open a terminal here*) shows no output.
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

#### Should I put quotes around %f?

You need none: Coxswain quotes each name itself. Double quotes are fine on the BSDs,
illumos, Linux and macOS (`git commit -m "Update %f"`, `vim "%f"`); single quotes are not
(`ls '%s'` is refused, the shell would not expand the name there). The name still goes in as
data. On Windows no quotes around `%f` or `%s` at all: there the status line says *%f is inside
quotes in this command…*.

#### My entry uses fish (or zsh) syntax and fails.

Entries run in `sh`, whatever your `$SHELL` is: the names that `%f`, `%d` and `%s` put in are
quoted for `sh`, and another shell would read those quotes otherwise. Call your shell yourself
and pass the names as arguments: `command = "fish -c 'for f in $argv; echo $f; end' -- %s"`.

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
