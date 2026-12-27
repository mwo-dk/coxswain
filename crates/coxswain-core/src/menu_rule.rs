//! Whether a user-menu entry runs at once, or asks first with the exact command (#1871).
//!
//! Safe by construction, in two parts, neither of which depends on following every trick of
//! the shell:
//!
//! 1. A file's name never becomes text of the command. `UserCommand::expand` puts each name in
//!    a shell variable, set by the line in single quotes, and the template reads it as
//!    `"${COXSWAIN_n}"`: the shell expands that as data, never as code, whatever the name holds.
//! 2. A name can still reach a program that reads it as code, through the user's own command
//!    (`eval %f`, `echo %f | sh`, `sh -c "vim %f"`). An entry runs at once only when `at_once`
//!    shows that none does, on a grammar kept small on purpose: simple commands joined by `|`,
//!    `&&`, `||`, `;` and `&`; words of plain characters, `'…'`, and `"…"` with no `$`, backquote
//!    or `\` inside; redirections to a word. A name reaches a program only as one of its words
//!    or through a pipe. Anything outside that grammar (a `$`, a substitution, a loop, a
//!    function, a here-document, a group, a comment) asks, and so does a name given to a
//!    program that is not on the short list of those known to take names as files or data,
//!    written into a pipe to one not known to take its input as data, or written into a file
//!    that a later command may read. Unknown means ask: a gap in a list asks, it never runs.
//!
//! What runs before a name is the user's own text and is trusted as such: it cannot see the
//! name. What runs beside one can, so a line with a name asks when something runs in the
//! background before its end (`&`), and every stage of a pipeline in front of a name must read
//! no file or take its input as data. A program that starts one of its own and returns
//! (`setsid`, a daemon) is the user's choice of program, outside what this reads.

/// One word of a command: its text without quotes, placeholders as `%f`, `%s`, `%d`.
#[derive(Default)]
struct Word {
    text: String,
    /// Holds a placeholder.
    held: bool,
    /// Has `*`, `?` or `[` outside quotes: the shell makes names of the folder of it.
    glob: bool,
}

struct Command {
    words: Vec<Word>,
    /// Its output goes into the next command (`|`).
    piped: bool,
    /// Runs in the background (`&`), beside what follows.
    background: bool,
    /// Reads a file named by a placeholder (`< %f`).
    name_in: bool,
    /// Writes a file named by a placeholder (`> %f`).
    name_out: bool,
}

/// The commands of `line`, or none when it is outside the grammar.
fn lex(line: &str) -> Option<Vec<Command>> {
    let chars: Vec<char> = line.chars().collect();
    let mut commands = vec![];
    let mut words: Vec<Word> = vec![];
    let mut word = Word::default();
    let (mut started, mut target, mut quoted) = (false, false, false);
    // The redirection being read is `<`; a placeholder named a file read or written.
    let (mut target_in, mut name_in, mut name_out) = (false, false, false);
    // How the last command ended: `;` or `&` may end the line, `|`, `&&` and `||` may not.
    let mut open = false;
    let mut k = 0;
    // A placeholder at `k` (`%f`, `%s`, `%d`), or `%%`.
    let placeholder = |k: usize| chars.get(k) == Some(&'%') && matches!(chars.get(k + 1), Some('f' | 's' | 'd'));
    macro_rules! end_word {
        () => {
            if started {
                let w = std::mem::take(&mut word);
                if std::mem::take(&mut target) {
                    // A redirection's target is no word of the command.
                    if w.held {
                        if target_in {
                            name_in = true;
                        } else {
                            name_out = true;
                        }
                    }
                } else {
                    words.push(w);
                }
            }
            started = false;
            quoted = false;
        };
    }
    macro_rules! end_command {
        ($piped:expr, $open:expr, $background:expr) => {
            end_word!();
            if target || words.is_empty() {
                return None;
            }
            commands.push(Command { words: std::mem::take(&mut words), piped: $piped, background: $background, name_in: std::mem::take(&mut name_in), name_out: std::mem::take(&mut name_out) });
            open = $open;
        };
    }
    while k < chars.len() {
        let c = chars[k];
        let next = chars.get(k + 1).copied();
        match c {
            ' ' | '\t' => {
                end_word!();
            }
            '\'' => {
                started = true;
                quoted = true;
                k += 1;
                loop {
                    match chars.get(k) {
                        None => return None,
                        Some('\'') => break,
                        // A name inside '…' would go in as the text `"${COXSWAIN_n}"`.
                        _ if placeholder(k) => return None,
                        Some('%') if chars.get(k + 1) == Some(&'%') => {
                            word.text.push('%');
                            k += 1;
                        }
                        Some(&c) => word.text.push(c),
                    }
                    k += 1;
                }
            }
            '"' => {
                started = true;
                quoted = true;
                k += 1;
                loop {
                    match chars.get(k) {
                        None | Some('$' | '`' | '\\') => return None,
                        Some('"') => break,
                        _ if placeholder(k) => {
                            word.held = true;
                            word.text.push('%');
                            word.text.push(chars[k + 1]);
                            k += 1;
                        }
                        Some('%') if chars.get(k + 1) == Some(&'%') => {
                            word.text.push('%');
                            k += 1;
                        }
                        Some(&c) if c.is_control() => return None,
                        Some(&c) => word.text.push(c),
                    }
                    k += 1;
                }
            }
            '%' if placeholder(k) => {
                started = true;
                word.held = true;
                word.text.push('%');
                word.text.push(chars[k + 1]);
                k += 1;
            }
            '%' if next == Some('%') => {
                started = true;
                word.text.push('%');
                k += 1;
            }
            '|' => {
                match next {
                    Some('|') => {
                        k += 1;
                        end_command!(false, true, false);
                    }
                    Some('&') => return None,
                    _ => {
                        end_command!(true, true, false);
                    }
                }
            }
            '&' => match next {
                Some('&') => {
                    k += 1;
                    end_command!(false, true, false);
                }
                Some('>') => return None,
                // In the background.
                _ => {
                    end_command!(false, false, true);
                }
            },
            ';' => {
                if next == Some(';') {
                    return None;
                }
                end_command!(false, false, false);
            }
            '>' | '<' => {
                // A file descriptor before it (`2>`) is part of the operator.
                if started && !quoted && !word.held && !word.text.is_empty() && word.text.chars().all(|c| c.is_ascii_digit()) {
                    word = Word::default();
                    started = false;
                } else {
                    end_word!();
                }
                if target {
                    return None;
                }
                if c == '<' {
                    if matches!(next, Some('<' | '(' | '>' | '&')) {
                        return None;
                    }
                } else {
                    match next {
                        Some('(') => return None,
                        Some('>' | '|') => k += 1,
                        Some('&') => {
                            // `>&2`, `2>&1`, `>&-`: to a descriptor, no target.
                            k += 2;
                            let from = k;
                            while chars.get(k).is_some_and(|c| c.is_ascii_digit() || *c == '-') {
                                k += 1;
                            }
                            if k == from || chars.get(k).is_some_and(|c| !matches!(c, ' ' | '\t' | ';' | '|' | '&')) {
                                return None;
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
                target = true;
                target_in = c == '<';
            }
            '$' | '`' | '\\' | '(' | ')' | '{' | '}' | '#' => return None,
            _ if c.is_control() => return None,
            '*' | '?' | '[' => {
                started = true;
                word.glob = true;
                word.text.push(c);
            }
            _ => {
                started = true;
                word.text.push(c);
            }
        }
        k += 1;
    }
    end_word!();
    if target {
        return None;
    }
    if words.is_empty() {
        // Only after `;` or `&`, or an empty line.
        if open {
            return None;
        }
    } else {
        commands.push(Command { words, piped: false, background: false, name_in, name_out });
    }
    Some(commands)
}

/// Whether the entry `line` runs at once: no name reaches a program that may read it as code
/// or as an option of its own (see the module's documentation). `false` asks first.
pub fn at_once(line: &str) -> bool {
    let Some(commands) = lex(line) else { return false };
    let holds = |c: &Command| c.name_in || c.name_out || c.words.iter().any(|w| w.held);
    // A pattern makes names of the folder's files, and a name that starts with `-` or `+` is
    // read as an option (`tar cf x.tar *` with a file `--checkpoint-action=exec=…`): only a
    // pattern that starts with a path runs at once (`./*`, `/tmp/*.log`, `~/notes/*`), and
    // never one in a word with a placeholder (`sort *%f`).
    if commands.iter().any(|c| c.words.iter().any(|w| w.glob && (w.held || !(w.text.starts_with("./") || w.text.starts_with('/') || w.text.starts_with("~/"))))) {
        return false;
    }
    // Something in the background runs beside the commands after it (`sh x & echo %f > x`):
    // what it reads cannot be put in order with them.
    if commands.iter().any(holds) && commands.iter().rev().skip(1).any(|c| c.background) {
        return false;
    }
    // The stages of a pipeline run at once (`tail -f x | sh | echo %f > x`): in one with a
    // name, every stage in front of it reads no file or takes its input as data.
    let mut start = 0;
    for (j, c) in commands.iter().enumerate() {
        if c.piped {
            continue;
        }
        let pipeline = &commands[start..=j];
        start = j + 1;
        if let Some(first) = pipeline.iter().position(holds) {
            if !pipeline[..first].iter().all(|c| after(&c.words) || reads_data(&c.words)) {
                return false;
            }
        }
    }
    // A name goes into this command's input, through a pipe.
    let mut fed = false;
    // An earlier command had a name, in this pipeline or an earlier one.
    let mut named = false;
    for c in &commands {
        let held = c.words.iter().any(|w| w.held);
        if held && !takes_names(&c.words) {
            return false;
        }
        // A file named by a placeholder read as input (`sh < %f`) is taken like a name.
        let fed_here = fed || c.name_in;
        if fed_here && !reads_data(&c.words) {
            return false;
        }
        // After a name, any program might read a file it was written into (`echo %f > x; sh x`,
        // `sort -o x %f; sh x`, `echo %f | tee x | sh x`): only those that read no file follow,
        // or one that takes what comes in through the pipe as data (`reads_data`).
        if named && !fed_here && !after(&c.words) {
            return false;
        }
        named |= held || fed_here || c.name_out;
        fed = c.piped && (fed_here || held);
    }
    true
}

/// Whether the program of `words` is one that reads no file (`AFTER`).
fn after(words: &[Word]) -> bool {
    program_at(words).is_some_and(|p| AFTER.contains(&base(&words[p].text).as_str()))
}

/// Programs that may follow a command with a name: they read no file.
const AFTER: &[&str] = &["echo", "printf", "true", "false", "notify-send", "sleep"];

/// `line` (a command as `Line::shown` gives it) for the dialog that asks first: every character
/// that shows nothing of its own (`crate::invisible`: a line break, an escape sequence, U+202E,
/// a zero-width space, a tag) shown as `\u{…}`, so nothing in a name can hide a part of the
/// command.
pub fn visible(line: &str) -> String {
    line.chars().map(|c| if crate::invisible(c) { format!("\\u{{{:x}}}", c as u32) } else { c.to_string() }).collect()
}

/// Words that make a command of their own: no name goes to a program after them.
const KEYWORDS: &[&str] = &["if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "select", "function", "in", "!", "[[", "]]", "{", "}", "coproc"];

/// Builtins that run, or take as a variable's name, what they are given (`eval`, `read`,
/// `printf -v`, `test -v`).
const BUILTINS: &[&str] = &[
    "eval", "exec", "command", "builtin", "trap", "alias", "unalias", "set", "export", "readonly", "declare", "typeset", "local", "let", "read", "unset", "getopts", "mapfile", "readarray",
    "source", ".", "enable", "fc", "bind", "complete", "compgen", "hash", "type", "shift", "test", "[", "history", "ulimit", "kill", "wait", "jobs", "fg", "bg", "disown", "caller", "return",
    "exit", "break", "continue", "times", "umask", "shopt", "suspend", "logout", "dirs", "pushd", "popd",
];

/// Programs that read what they are given as a command line of their own, or run it through a
/// shell.
const REREADERS: &[&str] = &[
    "xargs", "gxargs", "watch", "ssh", "su", "sg", "at", "batch", "parallel", "busybox", "runuser", "chroot", "systemd-run", "tmux", "screen", "script", "nix-shell", "entr", "expect",
];

/// Interpreters: a name goes to one only after a script of the user's (`python3 tool.py %f`).
const INTERPRETERS: &[&str] = &[
    "perl", "python", "pypy", "ruby", "node", "nodejs", "bun", "deno", "php", "lua", "luajit", "tclsh", "wish", "osascript", "pwsh", "powershell", "rscript", "r", "julia", "guile", "nu",
    "elvish", "xonsh", "irb",
];
const POSIX_SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "mksh", "oksh", "pdksh", "yash", "ash"];
const OTHER_SHELLS: &[&str] = &["fish", "csh", "tcsh"];

/// Programs that read what they are given, or what comes in, as commands.
const COMMAND_READERS: &[&str] = &[
    "sqlite", "sqlite3", "m4", "bc", "dc", "psql", "mysql", "mariadb", "ed", "ex", "gdb", "ftp", "lftp", "sftp", "crontab", "gnuplot", "octave", "ghci", "mail", "mailx",
];

/// Terminals: what follows their `-e` (or the like) runs.
const TERMINALS: &[&str] = &[
    "xterm", "uxterm", "rxvt", "urxvt", "gnome-terminal", "mate-terminal", "xfce4-terminal", "lxterminal", "terminator", "x-terminal-emulator", "konsole", "alacritty", "kitty",
    "foot", "footclient", "wezterm", "st", "tilix", "sakura", "qterminal", "terminology", "ghostty", "cool-retro-term", "ptyxis", "kgx",
];

/// Programs that take what comes in through a pipe as data alone.
const PIPE_DATA: &[&str] = &[
    "grep", "egrep", "fgrep", "rg", "ag", "sort", "uniq", "head", "tail", "wc", "cut", "tr", "cat", "tac", "less", "more", "most", "column", "nl", "fold", "fmt", "rev", "tee", "od",
    "hexdump", "xxd", "base64", "sha256sum", "sha1sum", "md5sum", "b2sum", "cksum", "shasum", "jq", "fzf", "wl-copy", "xclip", "xsel", "pbcopy", "lp", "lpr", "awk", "gawk", "mawk",
    "nawk", "gzip", "xz", "bzip2", "zstd", "iconv", "paste", "comm", "join", "expand", "unexpand", "strings", "bat", "batcat", "highlight", "cpio",
];

/// Programs that take their words as data: a shell's name among them is a pattern or a file
/// (`grep sh %f`), not a program they run.
const DATA_WORDS: &[&str] = &[
    "ls", "echo", "printf", "cp", "mv", "rm", "mkdir", "rmdir", "touch", "ln", "chmod", "chown", "chgrp", "stat", "file", "du", "df", "realpath", "readlink", "basename", "dirname",
    "diff", "cmp", "sha256", "digest", "xdg-open", "gio", "cd", "true", "false", "notify-send",
];

/// Programs that open the files they are given, and run nothing a name says: editors, viewers,
/// players, archivers (their options that run something are in `VALUE_RUNS`).
const OPENERS: &[&str] = &[
    "vim", "nvim", "vi", "gvim", "view", "vimdiff", "nano", "micro", "kak", "hx", "helix", "emacs", "emacsclient", "code", "codium", "subl", "gedit", "gnome-text-editor", "kate",
    "kwrite", "mousepad", "xed", "pluma", "geany", "mpv", "vlc", "mplayer", "feh", "sxiv", "nsxiv", "imv", "eog", "evince", "okular", "zathura", "mupdf", "gimp", "inkscape", "krita",
    "xdg-open", "open", "gio", "zip", "unzip", "7z", "7za", "gunzip", "unxz", "unzstd", "man", "scid", "tar", "gtar", "bsdtar",
];

/// What reads the pipe when named as a file.
const STDIN_FILES: &[&str] = &["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"];

/// Options whose value a program runs through a shell, reads as code or runs as a program
/// (`man -P`, `vim -c`, `emacs --eval`, `rg --pre`). A long option counts shortened too
/// (`--eva`), and with its value joined (`--eval=…`, `-P…`).
const VALUE_RUNS: &[(&[&str], &[&str])] = &[
    (&["man"], &["-P", "--pager", "-H", "--html"]),
    (&["rg"], &["--pre", "--hostname-bin"]),
    (&["sort", "gsort"], &["--compress-program"]),
    (&["cpio"], &["--rsh-command", "--rmt-command", "-F", "--file", "-I", "-O"]),
    (&["tar", "gtar", "bsdtar"], &["-I", "-F", "-T", "--files-from", "--use-compress-program", "--to-command", "--info-script", "--new-volume-script", "--rsh-command", "--rmt-command", "--checkpoint-action"]),
    (&["zip"], &["-TT", "--unzip-command"]),
    (&["bat", "batcat"], &["--pager"]),
    (&["less", "more", "most"], &["--lesskey-src", "--lesskey-file"]),
    (&["scp"], &["-S", "-o", "-F"]),
    (&["rsync"], &["-e", "--rsh", "--rsync-path"]),
    (&["fzf"], &["--preview", "--bind", "--with-shell"]),
    (&["vim", "nvim", "vi", "gvim", "view", "vimdiff", "nvi", "rvim", "gview"], &["-c", "--cmd", "-S", "-s", "-l", "-w", "-W", "--remote-send", "--remote-expr", "-u", "-U", "-i", "--startuptime"]),
    (&["emacs", "xemacs"], &["--eval", "--execute", "-eval", "-execute", "--funcall", "-funcall", "-f", "-l", "--load", "-load", "--script", "-script", "-x", "--init-directory", "-u", "--user"]),
    (&["emacsclient"], &["-e", "--eval", "-a", "--alternate-editor"]),
];

/// The options of a wrapper that runs the command after it: those that take nothing, those
/// that take a value, and how many plain words stand before its command (timeout's duration,
/// flock's lock).
struct Wrapper {
    flags: &'static [&'static str],
    values: &'static [&'static str],
    words: usize,
}

fn wrapper(name: &str) -> Option<Wrapper> {
    let w = |flags, values, words| Wrapper { flags, values, words };
    Some(match name {
        "sudo" => w(
            &["-E", "-H", "-n", "-S", "-k", "-b", "-P", "--preserve-env", "--set-home", "--non-interactive", "--stdin", "--background", "--preserve-groups"],
            &["-u", "-g", "--user", "--group"],
            0,
        ),
        "doas" => w(&["-n"], &["-u"], 0),
        "nice" => w(&[], &["-n", "--adjustment"], 0),
        "nohup" => w(&[], &[], 0),
        "time" => w(&["-p"], &[], 0),
        "setsid" => w(&["-f", "-w", "-c", "--fork", "--wait", "--ctty"], &[], 0),
        "env" => w(&["-i", "--ignore-environment", "-0", "--null"], &["-u", "--unset"], 0),
        "timeout" => w(&["--preserve-status", "--foreground", "-v", "--verbose"], &["-s", "-k", "--signal", "--kill-after"], 1),
        "flock" => w(
            &["-s", "-x", "-n", "-o", "-u", "--shared", "--exclusive", "--nonblock", "--nb", "--close", "--unlock", "--no-fork", "--verbose"],
            &["-w", "-E", "--timeout", "--wait", "--conflict-exit-code"],
            1,
        ),
        "stdbuf" => w(&[], &["-i", "-o", "-e", "--input", "--output", "--error"], 0),
        "ionice" => w(&["-t"], &["-c", "-n", "--class", "--classdata"], 0),
        "strace" | "ltrace" => w(&["-f", "-q"], &["-o"], 0),
        "exec" => w(&["-c", "-l"], &["-a"], 0),
        _ => return None,
    })
}

/// A program's name as the lists know it: its last part, in lower case, without `.exe`.
fn base(t: &str) -> String {
    t.rsplit('/').next().unwrap_or(t).to_string()
}

/// The name without a version and in lower case (`python3.12`, `Python3`; `m4` stays: a name
/// in a list wins), to know a program that may run code by any name it goes by.
fn kind(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let lower = lower.strip_suffix(".exe").unwrap_or(&lower);
    lower.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-').to_string()
}

/// Whether `name` is in `list` by its exact name: a list of programs that run at once matches
/// only those (`vim1` or `Sort` is no program known).
fn listed(list: &[&str], name: &str) -> bool {
    list.contains(&name)
}

/// Whether `name` is in `list` exactly, or with a version after it (`python3`, `python3.12`).
fn versioned(list: &[&str], name: &str) -> bool {
    list.iter().any(|l| name.strip_prefix(l).is_some_and(|v| v.is_empty() || (v.starts_with(|c: char| c.is_ascii_digit()) && v.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())))))
}

/// Whether `name` is in `list` by any name it may go by (`kind`): a list of programs that may
/// run code, so that each of them asks.
fn known(list: &[&str], name: &str) -> bool {
    list.contains(&name) || list.contains(&name.to_ascii_lowercase().as_str()) || list.contains(&kind(name).as_str())
}

/// Whether `t` sets a shell variable (`X=…`).
fn assignment(t: &str) -> bool {
    t.split_once('=').map(|(n, _)| n.strip_suffix('+').unwrap_or(n)).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.starts_with(|c: char| c.is_ascii_digit()))
}

/// Where the program of `words` stands, behind the wrappers known (`nice -n 5 vim`); none when
/// it cannot be told for sure: an assignment, a keyword, a name or a pattern as the program, a
/// wrapper's option not known, a name among a wrapper's own words.
fn program_at(words: &[Word]) -> Option<usize> {
    let mut i = 0;
    loop {
        let w = words.get(i)?;
        if w.held || w.glob || assignment(&w.text) || KEYWORDS.contains(&w.text.as_str()) {
            return None;
        }
        let name = base(&w.text);
        // (`flock l -c …`: an option after a wrapper's own words is no program.)
        if w.text.starts_with('-') {
            return None;
        }
        let Some(spec) = wrapper(&name) else { return Some(i) };
        i += 1;
        loop {
            let o = words.get(i)?;
            let t = o.text.as_str();
            if o.held || o.glob {
                return None;
            }
            if t == "--" {
                i += 1;
                break;
            }
            if name == "env" && assignment(t) {
                i += 1;
                continue;
            }
            if !t.starts_with('-') || t == "-" {
                break;
            }
            let joined = spec.values.iter().any(|v| if v.starts_with("--") { t.strip_prefix(v).is_some_and(|r| r.starts_with('=')) } else { t.len() > v.len() && t.starts_with(v) });
            let flag = spec.flags.contains(&t) || spec.flags.iter().any(|f| f.starts_with("--") && t.strip_prefix(f).is_some_and(|r| r.starts_with('=')));
            if spec.values.contains(&t) {
                if words.get(i + 1).is_none_or(|v| v.held || v.glob) {
                    return None;
                }
                i += 2;
            } else if joined || flag {
                i += 1;
            } else {
                return None;
            }
        }
        for _ in 0..spec.words {
            if words.get(i).is_none_or(|w| w.held || w.glob) {
                return None;
            }
            i += 1;
        }
    }
}

/// Whether a command with names among its words gives them only to programs that take them
/// as data, or as a file (`vim %f`, `python3 tool.py %f`).
fn takes_names(words: &[Word]) -> bool {
    let Some(p) = program_at(words) else { return false };
    let name = base(&words[p].text);
    let args = &words[p + 1..];
    // Known by any name to ask; let through only by its exact one (an interpreter also with
    // its version, `python3.12`): `SH` or `sh9` is no shell known.
    if known(POSIX_SHELLS, &name) {
        return listed(POSIX_SHELLS, &name) && shell_script(args);
    }
    if known(OTHER_SHELLS, &name) || known(INTERPRETERS, &name) {
        return (listed(OTHER_SHELLS, &name) || versioned(INTERPRETERS, &name)) && script_first(&name, args);
    }
    if known(BUILTINS, &name) || known(REREADERS, &name) || known(COMMAND_READERS, &name) {
        return false;
    }
    if known(TERMINALS, &name) {
        return terminal(&name, args);
    }
    let ok = match name.as_str() {
        // Only `%s` in the format: ksh93's `%d` reads its value as arithmetic, which runs `$(…)`.
        "printf" => args.first().is_some_and(|a| !a.held && !a.text.starts_with('-') && a.text.split('%').skip(1).all(|r| r.is_empty() || r.starts_with(['s', '%']))),
        "find" | "gfind" => !args.iter().skip_while(|a| !matches!(a.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")).any(|a| a.held),
        "make" | "gmake" | "bmake" | "pmake" => make(args),
        "sed" | "gsed" => sed(args),
        // Its program on the line, with no command, pipe or extension in it (not `-f`).
        "awk" | "gawk" | "mawk" | "nawk" => awk_plain(args),
        "git" => git(args),
        "fzf" => false,
        // `I` or `F` in a bundle of options takes a program (`tar cIf prog x y`), `T` a list of
        // names read as options too (`tar cTf list x.tar`).
        "tar" | "gtar" | "bsdtar" => !args.iter().enumerate().any(|(j, a)| !a.held && ((a.text.starts_with('-') && !a.text.starts_with("--")) || (j == 0 && !a.text.starts_with('-'))) && a.text.contains(['I', 'F', 'T'])),
        "emacsclient" => !args.iter().any(|a| a.text == "-e" || (a.text.starts_with("--e") && "--eval".starts_with(a.text.split('=').next().unwrap_or("")))),
        // Any other program only when it is known to take names as files or data: a program
        // not known may run what it is given, so the entry asks.
        // A script of the user's own, by its path (`./script.sh %f`, `~/bin/thumbs %s`), is the
        // safe form the docs give.
        _ => listed(DATA_WORDS, &name) || listed(PIPE_DATA, &name) || listed(OPENERS, &name) || words[p].text.starts_with("./") || words[p].text.starts_with("~/"),
    };
    // (make's, git's and sed's words are targets, paths and scripts, read by their own rules.)
    let own_rules = matches!(name.as_str(), "make" | "gmake" | "bmake" | "pmake" | "git" | "sed" | "gsed");
    // A name as an option's value (`-e %f`, `--action=%f`) asks, but for the programs whose
    // options are all known here: what an option does with it cannot be told (`feh --action`,
    // `kak -e`). (`open`'s terminal is judged by `runner_among`.)
    // (The file tools and data readers have no option that runs a program but those in
    // `VALUE_RUNS`: `rm -rf %d`, `grep -r x %d` stay at once.)
    let modelled = own_rules
        || matches!(name.as_str(), "awk" | "gawk" | "mawk" | "nawk")
        // (tar's options that run a program are in `VALUE_RUNS` and its `I`/`F` above; unzip's
        // take folders, names and a password.)
        || matches!(name.as_str(), "tar" | "gtar" | "bsdtar" | "unzip")
        || listed(DATA_WORDS, &name)
        || listed(PIPE_DATA, &name)
        || (name == "open" && args.iter().any(|a| known(TERMINALS, &base(&a.text))));
    if !modelled && option_value(args) {
        return false;
    }
    ok && !value_runs(&name, args, true) && !plus_command(&name, args) && (own_rules || listed(DATA_WORDS, &name) || listed(PIPE_DATA, &name) || !runner_among(args))
}

/// Whether a name stands as an option's value: joined (`--opt=%f`, `-x%f`), or after an
/// option (`-e %f`; not after `--`).
fn option_value(args: &[Word]) -> bool {
    args.iter().enumerate().any(|(j, a)| a.held && (a.text.starts_with('-') || (j > 0 && !args[j - 1].held && args[j - 1].text.starts_with('-') && args[j - 1].text != "--" && args[j - 1].text != "-")))
}

/// A POSIX shell: a script of the user's first (`sh script.sh %f`), or `-c` with code in
/// `'…'` that reads the names as `"$1"` … `"$9"` or `"$@"` only, itself at once by these
/// rules (`sh -c 'vim "$1"' _ %f`).
fn shell_script(args: &[Word]) -> bool {
    const FLAGS: &str = "aefhkmnuvxBCEHP";
    let mut k = 0;
    while let Some(a) = args.get(k) {
        let t = a.text.as_str();
        if a.held || a.glob {
            return false;
        }
        // `+x` turns an option off: read as one, never as the script.
        if t.starts_with('+') {
            return false;
        }
        let Some(letters) = t.strip_prefix('-').filter(|l| !l.is_empty()) else { break };
        if letters.chars().all(|c| FLAGS.contains(c)) {
            k += 1;
            continue;
        }
        let Some(before) = letters.strip_suffix('c') else { return false };
        if !before.chars().all(|c| FLAGS.contains(c)) {
            return false;
        }
        // The shell reads options after `-c` too (`sh -c -- %f`, `sh -c -x %f`): the code
        // must come right after it.
        let Some(code) = args.get(k + 1).filter(|c| !c.held && !c.glob && !c.text.starts_with(['-', '+'])) else { return false };
        return shell_code(&code.text).is_some_and(|code| at_once(&code));
    }
    script_first("sh", &args[k..])
}

/// The code of `sh -c` in the terms of `at_once`: each `"$1"` … `"$9"` (or `"${1}"`) that is a
/// whole quoted string becomes `%f`, each `"$@"` `%s`, and the code's own `%` are no
/// placeholders. Any other `$` stays and asks (`""$1""` is `$1` outside quotes). The quotes are
/// followed as the shell does: none when the code has a `\`, which asks anyway.
fn shell_code(code: &str) -> Option<String> {
    if code.contains('\\') {
        return None;
    }
    let mut out = String::new();
    let mut rest = code;
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '\'' | '"' => rest[1..].find(c)? + 2,
            _ => c.len_utf8(),
        };
        let part = &rest[..len];
        let inner = (c == '"').then(|| &part[1..len - 1]).and_then(|i| i.strip_prefix('$')).map(|v| v.strip_prefix('{').and_then(|v| v.strip_suffix('}')).unwrap_or(v));
        match inner {
            Some("@") => out.push_str("%s"),
            Some(n) if n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9') => out.push_str("%f"),
            _ => out.push_str(&part.replace('%', "%%")),
        }
        rest = &rest[len..];
    }
    Some(out)
}

/// A script of the user's as the first word (`python3 tool.py %f`): the names go to it.
fn script_first(name: &str, args: &[Word]) -> bool {
    // deno and bun: `run` and the script; Windows PowerShell's and R's first word is a command.
    let args = match kind(name).as_str() {
        "deno" | "bun" => match args.split_first() {
            Some((run, rest)) if run.text == "run" && !run.held => rest,
            _ => return false,
        },
        "powershell" | "r" => return false,
        // PowerShell takes `/c` for `-Command`: only a script by its name.
        "pwsh" => return args.first().is_some_and(|a| !a.held && !a.glob && a.text.to_ascii_lowercase().ends_with(".ps1") && !a.text.starts_with(['-', '/'])),
        _ => args,
    };
    args.first().is_some_and(|a| !a.held && !a.glob && !a.text.starts_with(['-', '+']) && !STDIN_FILES.contains(&a.text.as_str()))
}

/// A terminal: a name only as the folder it opens in (`--working-directory=%d`, `-D %d`).
fn terminal(name: &str, args: &[Word]) -> bool {
    const DIR: &[&str] = &["--cwd", "--working-directory", "--directory", "--workdir", "--working-dir", "--default-working-directory", "--cd"];
    // A short option is the folder only for the terminals whose own it is: xterm's and urxvt's
    // `-d` is the display.
    let short: &[&str] = match kind(name).as_str() {
        "kitty" | "st" => &["-d"],
        "foot" | "footclient" => &["-D"],
        "rxvt" | "urxvt" => &["-cd"],
        _ => &[],
    };
    let joined = |t: &str| DIR.iter().any(|o| t.strip_prefix(o).is_some_and(|r| r.starts_with('=')));
    let dir = |t: &str| DIR.contains(&t) || short.contains(&t);
    args.iter().enumerate().all(|(j, a)| !a.held || joined(&a.text) || (j > 0 && !args[j - 1].held && dir(&args[j - 1].text)))
}

/// make: a name only as its makefile or folder (`make -f %f`, `make -C %d test`); as a target
/// or a variable (`X=$(shell …)`) it would be read.
fn make(args: &[Word]) -> bool {
    const VALUES: &[&str] = &["-f", "-C", "-I", "-o", "-W", "--file", "--makefile", "--directory", "--include-dir", "--old-file", "--what-if", "--assume-old", "--assume-new"];
    let mut k = 0;
    while let Some(a) = args.get(k) {
        let t = a.text.as_str();
        k += 1;
        if a.held {
            return false;
        }
        if VALUES.contains(&t) {
            k += 1;
        } else if let Some(letters) = t.strip_prefix('-') {
            // `-j`, `-j8`: jobs, then nothing more in the word.
            let jobs = letters.strip_prefix('j').is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
            if !jobs && (letters.starts_with('-') || !letters.chars().all(|c| "BbdeikLnpqrRsStvw".contains(c))) {
                return false;
            }
        }
    }
    true
}

/// sed: no name in its script, and no option not known (BSD's `-i` takes a word).
fn sed(args: &[Word]) -> bool {
    let gnu = cfg!(any(target_os = "linux", target_os = "android"));
    let flags = if gnu { "nErsuzi" } else { "nEr" };
    let mut script = false;
    let mut k = 0;
    while let Some(a) = args.get(k) {
        let t = a.text.as_str();
        k += 1;
        if t == "--" {
            return script || args.get(k).is_some_and(|s| !s.held);
        }
        if matches!(t, "-e" | "-f" | "--expression" | "--file") {
            if args.get(k).is_none_or(|s| s.held) {
                return false;
            }
            script = true;
            k += 1;
            continue;
        }
        if t.starts_with('-') && t.len() > 1 {
            if a.held {
                return false;
            }
            if t.starts_with("--expression=") || t.starts_with("--file=") {
                script = true;
                continue;
            }
            if let Some(long) = t.strip_prefix("--") {
                let known = ["quiet", "silent", "regexp-extended", "posix", "sandbox", "debug", "null-data", "separate", "unbuffered"].contains(&long) || (gnu && (long == "in-place" || long.starts_with("in-place=")));
                if !known {
                    return false;
                }
                continue;
            }
            for (n, l) in t[1..].char_indices() {
                if gnu && l == 'i' {
                    // GNU's `-i` takes its suffix joined.
                    break;
                }
                if matches!(l, 'e' | 'f') {
                    script = true;
                    if n + 2 == t.len() {
                        if args.get(k).is_none_or(|s| s.held) {
                            return false;
                        }
                        k += 1;
                    }
                    break;
                }
                if !flags.contains(l) {
                    return false;
                }
            }
            continue;
        }
        if !script {
            if a.held {
                return false;
            }
            script = true;
        }
    }
    true
}

/// awk: no name in its program, and no option not known; the program's text when it is on
/// the line (none for `-f`).
fn awk(args: &[Word]) -> Option<Option<&str>> {
    let mut program: Option<Option<&str>> = None;
    let mut k = 0;
    while let Some(a) = args.get(k) {
        let t = a.text.as_str();
        k += 1;
        if t == "--" {
            if program.is_none() {
                let p = args.get(k).filter(|p| !p.held)?;
                return Some(Some(p.text.as_str()));
            }
            break;
        }
        if program.is_none() && t.starts_with('-') && t.len() > 1 {
            if a.held {
                return None;
            }
            match t {
                "-f" | "--file" => {
                    args.get(k)?;
                    program = Some(None);
                    k += 1;
                }
                "-F" | "-v" | "--field-separator" | "--assign" => {
                    args.get(k)?;
                    k += 1;
                }
                _ if t.starts_with("-F") || t.starts_with("-v") => {}
                _ if t.starts_with("-f") => program = Some(None),
                _ => return None,
            }
            continue;
        }
        if program.is_none() {
            if a.held {
                return None;
            }
            program = Some(Some(t));
        }
    }
    program
}

/// awk with its program on the line, and no command, pipe or extension in it.
fn awk_plain(args: &[Word]) -> bool {
    awk(args).flatten().is_some_and(|p| !["system", "|", "getline", "@"].iter().any(|s| p.contains(s)))
}

/// git: names only for the commands that take them as paths, messages or names of branches,
/// and never as the value of an option that runs it (`-c`, `-O`, `--exec`).
fn git(args: &[Word]) -> bool {
    const COMMANDS: &[&str] = &[
        "add", "rm", "mv", "log", "show", "diff", "status", "commit", "restore", "checkout", "switch", "blame", "annotate", "ls-files", "grep", "shortlog", "reset", "stash", "tag",
        "branch", "init", "clean",
    ];
    let mut k = 0;
    while let Some(a) = args.get(k) {
        let t = a.text.as_str();
        if a.held {
            return false;
        }
        if t == "-C" {
            k += 2;
        } else if matches!(t, "--no-pager" | "--literal-pathspecs" | "--no-replace-objects" | "-P" | "-p" | "--paginate") {
            k += 1;
        } else if t.starts_with('-') {
            return false;
        } else {
            break;
        }
    }
    let Some(command) = args.get(k) else { return true };
    if command.held || !COMMANDS.contains(&command.text.as_str()) {
        return false;
    }
    // A name as an option, or as the value of one that runs it (also shortened, `--open-files`).
    const RUNS: &[&str] = &["-O", "--open-files-in-pager", "-x", "--exec", "--extcmd", "-c", "--config", "--command"];
    let runs = |t: &str| RUNS.contains(&t) || (t.starts_with("--") && t.len() > 2 && RUNS.iter().any(|o| o.starts_with("--") && o.starts_with(t)));
    let rest = &args[k + 1..];
    !rest.iter().enumerate().any(|(j, a)| a.held && (a.text.starts_with('-') || (j > 0 && runs(&rest[j - 1].text))))
}

/// Whether a word of `args` (with a name, when `held`) is the value of one of `name`'s options
/// that run it (`VALUE_RUNS`), or a name joined to an option of such a program (`-P%f`).
fn value_runs(name: &str, args: &[Word], held: bool) -> bool {
    let Some((_, options)) = VALUE_RUNS.iter().find(|(p, _)| known(p, name)) else { return false };
    let is = |t: &str| {
        let n = t.split('=').next().unwrap_or(t);
        // (A one-letter option also inside a cluster: `rsync -ave …`.)
        let cluster = |o: &str| o.len() == 2 && t.len() > 2 && t.starts_with('-') && !t.starts_with("--") && t[1..].contains(&o[1..]);
        options.iter().any(|o| *o == n || (o.starts_with("--") && n.starts_with("--") && n.len() > 2 && o.starts_with(n)) || (!o.starts_with("--") && t.len() > o.len() && t.starts_with(o)) || cluster(o))
    };
    args.iter().enumerate().any(|(j, a)| {
        if held && !a.held {
            return false;
        }
        is(&a.text) || (j > 0 && is(&args[j - 1].text) && !args[j - 1].text.contains('=')) || (held && a.text.starts_with('-'))
    })
}

/// Vim, less and more run a `+` word (`vim +cmd`, `less +!cmd`).
fn plus_command(name: &str, args: &[Word]) -> bool {
    matches!(kind(name).as_str(), "vim" | "nvim" | "vi" | "gvim" | "view" | "vimdiff" | "nvi" | "rvim" | "gview" | "less" | "more" | "most") && args.iter().any(|a| a.held && a.text.starts_with('+'))
}

/// Whether a word of `args` is a program that may run the names after it (`firejail sh -c
/// %f`, `strace -o x xargs vim %f`): every word is taken for the program, so nothing in front
/// of one hides it.
fn runner_among(args: &[Word]) -> bool {
    args.iter().enumerate().any(|(j, a)| {
        if a.held {
            return false;
        }
        let n = base(&a.text);
        if known(TERMINALS, &n) {
            return !terminal(&n, &args[j + 1..]);
        }
        [POSIX_SHELLS, OTHER_SHELLS, INTERPRETERS, BUILTINS, REREADERS, COMMAND_READERS, &["find", "gfind", "make", "gmake", "bmake", "pmake", "git", "sed", "gsed", "awk", "gawk", "mawk", "nawk", "fzf", "tar", "gtar", "bsdtar"]]
            .iter()
            .any(|l| known(l, &n))
            || wrapper(&kind(&n)).is_some()
            || VALUE_RUNS.iter().any(|(p, _)| known(p, &n))
    })
}

/// Whether a command that a name comes into through a pipe takes it as data alone
/// (`ls %d | sort`), and not as code, a command or an option.
fn reads_data(words: &[Word]) -> bool {
    let Some(p) = program_at(words) else { return false };
    let name = base(&words[p].text);
    let args = &words[p + 1..];
    if !listed(PIPE_DATA, &name) || value_runs(&name, args, false) {
        return false;
    }
    match name.as_str() {
        // A program of awk's: on the line, and with no command, pipe or extension in it.
        "awk" | "gawk" | "mawk" | "nawk" => awk_plain(args),
        "fzf" => args.is_empty(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines that run at once: names only as data, to programs that take them so.
    #[test]
    fn plain_lines_run_at_once() {
        for line in [
            "vim %f", "sh -c 'vim \"$1\"' _ %f", "sh -c 'vim \"$@\"' _ %s", "bash -x -c 'vim \"$1\"' _ %f", "sh -ec 'vim \"$1\"' _ %f", "sh script.sh %f", "python3 tool.py %f",
            "perl x.pl %f", "node x.js %f", "deno run x.ts %f", "awk '{print}' %f", "sed -e 's/a/b/' %f", "sed 's/a/b/' %f", "find %d -name x",
            "sudo -u bob vim %f", "timeout 30 vim %f", "make -f %f", "make -C %d", "make -C %d test", "git commit -m \"Update %f\"", "echo \"x %f y\"", "ls %d | sort",
            "flock /tmp/l vim %f", "env --ignore-environment vim %f", "sudo --preserve-env vim %f", "flock --shared l vim %f", "flock --timeout 5 l vim %f",
            "php x.php %f", "sudo --user=bob vim %f", "vim %f>log", "sort %f 2>err", "ls %d 2>&1 | sort", "vim %f 2>/dev/null", "grep sh %f", "grep -r make %d", "rg make %f",
            "strace -o log vim %f", "exec -a x vim %f", "ls %d | grep sh", "ls %d | sort | uniq", "echo %f || echo no", "rg pattern %f",
            "less %f", "tar czf x.tgz %s", "tar xf %f", "git log -- %f", "git -C %d status", "git clean -fdx %d", "man %f", "ls %d | cpio -pdm .", "ls %d | nice grep sh",
            "cat %f | bat -l sh", "git commit -m make %f", "ls %d | nice -n 5 sort", "ls %d | cut -d . -f 1", "ls %d | awk -F . '{print $1}'", "ls %d | tr . _", "sha256sum -- %f",
            "zip -r marked.zip %s", "nohup wezterm start --cwd %d >/dev/null 2>&1 &", "nohup foot --app-id x --working-directory=%d >/dev/null 2>&1 &", "open -a Terminal %d",
            "open -na Ghostty --args --working-directory=%d", "nohup footclient -D %d 100%% >/dev/null 2>&1 &", "mpv %f &", "printf '%%s\\n' %s",
            "vim %f; echo done", "rm -rf %d/%f", "grep -r x %d", "cp -a %f %d", "feh %f", "mpv %f", "zathura %f", "./script.sh %f", "~/bin/thumbs %s", "vim %f 2>/dev/null; echo done", "ptyxis --working-directory=%d", "kgx --working-directory=%d", "urxvt -cd %d",
            "date +%F", "eval echo hi; vim %f", "vim ./*.txt", "tar cf ../out.tar ./*", "ls /tmp/*.log", "python3.12 tool.py %f",
            "tar -xzf %f", "tar -xf %f -C %d", "unzip -o %f", "unzip %f -d %d", "make -C %d -j8", "make -j -C %d", "cat < %f", "sort %f > out.txt", "git status",
            "sh -c 'vim \"${1}\"' _ %f", "sh -c 'vim \"$1\" \"$2\"' _ %f %f", "sh -c 'printf \"%%s\" x; vim \"$1\"' _ %f", "cat x | grep -c y | echo %f",
            "mpv %f &", "cat < %f | sort", "grep -f %f x",
        ] {
            assert!(at_once(line), "{line}");
        }
    }

    /// Lines that ask first: outside the grammar, or a name that may reach code.
    #[test]
    fn lines_that_may_run_a_name_ask() {
        for line in [
            // The grammar: `$`, substitutions, quotes and escapes, groups, loops, here-documents.
            "vim \"$HOME/%f\"", "echo $(cat %f)", "echo `cat %f`", "vim \\%f", "(vim %f)", "{ vim %f; }", "for f in %s; do vim \"$f\"; done", "cat <<EOF\n%f\nEOF", "vim %f # x",
            "vim '%f'", "sh -c 'vim %f'", "echo %f\nsh", "vim %f |& cat", "vim %f &> x", "cat <(ls %d)", "tee >(sh) < %f", "f() { vim \"$1\"; }; f %f", "case %f in a) ;; esac",
            "x=%f; vim x", "FILE=%f make", "vim %f |", "vim %f &&", "vim %f ;; x", "if true; then vim %f; fi", "! vim %f", "[[ %f ]]", "time vim %f | sh",
            // Programs that run what they are given.
            "eval %f", "eval vim %f", "sh -c %f", "sh -c \"vim %f\"", "bash -c 'eval \"$1\"' _ %f", "sh -c 'vim $1' _ %f", "sh -c 'vim \"$0\"' %f", "sh %f", "sh -s %f",
            "bash -o posix x.sh %f", "python3 -c %f", "python3 -m timeit %f", "python3 -i tool.py %f", "perl -e 'print' %f", "deno eval %f", "powershell x %f", "pwsh -Command %f",
            "xargs vim %f", "watch %f", "ssh host %f", "su -c %f", "parallel vim ::: %s", "find %d -exec sh -c %f ';'", ". %f", "source %f", "exec %f", "command %f", "builtin %f",
            "printf -v %f x", "printf %f", "test -v %f", "[ -v %f ]", "read x %f", "declare %f", "let %f", "trap %f EXIT", "xterm -e %f", "xterm -e vim %f", "tmux new-window vim %f",
            "screen -X stuff %f", "sg grp vim %f", "sqlite3 %f .tables", "psql -c %f", "m4 %f", "bc %f", "gdb -ex %f", "gnuplot -e %f", "man -P %f x", "man --pag %f x",
            "rg --pre %f x", "rg --pre=%f x", "sort --compress-program %f", "tar -I %f -cf x.tgz y", "tar cIf %f x y", "tar --to-command=%f -xf x", "vim -c %f", "vim +%f",
            "vim --cmd %f", "less +%f", "emacs --eval %f", "emacs --eva %f", "emacsclient -e '(x)' %f", "rsync -e %f a b", "scp -S %f a b", "fzf --preview %f", "git -c %f log",
            "git config core.pager %f", "git grep -O %f x", "git rebase -x %f", "git difftool -x %f", "git submodule foreach %f", "make %f", "make X=%f", "strace make %f",
            "firejail sh -c %f", "chronic xargs vim %f", "nice sh -c %f", "nohup sh -c %f", "sudo -s %f", "sudo -i %f", "sudo -X vim %f", "sudo %f", "env %f", "env -S %f",
            "env X=%f vim", "timeout %f vim", "flock -c %f l", "flock %f vim", "nice -n %f vim", "exec -a %f vim", "command -p . %f", "builtin -- source %f",
            "sed \"s/x/%f/\" file", "sed -e %f file", "sed -f %f file", "sed --expr=%f file", "awk %f file", "awk -e %f file", "awk \"{print %f}\" file", "julia -t 4 %f",
            "node -C dev %f", "php --define x=1 %f", "osascript -s h %f", "bash +o posix x %f", "fish -C 'echo hi' %f", "Rscript -e %f", "r %f", "*.sh %f", "./x* %f",
            // After a name, only a program that reads no file (`sort -o x %f; sh x`).
            "echo %f > x | sh x", "echo %f | tee x | sh x", "echo %f | sh script.sh", "ls %d | python3 tool.py", "sort -o x %f; sh x", "uniq %f out; sh out", "xxd %f out; sh out", "ls %d | cpio -o > a; sh a", "cp %f %f.bak; vim %f", "cd %d && make", "echo %f || sh -c 'echo no'",
            // A name as an option's value, for a program whose options are not all known.
            "kak -e %f", "feh --action %f x", "feh --action=%f x", "mpv --script=%f x", "mpv --input-conf %f x", "zathura -x %f x", "subl --command %f", "gimp -b %f",
            "vlc --lua-config %f", "cpio -F %f -i", "cpio --rsh-command=%f -i", "emacs -nw %f", "mpv --sub-file=%f x", "vim -x%f",
            // A name written into a file that a later command may read.
            "cat %f > /tmp/x; sh /tmp/x", "echo %f >> x && sh x", "echo %f | tee /tmp/x; sh /tmp/x", "ls %d > list; xargs rm < list", "vim %f 2>log; sh log",
            // awk's program from a file, or with a command in it.
            "awk -f prog.awk %f", "awk -f %f x", "awk '{system($0)}' %f", "awk '{print | \"sh\"}' %f",
            // Programs not known to take names as data: terminals, remote shells, editors' scripts.
            "x %f", "mytool %f", "/usr/local/bin/mytool %f", "guake -e %f", "ptyxis -- %f", "kgx -e %f", "rio -e %f", "autossh host %f", "rsh host %f", "mosh host %f",
            "pdsh -w h %f", "dbclient h %f", "emacs --script %f", "nvim -l %f", "vim -s %f", "exiftool -if %f x", "soffice %f",
            // Pipes to what reads its input as code, a command or an option.
            "echo %f | sh", "echo %f | bash -x", "echo %f | python3", "echo %f | xargs rm", "ls %d | tar -T - -cf x.tar", "echo %f | sed 's/x/y/e'", "echo %f | awk '{system($0)}'",
            "echo %f | awk '{print | \"sh\"}'", "echo %f | awk -f -", "echo %f | sqlite3 x.db", "echo %f | vim -es", "echo %f | sudo -s grep x", "echo %f | sh -c 'cat'", "echo %f | python3 -", "echo %f | sort --compress-program=sh",
            "echo %f | fzf --preview 'cat {}'", "echo %f | cat | sh", "echo %f | while read f", "echo %f | x", "echo %f | nice", "echo %f | command -p . /dev/stdin",
            "echo %f | builtin -- source /dev/stdin", "echo %f | julia -t 4", "echo %f | node -C dev", "echo %f | php --define x=1", "echo %f | rg --pre sh x",
            // sh -c code is read by its quotes, not its text: `""$1""` is `$1` outside quotes.
            "sh -c 'sort \"\"$1\"\"' _ %f", "sh -c 'vim $1' _ %f", "sh -c 'vim \"a $1\"' _ %f", "sh -c 'vim \"$10\"' _ %f", "sh -c 'vim \\\"$1\\\"' _ %f",
            "sh -c 'echo \"$1\" | sh' _ %f",
            // Commands that run beside the name: in the background, or in its pipeline.
            "sh x & echo %f > x", "sh x & vim %f", "tail -f x | sh | echo %f > x", "sh x | echo %f > x", "tail -f x | sh | vim %f",
            // A name and a pattern in one word.
            "sort *%f", "vim %f*", "cat ?%f",
            // A file named by a placeholder read as input, or written and read after.
            "sh < %f", "xargs rm < %f", "echo x > %f; cat x", "echo x > %f; sh %f",
            // A short option is a folder only for the terminal whose own it is.
            "xterm -d %d", "urxvt -d %d", "alacritty -D %d",
            // Exact names: a program by another name is not one known.
            "vim1 %f", "Sort %f", "VIM %f", "open3 %f", "SH x.sh %f", "sh9 x.sh %f", "Python3 x.py %f",
            // Options after `-c`: the shell takes the next word for its code.
            "printf '%%d\\n' %f", "printf '%%5.2f' %f", "sh -c -- %f", "sh -c -x %f", "sh -c -e %f", "sh -c +x %f", "bash -c -- 'eval \"$1\"' _ %f", "sh -c -e 'echo \"$1\" | sh' _ %f", "env sh -c -- %f", "time -p sh -c -- %f", "sh +x x.sh %f",
            // A pattern not starting with a path: the folder's names may be options.
            "tar cf ../out.tar *", "tar czf ../%f.tgz *", "tar -cf x.tar -T %f", "tar cTf %f out.tar", "tar -cTf %f out.tar", "tar -c --files-from=%f -f x.tar", "vim *.txt", "ls ../*", "rm -- x*",
        ] {
            assert!(!at_once(line), "{line}");
        }
    }

    /// The dialog shows every character of a name: a line break, an escape or a direction mark
    /// cannot hide what follows.
    #[test]
    fn the_shown_command_hides_nothing() {
        assert_eq!(visible("vim 'a\nb\u{1b}[2Jc\u{202e}d'"), "vim 'a\\u{a}b\\u{1b}[2Jc\\u{202e}d'");
        assert_eq!(visible("vim 'ü 日本'"), "vim 'ü 日本'");
        assert_eq!(visible("vim 'a\u{2028}b\u{2029}c\u{200b}d\u{feff}e\u{e0041}f\u{a0}g\u{e000}'"), "vim 'a\\u{2028}b\\u{2029}c\\u{200b}d\\u{feff}e\\u{e0041}f\\u{a0}g\\u{e000}'");
    }

    /// The shown line puts each value in once: a name that holds the text of another's
    /// variable is shown as it is.
    #[test]
    fn the_shown_command_puts_each_name_in_once() {
        let line = crate::tools::Line {
            cmd: "vim \"${COXSWAIN_1}\" \"${COXSWAIN_2}\"".into(),
            env: vec![("COXSWAIN_1".into(), "\"${COXSWAIN_2}\"".into()), ("COXSWAIN_2".into(), "x;rm -rf ~".into())],
            ask: true,
        };
        assert_eq!(line.shown(), format!("vim {} {}", crate::config::quote("\"${COXSWAIN_2}\""), crate::config::quote("x;rm -rf ~")));
    }

    /// Lines with no name at all run at once, whatever they run: the user wrote all of it.
    #[test]
    fn a_line_with_no_name_is_the_users_own() {
        for line in ["eval echo hi", "xargs vim < list", "sh -c 'echo hi'", "git status", "make"] {
            assert!(at_once(line), "{line}");
        }
    }
}

