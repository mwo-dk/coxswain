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
| `%f` | The name of the file under the cursor: the name only, since the command runs in its folder. A name that starts with `-`, `+`, `!`, `(`, `)`, `@`, `|`, `\`, `&` or `~` comes as `./name` (`.\name` on Windows), so the program does not take it for an option; so does a name run as the program itself (`%f`, `timeout 30 %f`), so no program of that name on your PATH runs instead. On `..` the entry does not run |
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
quotes goes in as `"%COXSWAIN_0%"`, a variable that holds it: cmd.exe expands a `%PATH%` even
inside quotes, so a file named `%USERPROFILE%.txt` would otherwise become another name. The
terminal app shows the line with the names in. On the BSDs, illumos, Linux and macOS a name is
handed to the shell as a value it only expands (`COXSWAIN_0='…'` set at the start of the line,
`"${COXSWAIN_0}"` in its place), so names with spaces, quotes or `$(…)` in them stay one word.
Inside your own `"…"` Coxswain closes them before the name and opens them again after it, so the name stays part of that word (`git commit -m "Update %f"`).

**An entry hands the name to the program as one word, and a program that runs its arguments
will run it.** `python3 %f` runs the file; `vim %f` opens it. Where the shell, or a program
named on the line, would read the name as code, Coxswain does not run the entry. It stays in
the menu, and choosing it shows on the status line which placeholder stands there and the safe
form.

| Refused | Why | Write instead |
|---|---|---|
| A placeholder inside `'…'` (also bash's `$'…'`) or after `\` (`ls '%s'`) | the name would be part of your quoted text | `ls %s` |
| Inside `$(…)`, backquotes, `<(…)` or `>(…)` (`echo $(basename %f)`) | the shell reads the substitution as a line of its own | `basename %f`, or a script |
| Inside `${…}`, `$[…]`, `(( … ))` or `[[ … ]]`; on a command of `let`, `read`, `declare`, `typeset`, `local` or `readonly`, after `printf -v` or `test -v` (`[[ %f -eq 0 ]]`, `read %f`) | bash evaluates it as arithmetic, which can run a command | a script: `./script.sh %f` |
| On a line whose quotes or substitutions do not close, or with a comment or here-document inside `$(…)` | Coxswain cannot tell where the name stands | close them, or a script |
| In or after a here-document or here-string (`cat <<< %f`) | the text may go to a program that reads commands | `cat %f`, or a script |
| As the code of a shell wherever it stands on the command, its `-c` anywhere, also in a cluster (`sh -c "vim %f"`, `bash -xc "%f"`, `bash -O x -c "%f"`, `strace -f sh -c "%f"`), unless a script comes first with, for python and the POSIX shells only, options before it that take no value (`python3 tool.py -c %f` gives tool.py the `-c`); fixed code in `'…'` after every code option is fine, of `eval` or of an interpreter (`perl -e`, `python3 -c`, `node -e`, `ruby -e`, `php -r`, an awk or sed script without `-f`); for PowerShell and php, any option before the name but a few known to be harmless (`-NoProfile`, `-NoLogo`, `-NonInteractive`, `-File`; php's options without a value and `-f`); a long option of env, sudo, doas, flock or script that Coxswain does not know; a shortened long option counts as the option it starts (`sudo --sh`, `env --split`); a program's name counts in any case and with `.exe`, `.cmd`, `.bat` or `.com` (`PowerShell.exe`) | the name would be read as code | `sh -c 'vim "$1"' _ %f` |
| Anywhere on a command of `xargs`, `watch`, `ssh`, `su`, `runuser`, `chroot`, `systemd-run`, `busybox`, `trap`, `alias`, `sudo -s` or `-i`, `find -exec` or `-execdir`, `env -S`, `flock -c`, `script -c`, `at`, `batch` or `parallel`, wherever it stands on the command (`strace -o x xargs vim %f`) | they run what they are given through a shell or as a command line of their own | a script: `./script.sh %f` |
| `xargs`, `at`, `sed`, `awk`, `tmux`, `screen`, `sg`, `export` and the other names above even as text (`grep at %f`, `grep sed %f`) | every word counts as a possible program, so nothing in front of one hides it | `grep '[a]t' %f`, `grep '[s]ed' %f` |
| On a command whose program is named by a variable, a substitution or a pattern (`$X %f`, `/bin/s* %f`) | which program runs cannot be told | the program's own name |
| A terminal's one word after `-e` (`xterm -e %f`, `xterm -e "vim %f"`) | the terminal hands that word to a shell | `xterm -e vim %f` |
| Written into a pipe to a program that reads what comes in as code, or as names that may be options: a shell or an interpreter with no script of its own (`echo %f \| sh`, `echo %f \| python3`), `xargs`, `sqlite3`, `psql`, `mysql`, `m4`, `bc`, `ed`, `tar -T` or `--files-from` (`ls %d \| tar -T - -cf x.tar`), Vim reading commands (`vim -es`), a script read from the pipe (`awk -f -`, `sed -f /dev/stdin`, `make -f -`), `ftp`, `crontab -`, `irb`, `gnuplot` and other programs that take commands, a program named by a variable (`\| $SHELL`), a process substitution (`tee >(sh)`, `> >(sh)`), or a loop or group after the pipe (`echo %f \| while read f; do …`); every command of the pipe before that program counts, and every name before it on the line when a group, `if` or loop writes into the pipe (`{ echo %f; } \| sh`). A shell or interpreter counts as having a script of its own only when every option before it is one Coxswain knows (`bash -x script.sh`, `python3 -W ignore tool.py`, not `julia -t 4` or `python3 -i`); a wrapper before the program with an option Coxswain does not know (`sudo -X grep sh`), `sudo -s`, `.` or `source` (also behind `command -p`) count as reading the pipe too | the program reads the name, or a name in the folder, as code or as an option (a file named `--to-command=…` makes tar run it) | `tar -cf x.tar %s`, `find %d -print0 \| xargs -0 …` in a script, or `\| sh script.sh` |
| The value of an option that runs it or reads it as code: `man -P`, `rg --pre` and `--hostname-bin`, `sort --compress-program`, tar's `-I`, `-F`, `--to-command`, `--use-compress-program`, `--info-script`, `--new-volume-script`, `--rsh-command`, `--rmt-command` and `--checkpoint-action` (also `-I` or `-F` in a cluster, `tar xIf`), sed's `--expression` shortened (`--expr`), `zip -TT`, `bat --pager`, `scp -S` and `-o`, `rsync -e`, `--rsh` and `--rsync-path`, `git -c`, `-x`, `--exec` and `--extcmd`, `entr -s`, `nix-shell --run`, `psql -c`, `mysql -e`, `sqlite3 -cmd`, `R -e`, `julia -e`, `gdb -ex`, `gnuplot -e`, `dc -e`, `git -O` (`--open-files-in-pager`), emacsclient's `-a`; Vim's `-c`, `--cmd`, `--remote-send`, `--remote-expr` and a `+command` (`vim "+e %f"`, also `less +…`); Emacs's `--eval`, `--execute`, `--funcall` and `-f`, emacsclient's `-e` and then every word, before it too; a long option counts shortened too (`emacs --eva %f`, `man --pag %f`), but Vim's only whole (`vim --remote %f` opens the file) | the program runs the name or reads it as code | the name as a plain argument: `vim %f`, `emacs %f`, `vim +10 %f` |
| In sqlite3's SQL after the database (`sqlite3 x.db %f`), after `python3 -m timeit`, and on a `make` command but after `-f`, `-C` or `-I` (`make %f`, `make FILE=%f`) | sqlite3 and timeit run it; make hands its targets and variables to the shell in its rules | `sqlite3 %f`, `make -f %f`, `make -C %d` |
| In a variable: set before a command or on its own (`FILE=%f make`, `x=%f; sh -c "$x"`, `x+=%f`, `LESSOPEN=%f less x`), with `env NAME=%f`, or with `export`; a loop's variable or `set --` that took names, used unquoted (`for f in %s; do tar xf $f; done`), where a placeholder would be refused (`eval "$f"`, `sh -c "echo $f"`), in a form other than `"$f"`, `"${f}"`, `"${#f}"` and `"${f%…}"`, `#`, `/`, `^`, `,` (`"${f:-x}"`, `"${!f}"`), passed on to another loop or `set --`, or on a line with a substitution, a here-document or here-string, a process substitution, arithmetic, `[[`, `test`, `printf`, `read`, `declare` and other builtins that take a variable's name, or `for g; do` (`for f in %s; do x "$(basename "$f")"; done` is refused; `"${f##*/}"` gives the same) | the shell or the program reads the variable again where it is used | the name as an argument: `./script.sh %f` |
| Anywhere on a command of `tmux`, `screen`, `sg` or `gxargs`, and `gfind -exec` | they run what they are given through a shell | a script: `./script.sh %f` |

`. %f` and `source %f` read the file into the line's own shell, as you asked; the name comes as
`./name`, so no file of that name on your PATH is read instead.

Fixed code after `sh -c '…'`, with the names after it, is fine: `sh -c 'vim "$1"' _ %f` hands
the name to the code as `$1`. The safe form for anything else is a script of your own, run as
`./script.sh %f`. `%%` may stand anywhere (`printf '%%s\n' %f`). On Windows an entry with a
placeholder inside its own `"…"` does not run (cmd.exe would expand a `%PATH%` in the name
there), except `%d`, which is `.`.

**An entry trusts the folder it runs in, as running its command there by hand would.** The rules
above cover the names Coxswain puts in for `%f`, `%d` and `%s`. They cannot cover what the shell
or a program finds in the folder by itself:

- **Names the folder lists itself.** A pattern (`tar czf x.tgz *`, `rm *`), a substitution
  (`for f in $(ls)`) or a program that reads a listing (`ls | tar -T -`) gets the folder's names
  as the shell or that program sees them, and a file named `--checkpoint-action=exec=…` or
  `-rf` is then an option. Coxswain refuses a placeholder written into such a pipe (above), but
  not a line without one. Write `./*` for the folder's files (`tar czf x.tgz ./*`), put `--`
  before the names where the program takes it, and use `find . -print0 | xargs -0 …` in a
  script for a listing.
- **What the folder configures.** A tool run in the folder (`git -C %d …`, `make`, an editor, a
  build tool) runs what the folder sets up: git runs the repository's hooks and its configured
  filters, `make` reads its makefile, an editor its modelines. No file name is involved, and no
  rule can tell. Run such an entry only in folders you trust, as you would the tool by hand.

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

#### Should I put quotes around %f?

There is no need: Coxswain quotes each name itself. Double quotes are fine (`git commit -m
"Update %f"` keeps the name in that one word); single quotes are not, and an entry with a
placeholder inside `'…'` does not run: the status line says *%f stands where a file’s name would
be read as code*, with the safe form. Write `git diff -- %f`, not `git diff -- '%f'`.

#### Why does my entry say a name would be read as code?

The placeholder stands where the shell, or a program the entry names, would run the name: inside
`'…'`, `$(…)` or a here-document, as code for `sh -c`, `eval` or an interpreter, on a command
of `xargs`, `watch`, `ssh`, `su`, `sudo -s`, `find -exec`, `env -S`, `at`, `batch`, `parallel`,
`tmux` or a terminal's `-e`, in a pipe to `sh` or `tar -T`, as the value of an option that runs
it (`man -P`, `vim -c`, `emacs --eval`), or in a variable (`FILE=%f make`). A file named `$(touch x)` would run `touch x` there. Hand the name to the program
as an argument (`vim %f`), to fixed code as `sh -c 'vim "$1"' _ %f`, or write a script and run it
as `./script.sh %f`. See the table under [Your own entries](#your-own-entries).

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
