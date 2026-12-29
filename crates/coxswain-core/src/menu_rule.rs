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
//!    program that is not on the short list in `opts` (or given with an option not listed
//!    there for it: an option or a `+…` word may make a program run something with the name in
//!    it, `vim -c '!x %%' %f`), written into a pipe to one not known to take its input as data,
//!    or written into a file that a later command may read. No shell's `-c` code is read: it
//!    always asks. `%s` is one word per marked file, so it is never an option's value or a
//!    redirection's target (`make -C %s`: the second mark would be a word of its own). `git`
//!    and `make` with a name ask: they run what a folder holds (`.git/config`'s
//!    `core.fsmonitor`, a makefile). Unknown means ask: a gap in a list asks, it never runs. Where the quotes
//!    around a name cannot be followed (a here-document, a quote left open), `expand` does not
//!    run the entry at all, since what it showed would not be what runs.
//!
//! What runs before a name is the user's own text and is trusted as such: it cannot see the
//! name. What runs beside one can, so a line with a name asks when something runs in the
//! background before its end (`&`), and every stage of a pipeline in front of a name must read
//! no file or take its input as data. A program that starts one of its own and returns
//! (`setsid`, a daemon) is the user's choice of program, outside what this reads; a command
//! that keeps code for later (`trap`, `alias`, `eval`, `set`) makes a line with a name ask.
//!
//! On Windows the same rule reads the line as cmd.exe does (`at_once_on`), and more asks. There
//! `%d` is `.`, no name. cmd.exe replaces a name's variable (`%COXSWAIN_0%`) before it splits
//! the line, and each program splits its own words again by its quotes, so what may shift
//! those quotes asks: a `\` before a name or a quote, a name next to a quote or another name.
//! So do `^`, `'`, any `%` that is no placeholder (`%CD%` is the folder's name), a pipe (cmd.exe reads each side a
//! second time), every pattern, a `/` option beside a name, a shell, and a script by its path
//! (a batch file puts a name into its lines as text).

/// One word of a command: its text without quotes, placeholders as `%f`, `%s`, `%d`.
#[derive(Default)]
struct Word {
    text: String,
    /// Holds a placeholder.
    held: bool,
    /// Has `*`, `?` or `[` outside quotes: the shell makes names of the folder of it.
    glob: bool,
    /// Holds `%s`, which is one word per marked file.
    many: bool,
    /// Starts with a `~` outside quotes, which the shell makes the home folder.
    home: bool,
}

impl Word {
    /// Stands for names: a placeholder, or a pattern that makes the folder's names (`./*`),
    /// which reach the program as surely as `%s` does.
    fn named(&self) -> bool {
        self.held || self.glob
    }

    /// May become several words (`%s`, a pattern): never an option's value or a redirection's
    /// target, where the second would be a word of its own (`make -C %s` with a file
    /// `X:=$(shell …)` marked).
    fn several(&self) -> bool {
        self.many || self.glob
    }

    /// A path from the home folder (`~/bin/x`): only with the `~` outside quotes, which sh
    /// expands; `"~/bin/x"` is a folder `~` in the current one.
    fn from_home(&self) -> bool {
        self.home && self.text.starts_with("~/")
    }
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

/// The commands of `line`, or none when it is outside the grammar of sh, or with `windows` of
/// cmd.exe.
fn lex(line: &str, windows: bool) -> Option<Vec<Command>> {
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
                    // A redirection's target is no word of the command, and one word only.
                    if w.several() {
                        return None;
                    }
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
        if windows {
            let before = k.checked_sub(1).map(|b| chars[b]);
            match c {
                '\'' | '^' | ';' => return None,
                // A variable (`%CD%`), written with one `%` or with `%%`.
                '%' if !placeholder(k) => return None,
                // A pipe; `||` is read below.
                '|' if next != Some('|') => return None,
                '\\' if next == Some('"') || placeholder(k + 1) => return None,
                '"' if before == Some('"') => return None,
                '%' if placeholder(k) && next != Some('d') => {
                    if before == Some('"') || chars.get(k + 2) == Some(&'"') || placeholder(k + 2) {
                        return None;
                    }
                }
                _ => {}
            }
        }
        match c {
            '\\' if windows => {
                started = true;
                word.text.push(c);
            }
            // `.` there, the folder the command runs in.
            '%' if windows && next == Some('d') => {
                started = true;
                word.text.push('.');
                k += 1;
            }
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
                        Some('\\') if windows && chars.get(k + 1) != Some(&'"') => word.text.push('\\'),
                        Some('%') if windows && chars.get(k + 1) == Some(&'d') => {
                            word.text.push('.');
                            k += 1;
                        }
                        // (A name in quotes does not run there: `expand`.)
                        Some('%') if windows => return None,
                        None | Some('$' | '`' | '\\') => return None,
                        Some('"') => break,
                        _ if placeholder(k) => {
                            word.held = true;
                            word.many |= chars[k + 1] == 's';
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
                word.many |= chars[k + 1] == 's';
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
                // In the background; on Windows one after the other.
                _ => {
                    end_command!(false, false, !windows);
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
            '~' if !started && !windows => {
                started = true;
                word.home = true;
                word.text.push(c);
            }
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
    at_once_on(line, cfg!(windows))
}

/// `at_once` for sh, or with `windows` for cmd.exe.
pub(crate) fn at_once_on(line: &str, windows: bool) -> bool {
    let Some(commands) = lex(line, windows) else { return false };
    let holds = |c: &Command| c.name_in || c.name_out || c.words.iter().any(|w| w.named());
    if windows {
        // A program there makes names of a pattern by itself, whatever it starts with.
        if commands.iter().any(|c| c.words.iter().any(|w| w.glob)) {
            return false;
        }
        // cmd.exe reads `a/vim` as the program `a` with an option; a shell (WSL's `bash`) may
        // read its words again.
        let odd = |c: &Command| {
            c.words.iter().any(|w| w.text.starts_with('/')) || program_at(&c.words).is_none_or(|p| c.words[p].text.contains('/') || SHELLS.contains(&c.words[p].text.as_str()))
        };
        if commands.iter().any(holds) && commands.iter().any(odd) {
            return false;
        }
    }
    // A pattern makes names of the folder's files, and a name that starts with `-` or `+` is
    // read as an option (`tar cf x.tar *` with a file `--checkpoint-action=exec=…`): only a
    // pattern that starts with a path runs at once (`./*`, `/tmp/*.log`, `~/notes/*`), and
    // never one in a word with a placeholder (`sort *%f`).
    if commands.iter().any(|c| c.words.iter().any(|w| w.glob && (w.held || !(w.text.starts_with("./") || w.text.starts_with('/') || w.from_home())))) {
        return false;
    }
    // Something in the background runs beside the commands after it (`sh x & echo %f > x`):
    // what it reads cannot be put in order with them.
    if commands.iter().any(holds) && commands.iter().rev().skip(1).any(|c| c.background) {
        return false;
    }
    // A command that keeps code to run later, after the name is in (`trap 'sh x' EXIT; echo %f
    // > x`), or that changes how the commands after it are read.
    const LATER: &[&str] = &[
        "trap", "coproc", "alias", "unalias", "set", "export", "readonly", "declare", "typeset", "local", "unset", "eval", ".", "source", "shopt", "enable", "hash", "command",
        "builtin",
    ];
    // Every command of a line with a name has a program that can be told, behind its wrappers
    // (`nice trap …`), and none is a keyword or `time` (`! trap …`, `if trap …; then`): a
    // compound command is outside the grammar, and a line of variables only (`PATH=.; vim %f`)
    // changes what the rest runs.
    let plain = |c: &Command| {
        c.words.first().is_some_and(|w| !KEYWORDS.contains(&w.text.as_str()) && w.text != "time") && program_at(&c.words).is_some_and(|p| !LATER.contains(&c.words[p].text.as_str()))
    };
    if commands.iter().any(holds) && !commands.iter().all(plain) {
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
        let held = c.words.iter().any(|w| w.named());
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
    program_at(words).is_some_and(|p| AFTER.contains(&words[p].text.as_str()))
}

/// Programs that may follow a command with a name: they read no file.
const AFTER: &[&str] = &["echo", "printf", "true", "false", "notify-send", "sleep"];

/// `line` as the dialog that asks first shows it (`Line::shown`): every character that shows
/// nothing of its own (`crate::invisible`: a line break, an escape sequence, U+202E, a
/// zero-width space, a tag) shown as `\u{…}`, so nothing in a name can hide a part of the
/// command. In a name every `\` is shown as `\\` too, so no two names look alike (`\` and a
/// line break, `\u{a}`); in the entry's own text, the user's, only a `\u{`.
pub fn shown(line: &crate::tools::Line) -> String {
    let invisible = |s: &str| s.chars().map(|c| if crate::invisible(c) { format!("\\u{{{:x}}}", c as u32) } else { c.to_string() }).collect::<String>();
    // (On Windows a `\` in a name is a folder's: only a `\u{` is doubled.)
    let own = |t: &str| invisible(&t.replace("\\u{", "\\\\u{"));
    line.shown_by(own, |v| if cfg!(windows) { own(v) } else { invisible(&v.replace('\\', "\\\\")) })
}

/// Whether a program without Unicode arguments may read `name` as other text: Windows gives it
/// the nearest characters of the system's code page, so `＂` may come as `"` and end the quotes
/// around the name, or `－` as an option's `-`.
#[cfg(windows)]
pub fn narrows(name: &str) -> bool {
    use windows_sys::Win32::Globalization::{WideCharToMultiByte, CP_ACP};
    name.chars().filter(|c| !c.is_ascii()).any(|c| {
        let (mut wide, mut out) = ([0u16; 2], [0u8; 8]);
        let wide = c.encode_utf16(&mut wide);
        // SAFETY: both buffers are as long as given; the last two may be null.
        let n = unsafe { WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), wide.len() as i32, out.as_mut_ptr(), out.len() as i32, std::ptr::null(), std::ptr::null_mut()) };
        // (`?` stands for a character the code page has nothing near.)
        n == 1 && out[0].is_ascii() && out[0] != b'?'
    })
}

/// Words that make a command of their own: no name goes to a program after them.
const KEYWORDS: &[&str] = &["if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "select", "function", "in", "!", "[[", "]]", "{", "}", "coproc"];

/// Interpreters: a name goes to one only after a script of the user's (`python3 tool.py %f`).
const INTERPRETERS: &[&str] = &[
    "perl", "python", "pypy", "ruby", "node", "nodejs", "bun", "deno", "php", "lua", "luajit", "tclsh", "wish", "osascript", "pwsh", "powershell", "rscript", "r", "julia", "guile", "nu",
    "elvish", "xonsh", "irb",
];
const SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "mksh", "oksh", "pdksh", "yash", "ash", "fish", "csh", "tcsh"];

/// Terminals: a name only as the folder they open in.
const TERMINALS: &[&str] = &[
    "xterm", "uxterm", "rxvt", "urxvt", "gnome-terminal", "mate-terminal", "xfce4-terminal", "lxterminal", "terminator", "x-terminal-emulator", "konsole", "alacritty", "kitty",
    "foot", "footclient", "wezterm", "st", "tilix", "sakura", "qterminal", "terminology", "ghostty", "cool-retro-term", "ptyxis", "kgx",
];

/// Programs that take what comes in through a pipe as data alone, with the options `opts`
/// gives them.
const PIPE_DATA: &[&str] = &[
    "grep", "egrep", "fgrep", "rg", "sort", "uniq", "head", "tail", "wc", "cut", "tr", "cat", "tac", "less", "more", "column", "nl", "fold", "fmt", "rev", "tee", "od", "hexdump", "xxd",
    "base64", "sha256sum", "sha1sum", "md5sum", "b2sum", "cksum", "shasum", "wl-copy", "xclip", "xsel", "pbcopy", "lp", "lpr", "gzip", "xz", "bzip2", "zstd", "paste", "expand",
    "unexpand", "strings", "bat", "batcat",
];

/// What reads the pipe when named as a file.
const STDIN_FILES: &[&str] = &["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"];

/// The options of a program that runs at once with a name: none run code, read a name as one,
/// or read a list of names. `letters`: one-letter options alone or bundled (`-rf`); `takes`:
/// those of them that take the next word, a file or a folder, last in a bundle (`tar czf x.tgz`);
/// `flags`: whole words; `paths`: options whose value is a file or a folder, which may be a
/// name (`-C %d`, `--directory=%d`); `values`: options whose value is fixed text (a number, a
/// pattern), never a name. `plus`: a word that starts with `+` is data (`chmod +x`); for every
/// other program it asks (`vim +cmd`, `less +!cmd`).
#[derive(Clone, Copy)]
struct Opts {
    letters: &'static str,
    takes: &'static str,
    flags: &'static [&'static str],
    paths: &'static [&'static str],
    values: &'static [&'static str],
    plus: bool,
    /// Its first word may be its letters without a `-` (`tar czf x.tgz %s`).
    dashless: bool,
}

const BARE: Opts = Opts { letters: "", takes: "", flags: &[], paths: &[], values: &[], plus: false, dashless: false };

/// The programs that run at once with a name, and their options. Any other program, and any
/// other option, asks: what Coxswain does not know may run what it is given.
fn opts(name: &str) -> Option<Opts> {
    let o = |letters, flags, paths, values| Opts { letters, flags, paths, values, ..BARE };
    Some(match name {
        // Editors, viewers and players, with a name and nothing more (`vim %f`): their options
        // and `+…` words run commands (`vim -c`, `less +!cmd`, `feh --action`, `emacs --eval`).
        "nvim" | "vim" | "vi" | "view" | "gvim" => o("Rdp", &[], &[], &[]),
        "nano" | "micro" | "hx" | "helix" | "emacs" | "code" | "codium" | "subl" | "gedit" | "gnome-text-editor" | "kate" | "kwrite" | "mousepad" | "xed" | "pluma" | "geany" | "mpv"
        | "vlc" | "mplayer" | "feh" | "sxiv" | "nsxiv" | "imv" | "eog" | "evince" | "okular" | "zathura" | "mupdf" | "gimp" | "inkscape" | "krita" | "xdg-open" | "man" | "scid"
        | "less" | "more" | "cd" | "true" | "false" | "notepad" | "type" => BARE,
        "bat" | "batcat" => o("pnA", &[], &[], &["-l", "--language"]),
        // macOS's `open`: a file, or a folder with an app (`open -a Terminal %d`); `--args` only
        // for a terminal (`terminal`).
        // (The app's name is never a name: `open -a %f` would start an app in the folder.)
        "open" => o("ngR", &[], &[], &["-a", "-na"]),
        // File tools.
        "ls" => o("laAhRtrSd1FiGnu", &[], &[], &[]),
        "cp" => Opts { letters: "arRfinvpPLHTu", paths: &["-t"], ..BARE },
        "mv" => Opts { letters: "finvTu", paths: &["-t"], ..BARE },
        "rm" => o("rRfidv", &[], &[], &[]),
        "mkdir" | "rmdir" => o("pv", &[], &[], &[]),
        "touch" => o("acm", &[], &[], &[]),
        "ln" => Opts { letters: "sfnrvT", paths: &["-t"], ..BARE },
        "chmod" => Opts { letters: "Rvcf", plus: true, ..BARE },
        "chown" | "chgrp" => o("Rvhcf", &[], &[], &[]),
        "stat" | "realpath" | "readlink" => o("Lfemsqz", &[], &[], &[]),
        "file" => o("bLiz", &[], &[], &[]),
        "du" => o("shacLx", &[], &[], &["-d"]),
        "df" => o("hTPk", &[], &[], &[]),
        "basename" | "dirname" => o("az", &[], &[], &["-s"]),
        "diff" => o("uNraqwbBiys", &[], &[], &["-U"]),
        "cmp" => o("lsb", &[], &[], &[]),
        "echo" => o("neE", &[], &[], &[]),
        "notify-send" => o("", &[], &[], &["-a", "-u", "-i", "-t", "-c"]),
        // Readers, also of a pipe (`PIPE_DATA`).
        "cat" | "tac" => o("nbsAvET", &[], &[], &[]),
        "head" | "tail" => o("fFqv", &[], &[], &["-n", "-c"]),
        "wc" => o("lcwmL", &[], &[], &[]),
        "sort" => Opts { letters: "bdfghinMRrsuVz", paths: &["-o"], values: &["-k", "-t"], ..BARE },
        "uniq" => o("cdiuz", &[], &[], &[]),
        "grep" | "egrep" | "fgrep" => Opts { letters: "rRinlLvcwxFEHhsqoaIz", paths: &["-f"], values: &["-e", "-m", "-A", "-B", "-C"], ..BARE },
        "rg" => o("iFwxvclnuHS", &[], &[], &["-e", "-g", "-t", "-m"]),
        "cut" => o("sz", &[], &[], &["-d", "-f", "-c", "-b"]),
        "tr" => o("dsc", &[], &[], &[]),
        "column" => o("tx", &[], &[], &["-s"]),
        "nl" | "fold" | "fmt" => o("", &[], &[], &["-w"]),
        "paste" => o("s", &[], &[], &["-d"]),
        "rev" | "expand" | "unexpand" | "strings" | "od" | "hexdump" | "xxd" => BARE,
        "tee" => o("a", &[], &[], &[]),
        "base64" => o("d", &[], &[], &["-w"]),
        "sha256sum" | "sha1sum" | "md5sum" | "b2sum" => o("bctwz", &[], &[], &[]),
        "shasum" => o("bctp0", &[], &[], &["-a"]),
        "sha256" | "sha1" | "md5" => o("qr", &[], &[], &[]),
        "cksum" => o("", &[], &[], &["-a"]),
        "digest" => o("v", &[], &[], &["-a"]),
        "certutil" => o("", &["-hashfile"], &[], &[]),
        "wl-copy" => o("np", &[], &[], &[]),
        "xclip" => o("", &["-in", "-i"], &[], &["-selection", "-sel"]),
        "xsel" => o("bpsi", &[], &[], &[]),
        "pbcopy" => BARE,
        "lp" | "lpr" => o("", &[], &[], &["-d", "-P", "-n", "-#"]),
        "gzip" | "gunzip" | "xz" | "unxz" | "bzip2" | "zstd" | "unzstd" => o("kdfvcq123456789", &[], &[], &[]),
        // Archivers: their options that run a program (tar's `-I`, `-F`, `--to-command`, zip's
        // `-TT`) and read names from a file (tar's `-T`) are not among these.
        "zip" => o("rqvjyDX0123456789", &[], &[], &[]),
        // (Not `-o`: unzip reads a name as a pattern, and `*.zip` would overwrite from every zip.)
        "unzip" => Opts { letters: "lnqvjCaL", paths: &["-d"], ..BARE },
        "tar" | "gtar" | "bsdtar" => Opts { letters: "cxtrujzJvpkaSOmwWh", takes: "fC", dashless: true, paths: &["--file", "--directory"], values: &["--exclude", "--strip-components"], ..BARE },
        _ => return None,
    })
}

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

/// The program's name, without its folder.
fn base(t: &str) -> String {
    t.rsplit('/').next().unwrap_or(t).to_string()
}

/// The name without a version and in lower case (`python3.12`, `Python3`).
fn kind(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let lower = lower.strip_suffix(".exe").unwrap_or(&lower);
    lower.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-').to_string()
}

/// Whether `name` is in `list` exactly, or with a version after it (`python3`, `python3.12`).
fn versioned(list: &[&str], name: &str) -> bool {
    list.iter().any(|l| name.strip_prefix(l).is_some_and(|v| v.is_empty() || (v.starts_with(|c: char| c.is_ascii_digit()) && v.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())))))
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
        if w.named() || w.glob || assignment(&w.text) || KEYWORDS.contains(&w.text.as_str()) {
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
            if o.named() || o.glob {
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
                if words.get(i + 1).is_none_or(|v| v.named() || v.glob) {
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
            if words.get(i).is_none_or(|w| w.named() || w.glob) {
                return None;
            }
            i += 1;
        }
    }
}

/// Whether a command with names among its words gives them only to programs that take them
/// as data, or as a file (`vim %f`, `python3 tool.py %f`): a short list, each with the options
/// known to run nothing (`opts`).
fn takes_names(words: &[Word]) -> bool {
    let Some(p) = program_at(words) else { return false };
    let name = base(&words[p].text);
    let args = &words[p + 1..];
    // A script of the user's own, by its path (`./script.sh %f`, `~/bin/thumbs %s`).
    if words[p].text.starts_with("./") || words[p].from_home() {
        return true;
    }
    // A shell or an interpreter only with a script of the user's first. `sh -c` asks, whatever
    // its code: the words after the code reach it too (`sh -c 'find "$@"' _ -exec …`).
    if SHELLS.contains(&name.as_str()) || versioned(INTERPRETERS, &name) {
        return script_first(&name, args);
    }
    if TERMINALS.contains(&name.as_str()) {
        return terminal(&name, args);
    }
    match name.as_str() {
        "printf" => return printf(args),
        "open" if args.iter().any(|a| a.text == "--args") => return open_terminal(args),
        _ => {}
    }
    opts(&name).is_some_and(|o| options(&o, args, false))
}

/// Whether every word of `args` is a plain word (a name too) or an option `o` knows, its value
/// where it takes one (a name only for a path, and never `%s` or a pattern). With `bare`, no name at all
/// (what reads a pipe).
fn options(o: &Opts, args: &[Word], bare: bool) -> bool {
    let mut k = 0;
    let mut takes = 0;
    let mut operands = false;
    while let Some(a) = args.get(k) {
        let t = a.text.as_str();
        k += 1;
        if a.named() && bare {
            return false;
        }
        // A value: a file or a folder (a name, but not a pattern, which may make several words),
        // never a word that reads as an option.
        let value = |v: &Word| !v.several() && (v.held || !v.text.starts_with(['-', '+']));
        if takes > 0 {
            if !value(a) {
                return false;
            }
            takes -= 1;
            continue;
        }
        let dashless = k == 1 && o.dashless && !t.starts_with('-');
        if operands || (!dashless && !t.starts_with(['-', '+'])) || t == "-" {
            // (After `--` too, a fixed word that reads as an option asks: not every program
            // ends its options there.)
            if (operands && !a.named() && t.starts_with(['-', '+']) && t != "-") {
                return false;
            }
            continue;
        }
        if t.starts_with('+') {
            if o.plus && !a.named() {
                continue;
            }
            return false;
        }
        if t == "--" {
            operands = true;
            continue;
        }
        let long_value = |list: &[&str]| list.iter().any(|v| v.len() > 2 && t.strip_prefix(v).is_some_and(|r| r.starts_with('=')));
        let short_value = |list: &[&str]| list.iter().any(|v| v.len() == 2 && t.len() > 2 && t.starts_with(v));
        if a.named() {
            // A name joined to an option: only as a path's value (`--directory=%d`), one word.
            if !a.several() && (long_value(o.paths) || short_value(o.paths)) {
                continue;
            }
            return false;
        }
        if o.flags.contains(&t) || long_value(o.paths) || short_value(o.paths) || long_value(o.values) || short_value(o.values) {
            continue;
        }
        if o.paths.contains(&t) {
            if !args.get(k).is_some_and(value) {
                return false;
            }
            k += 1;
            continue;
        }
        if o.values.contains(&t) {
            if args.get(k).is_none_or(|v| v.named() || v.text.starts_with(['-', '+'])) {
                return false;
            }
            k += 1;
            continue;
        }
        let letters = if dashless { t } else { &t[1..] };
        if letters.starts_with('-') || letters.is_empty() {
            return false;
        }
        // Letters, the last of them perhaps one that takes the next word.
        let (body, last) = letters.split_at(letters.len() - letters.chars().last().map_or(0, char::len_utf8));
        if !body.chars().all(|c| o.letters.contains(c)) {
            return false;
        }
        if o.takes.contains(last) {
            takes = 1;
        } else if !o.letters.contains(last) {
            return false;
        }
    }
    takes == 0
}

/// printf: its format first, with only `%s` in it (ksh93's `%d` reads its value as arithmetic,
/// which runs `$(…)`), then the names.
fn printf(args: &[Word]) -> bool {
    args.first().is_some_and(|a| !a.named() && !a.text.starts_with('-') && a.text.split('%').skip(1).all(|r| r.is_empty() || r.starts_with(['s', '%'])))
}

/// macOS's `open -a App --args …` for a terminal: what follows `--args` is the terminal's.
fn open_terminal(args: &[Word]) -> bool {
    let Some(at) = args.iter().position(|a| a.text == "--args") else { return false };
    let (own, rest) = (&args[..at], &args[at + 1..]);
    let app = own.iter().zip(own.iter().skip(1)).find(|(o, _)| o.text == "-a" || o.text == "-na").map(|(_, v)| v);
    app.is_some_and(|v| !v.named() && TERMINALS.contains(&v.text.to_ascii_lowercase().as_str())) && options(&Opts { letters: "ng", values: &["-a", "-na"], ..BARE }, own, true) && terminal(&app.unwrap().text.to_ascii_lowercase(), rest)
}

/// A script of the user's as the first word (`python3 tool.py %f`): the names go to it.
fn script_first(name: &str, args: &[Word]) -> bool {
    // deno and bun: `run` and the script; Windows PowerShell's and R's first word is a command.
    let args = match kind(name).as_str() {
        "deno" | "bun" => match args.split_first() {
            Some((run, rest)) if run.text == "run" && !run.named() => rest,
            _ => return false,
        },
        "powershell" | "r" => return false,
        // PowerShell takes `/c` for `-Command`: only a script by its name.
        "pwsh" => return args.first().is_some_and(|a| !a.named() && !a.glob && a.text.to_ascii_lowercase().ends_with(".ps1") && !a.text.starts_with(['-', '/'])),
        _ => args,
    };
    args.first().is_some_and(|a| !a.named() && !a.glob && !a.text.starts_with(['-', '+']) && !STDIN_FILES.contains(&a.text.as_str()))
}

/// A terminal: a name only as the folder it opens in (`--working-directory=%d`, `-D %d`),
/// beside it only the options listed here. Any other word may be a command, or part of one
/// (`foot ssh host x --cwd %d`, `kitty +runpy … --cwd %d`, `gnome-terminal --command=…`).
fn terminal(name: &str, args: &[Word]) -> bool {
    const DIR: &[&str] = &["--cwd", "--working-directory", "--directory", "--workdir", "--working-dir", "--default-working-directory", "--cd"];
    const VALUES: &[&str] = &["--app-id", "--class", "--title", "--profile"];
    const FLAGS: &[&str] = &["--tab", "--window", "--new-tab", "--new-window", "--maximize", "--maximized", "--fullscreen", "--single-instance"];
    // A short option is the folder only for the terminals whose own it is: xterm's and urxvt's
    // `-d` is the display.
    let short: &[&str] = match kind(name).as_str() {
        "kitty" | "st" => &["-d"],
        "foot" | "footclient" => &["-D"],
        "rxvt" | "urxvt" => &["-cd"],
        _ => &[],
    };
    let args = match args.split_first() {
        Some((start, rest)) if name == "wezterm" && start.text == "start" => rest,
        _ => args,
    };
    let joined = |list: &[&str], t: &str| list.iter().any(|o| t.strip_prefix(o).is_some_and(|r| r.starts_with('=')));
    let mut words = args.iter();
    while let Some(a) = words.next() {
        let t = a.text.as_str();
        let one = |v: Option<&Word>, name: bool| v.is_some_and(|v| !v.several() && (name && v.held || !v.held && !v.text.starts_with(['-', '+'])));
        let known = if DIR.contains(&t) || short.contains(&t) {
            one(words.next(), true)
        } else if VALUES.contains(&t) {
            one(words.next(), false)
        } else {
            !a.several() && (joined(DIR, t) || !a.held && (joined(VALUES, t) || FLAGS.contains(&t)))
        };
        if !known {
            return false;
        }
    }
    true
}

/// Whether a command that a name comes into through a pipe takes it as data alone
/// (`ls %d | sort`), and not as code, a command, a list of names or an option.
fn reads_data(words: &[Word]) -> bool {
    let Some(p) = program_at(words) else { return false };
    let name = base(&words[p].text);
    !words[p].text.contains('/') && PIPE_DATA.contains(&name.as_str()) && opts(&name).is_some_and(|o| options(&o, &words[p + 1..], true))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines that run at once: a name only to a short list of programs, with the options known
    /// to run nothing.
    #[test]
    fn plain_lines_run_at_once() {
        for line in [
            "vim %f", "sh script.sh %f", "python3 tool.py %f", "python3.12 tool.py %f", "perl x.pl %f", "node x.js %f", "deno run x.ts %f", "php x.php %f",
            "sudo -u bob vim %f", "timeout 30 vim %f", "~/bin/x %f", "cp %s %d", "cp -t %d %s", "vim small_%f", "echo \"x %f y\"", "ls %d | sort", "flock /tmp/l vim %f", "env --ignore-environment vim %f", "sudo --preserve-env vim %f",
            "flock --shared l vim %f", "flock --timeout 5 l vim %f", "sudo --user=bob vim %f", "vim %f>log", "sort %f 2>err", "ls %d 2>&1 | sort", "vim %f 2>/dev/null",
            "grep sh %f", "grep -r make %d", "grep -f %f x", "rg make %f", "strace -o log vim %f", "exec -a x vim %f", "ls %d | grep sh", "ls %d | sort | uniq", "echo %f || echo no",
            "less %f", "tar czf x.tgz %s", "tar xf %f", "tar -xzf %f", "tar -xf %f -C %d", "unzip %f -d %d", "man %f", "ls %d | nice grep sh", "cat %f | bat -l sh",
            "ls %d | nice -n 5 sort", "ls %d | cut -d . -f 1", "ls %d | tr . _", "sha256sum -- %f", "shasum -a 256 -- %f", "sha256 -- %f", "cksum -a sha256 -- %f",
            "digest -v -a sha256 -- %f", "zip -r marked.zip %s", "nohup wezterm start --cwd %d >/dev/null 2>&1 &", "nohup foot --app-id x --working-directory=%d >/dev/null 2>&1 &",
            "open -a Terminal %d", "open -na Ghostty --args --working-directory=%d", "open -na WezTerm --args start --cwd %d", "nohup footclient -D %d >/dev/null 2>&1 &", "kitty --single-instance --directory %d", "gnome-terminal --tab --working-directory=%d",
            "mpv %f &", "printf '%%s\\n' %s", "vim %f; echo done", "rm -rf %d/%f", "cp -a %f %d", "chmod +x %f", "feh %f", "mpv %f", "zathura %f", "vim -R %f", "vim %f -R",
            "./script.sh %f", "~/bin/thumbs %s", "vim %f 2>/dev/null; echo done", "ptyxis --working-directory=%d", "kgx --working-directory=%d", "urxvt -cd %d", "date +%F",
            "vim ./*.txt", "tar cf ../out.tar ./*", "ls /tmp/*.log", "cat < %f", "sort %f > out.txt", "cat x | grep -c y | echo %f", "cat < %f | sort",
            "head -n 5 %f", "tail -f %f", "wc -l %s", "ls -la %d", "du -sh %d", "diff -u %f %d/x", "xdg-open %f", "notify-send done %f", "echo %f | wl-copy -n",
        ] {
            assert!(at_once_on(line, false), "{line}");
        }
    }

    /// Lines that ask first: outside the grammar, or a name that may reach code.
    #[test]
    fn lines_that_may_run_a_name_ask() {
        for line in [
            // The grammar: `$`, substitutions, quotes and escapes, groups, loops, here-documents.
            "vim \"$HOME/%f\"", "echo $(cat %f)", "echo `cat %f`", "vim \\%f", "(vim %f)", "{ vim %f; }", "for f in %s; do vim \"$f\"; done", "cat <<EOF\n%f\nEOF", "vim %f # x",
            "vim '%f'", "echo %f\nsh", "vim %f |& cat", "vim %f &> x", "cat <(ls %d)", "tee >(sh) < %f", "f() { vim \"$1\"; }; f %f", "case %f in a) ;; esac",
            "x=%f; vim x", "FILE=%f make", "vim %f |", "vim %f &&", "vim %f ;; x", "if true; then vim %f; fi", "! vim %f", "[[ %f ]]", "time vim %f | sh",
            // Shells with `-c`, whatever the code: the words after it reach it too.
            "sh -c %f", "sh -c \"vim %f\"", "sh -c 'vim \"$1\"' _ %f", "sh -c 'vim \"$@\"' _ %s", "bash -x -c 'vim \"$1\"' _ %f", "sh -ec 'vim \"$1\"' _ %f",
            "sh -c 'find \"$@\"' _ . -exec sh -c %f ';'", "sh -c 'vim \"$@\"' _ -c %f", "sh -c 'man \"$@\"' _ -P %f ls", "sh -c 'tar \"$@\"' _ -xf a.tar --to-command %f",
            "sh -c -- %f", "sh -c -x %f", "sh +x x.sh %f", "env sh -c -- %f", "sh %f", "sh -s %f", "bash -o posix x.sh %f",
            // Programs that run what they are given, and programs not known.
            "eval %f", "eval vim %f", "python3 -c %f", "python3 -m timeit %f", "python3 -i tool.py %f", "perl -e 'print' %f", "deno eval %f", "powershell x %f", "pwsh -Command %f",
            "xargs vim %f", "watch %f", "ssh host %f", "su -c %f", "parallel vim ::: %s", "find %d -exec sh -c %f ';'", "find %d -name x", "find . -name %f", ". %f", "source %f",
            "exec %f", "command %f", "builtin %f", "printf -v %f x", "printf %f", "test -v %f", "[ -v %f ]", "read x %f", "declare %f", "let %f", "trap %f EXIT", "xterm -e %f",
            "xterm -e vim %f", "tmux new-window vim %f", "sqlite3 %f .tables", "m4 %f", "bc %f", "x %f", "mytool %f", "/usr/local/bin/mytool %f", "soffice %f", "kak %f",
            "awk '{print}' %f", "sed 's/a/b/' %f", "sed -e 's/a/b/' %f", "ls %d | awk -F . '{print $1}'", "ls %d | cpio -pdm .", "7z x %f -o%d", "jq . %f",
            // Fixed options or `+…` words beside a name: the program may run them through a
            // shell with the name in (`vim -c '!chmod +x %%' %f`).
            "vim -c 'silent !chmod +x %%' %f", "vim '+!wc %%' %f", "less '+!wc %%' %f", "emacs --eval '(shell-command (buffer-file-name))' %f", "feh -A 'gimp %%f' %f",
            "feh --info 'echo %%f' %f", "vim -c %f", "vim +%f", "vim --cmd %f", "less +%f", "emacs --eval %f", "emacs -nw %f", "mpv --fs %f", "mpv --sub-file=%f x",
            "man -P %f x", "rg --pre %f x", "rg --pre=%f x", "ag --pager %f x", "less -k %f x", "less --lesskey-content %f x", "highlight --plug-in %f x", "xz --files %f",
            "zstd --filelist %f", "sort --files0-from %f", "sort --files0-from=%f", "sort --compress-program %f", "file -f %f", "bat --pager %f x", "zip -TT %f x.zip y",
            "tar -I %f -cf x.tgz y", "tar cIf %f x y", "tar --to-command=%f -xf x", "tar -cf x.tar -T %f", "tar cTf %f out.tar", "tar -cTf %f out.tar", "tar -c --files-from=%f -f x.tar",
            "tar %f x", "tar cfz x.tgz %s", "open -a %f x", "open -na %f", "cp -t %d -S x %f",
            // git and make run what the folder holds (`.git/config`'s `core.fsmonitor`, a
            // Makefile): with a name they ask, wherever the name stands.
            "make -f %f", "make -C %d", "make -C %d test", "make -C %d -j8", "make -j -C %d", "git commit -m \"Update %f\"", "git commit -m make %f", "git log -- %f",
            "git -C %d status", "git add %f", "git diff -- %f", "git --literal-pathspecs checkout -- %f", "git --literal-pathspecs clean -fdx %d", "git -C %f/%d log",
            "git checkout %f", "git checkout -- %f", "git restore %f", "git reset %f", "git rm %f", "git clean -fdx %d", "git mv %f x", "git stash push -- %f", "git -c %f log",
            "git config core.pager %f", "git grep -O %f x", "git rebase -x %f", "git difftool -x %f", "git submodule foreach %f", "git log --ext-diff %f",
            // make: a name as a target or a variable.
            "make %f", "make X=%f", "strace make %f", "make -C %d %f", "make --file=%f", "make -f %s", "make -C %s",
            // `%s` is one word per marked file: as an option's value, a joined value or a
            // redirection's target, the second would be a word of its own (`foot -D %s` with
            // a `run.sh` marked runs it).
            "foot -D %s", "kitty -d %s", "wezterm start --cwd %s", "foot --working-directory=%s", "sort -o %s x", "tar cf %s x", "tar czf %s", "tar -xf x -C %s",
            "unzip x -d %s", "grep -f %s x", "cp -t %s x", "mv -t %s x", "sort --output=%s x", "vim %f > %s", "sort < %s", "echo x >> %s", "open -na WezTerm --args start --cwd %s",
            "cp %f -t%s", "git -C %s status",
            // `~` in quotes is no home folder: `"~/bin/x"` is `./~/bin/x`, in the folder.
            "\"~/bin/x\" %f", "'~'/bin/x %f", "\"~/\"* %f", "vim \"~/\"*",
            // Wrappers.
            "firejail sh -c %f", "chronic xargs vim %f", "nice sh -c %f", "sudo -s %f", "sudo -i %f", "sudo -X vim %f", "sudo %f", "env %f", "env -S %f", "env X=%f vim",
            "timeout %f vim", "flock -c %f l", "flock %f vim", "nice -n %f vim", "exec -a %f vim",
            // After a name, only a program that reads no file (`sort -o x %f; sh x`).
            "echo %f > x | sh x", "echo %f | tee x | sh x", "echo %f | sh script.sh", "ls %d | python3 tool.py", "sort -o x %f; sh x", "uniq %f out; sh out", "cp %f %f.bak; vim %f",
            "cd %d && make", "echo %f || sh -c 'echo no'", "cat %f > /tmp/x; sh /tmp/x", "echo %f >> x && sh x", "echo %f | tee /tmp/x; sh /tmp/x", "ls %d > list; xargs rm < list",
            "vim %f 2>log; sh log",
            // Pipes to what reads its input as code, a command, a list of names or an option.
            "echo %f | sh", "echo %f | bash -x", "echo %f | python3", "echo %f | xargs rm", "ls %d | tar -T - -cf x.tar", "echo %f | sed 's/x/y/e'", "echo %f | awk '{system($0)}'",
            "echo %f | sqlite3 x.db", "echo %f | vim -es", "echo %f | sudo -s grep x", "echo %f | sh -c 'cat'", "echo %f | sort --compress-program=sh", "echo %f | fzf --preview 'cat {}'",
            "echo %f | cat | sh", "echo %f | while read f", "echo %f | x", "echo %f | nice", "echo %f | rg --pre sh x", "echo %f | sort --files0-from=-", "ls %d | cpio -o > a",
            // Commands that run beside the name: in the background, or in its pipeline.
            "sh x & echo %f > x", "sh x & vim %f", "tail -f x | sh | echo %f > x", "sh x | echo %f > x", "tail -f x | sh | vim %f",
            // Patterns: a name in one, or one not starting with a path.
            "sort *%f", "vim %f*", "cat ?%f", "tar cf ../out.tar *", "tar czf ../%f.tgz *", "vim *.txt", "ls ../*", "rm -- x*",
            // A file named by a placeholder read as input, or written and read after.
            "sh < %f", "xargs rm < %f", "echo x > %f; cat x", "echo x > %f; sh %f",
            // Terminals: a short option is a folder only for the terminal whose own it is, and no command.
            "xterm -d %d", "urxvt -d %d", "alacritty -D %d", "kitty -d %d -e x", "gnome-terminal --working-directory=%d -- sh",
            // Exact names: a program by another name is not one known.
            "vim1 %f", "Sort %f", "VIM %f", "open3 %f", "SH x.sh %f", "sh9 x.sh %f", "Python3 x.py %f",
            // printf with a name: only `%s` (ksh93 reads `%d` as arithmetic).
            "printf '%%d\\n' %f", "printf '%%5.2f' %f",
            // A pattern stands for names as `%s` does (`make ./*` with a file `X:=$(shell …)`).
            "perl -ne 'print' ./*", "perl -pe 's/a/b/' ./*", "make ./*", "make -n ./*", "sh ./*", "python3 ./*", "find ./* -delete", "tar xf ./*", "sort -o ./* x",
            // Code kept for later, after the name is in.
            "trap 'sh x' EXIT; echo %f > x", "trap 'sh ./log' 0; ls %f > log", "eval echo hi; vim %f", "set -e; vim %f",
            "! trap 'sh x' EXIT; echo %f > x", "time trap 'sh x' EXIT; echo %f > x", "nice trap 'sh x' EXIT; echo %f > x", "nohup trap 'sh x' EXIT; echo %f > x",
            "if trap 'sh x' EXIT; then echo %f > x; fi", "while trap x 0; do vim %f; done", "PATH=.; vim %f", "x=1; vim %f", "time vim %f", "sudo -u bob eval x; vim %f",
            "readonly x; vim %f", "declare -x x; vim %f", "typeset x; vim %f", "local x; vim %f", "unset x; vim %f", "unalias vim; vim %f",
            // After a name or in its pipe, a program by its path is not the one known.
            "vim %f; ./echo", "echo %f > x; /tmp/evil/sleep 1", "echo %f | ./sort",
            // A value that reads as an option, or a fixed option after `--`.
            "head -n -x %f", "mplayer -- -x %f", "less -- +cmd %f", "unzip -o %f", "strings -d --anything %f",
        ] {
            assert!(!at_once_on(line, false), "{line}");
        }
    }

    /// The shapes the rule before this one left out (#1938): each asks.
    #[test]
    fn shapes_once_left_open_ask() {
        for line in [
            // A name run as a program, with no `./`.
            "git bisect run %f", "strace %f", "pkexec %f", "kitty %f", "gnome-terminal -- %f", "coproc %f", ">log coproc %f",
            // Terminals that run code, or read their command again.
            "kitty +runpy %f", "kitty +runpy 'import x' --directory %d", "kitty @ launch %f", "kitty @ launch --cwd %d sh", "gnome-terminal --command=\"vim %f\"",
            "xfce4-terminal --command=\"vim %f\"", "mate-terminal --command=\"vim %f\"", "lxterminal --command=\"vim %f\"", "terminator --command=\"vim %f\"",
            "gnome-terminal -x vim %f", "xfce4-terminal -x vim %f", "mate-terminal -x vim %f", "lxterminal -e \"vim %f\"", "terminator -x vim %f",
            "terminator --comm=x --working-directory=%d", "terminator -ex --working-directory=%d", "foot ssh host echo --cwd %d", "foot -D %d vim", "kitty -o shell=x -d %d",
            "wezterm start --cwd %d -- vim", "wezterm cli spawn --cwd %d vim", "open -na kitty --args +runpy x --directory %d", "footclient -D %d 100%%", "foot --title %d",
            // A name written to a file and read back.
            "echo %f > list; sh list", "echo %f | tee list; sh list", "echo %f | sort -o list; sh list", "echo %f | tee list && xargs rm < list",
            // The folder's own name, unquoted.
            "cd %d; ls $PWD", "cd %d && ls $(pwd)", "cd %d; sh -c 'ls $PWD'", "cd %d; ls `pwd`", "eval ls $PWD",
            // Once misread: braces, `%%` in an expansion, a `\` in a program's name.
            "{perl,x.pl} %f", "vim {%f,x}", "v=a.b; echo ${v%%.*} %f", "s\\h -c %f", "x\\args vim %f",
            // Fixed code that reads its input.
            "echo %f | sh -c 'exec sh'", "sh -c 'exec sh' < %f",
            // Expansions and operators of ksh, which is `sh` on some systems.
            "echo ${ cat %f;}", "echo $((%f))", "vim %f |&", "vim ~(E)%f", "vim @(%f)", "x[%f]=1 vim y", "vim %f >;x", "vim %f >&p", "vim {fd}>%f",
            // Harmless, and refused before: they run after the question.
            "rsync -e ssh %s host:", "perl -MFile::Basename -e 'print basename $ARGV[0]' %f", "perl -pe \"s/a/b/\" %f", "gcc $CFLAGS -c %f", "sudo -uadmin cmd %f",
        ] {
            assert!(!at_once_on(line, false), "{line}");
        }
        for line in ["ls %d | nice -n 5 grep sh", "sudo -uadmin vim %f"] {
            assert!(at_once_on(line, false), "{line}");
        }
    }

    /// cmd.exe's lines: `%d` is `.`, and what may shift the quotes of a name asks.
    #[test]
    fn windows_lines() {
        for line in [
            "certutil -hashfile %f SHA256", "git status", "vim %f", "notepad %f", "type %f", "python tool.py %f", "tar czf x.tgz %s", "vim small_%f", "tar -xf %f -C C:\\out",
            "copy a b & vim %f", "echo %f > \"my list.txt\"", "wt -d %d", "code \"%d\"", "start \"\" cmd", "code %d", "make -C %d", "sh x.sh", "C:\\bin\\x.exe /a", "powershell -Command Get-Date",
            "vim %f 2>&1", "echo %f || echo no", "\"C:\\Program Files\\x\\x.exe\" -a", "vim %f && echo done",
        ] {
            assert!(at_once_on(line, true), "{line}");
        }
        for line in [
            "powershell -Command Get-Item %f", "powershell -c %f", "pwsh -Command %f", "cmd /c vim %f", "cmd /c %f", "start \"\" %f", "call vim %f", "explorer %f", "wsl vim %f",
            // The quotes around a name.
            "vim a\\%f", "vim \\%f", "vim \"a\\\" %f", "vim \"a\"\"b\" %f", "vim \"a\"%f", "vim %f\"a\"", "vim %f%f", "vim %f%s", "vim \"%f\"", "vim \\\"a %f", "vim 'a' %f",
            // cmd.exe's own signs, and a variable.
            "vim ^%f", "echo %%PATH%% %f", "cd %%CD%%", "cd %CD%", "explorer %CD%", "tar -czf %CD%.tgz %s", "echo %PATH% %f", "echo 100% & vim %f", "code \"%CD%\"", "echo %f | sort", "dir | sort", "vim %f; x", "for %%i in (%s) do x", "if exist %f vim %f", "@vim %f",
            // Options and programs with `/`, shells, scripts by path, patterns.
            "sort /o x %f", "x/vim %f", "./x.bat %f", ".\\x.bat %f", "~/x %f", "nice ./x %f", "bash x.sh %f", "sh x.sh %f", "nice bash x.sh %f", "vim *.txt", "vim ./*.txt",
            // After a name, and an unknown program.
            "echo %f > x.bat & x.bat", "echo %f > x.bat && x", "mytool %f", "certutil -decode %f x", "VIM %f", "make -f %f", "git add %f", "vim -c x %f", "copy %f x",
        ] {
            assert!(!at_once_on(line, true), "{line}");
        }
    }

    /// The dialog shows every character of a name: a line break, an escape or a direction mark
    /// cannot hide what follows.
    /// (Unix: Windows quotes with `"`.)
    #[cfg(unix)]
    #[test]
    fn the_shown_command_hides_nothing() {
        // `vim %f` with the name in its variable.
        let name = |n: &str| {
            let line = crate::tools::Line { cmd: "vim \"${COXSWAIN_0}\"".into(), env: vec![("COXSWAIN_0".into(), n.into())], ask: true };
            shown(&line)
        };
        assert_eq!(name("a\nb\u{1b}[2Jc\u{202e}d"), "vim 'a\\u{a}b\\u{1b}[2Jc\\u{202e}d'");
        assert_eq!(name("ü 日本"), "vim 'ü 日本'");
        // A name's own `\u{a}` never looks like an escaped line break, and every `\` of a name
        // shows doubled, so no two names look alike: `\` with a line break, `\\u{a}`, `\u{a}`.
        assert_eq!(name("a\\u{a}b\nc"), "vim 'a\\\\u{a}b\\u{a}c'");
        assert_eq!(name("\\\n"), "vim '\\\\\\u{a}'");
        assert_ne!(name("\\\n"), name("\\\\u{a}"));
        assert_ne!(name("\\\\u{a}"), name("\\u{a}"));
        assert_eq!(name("a\\b"), "vim 'a\\\\b'");
        assert_eq!(name("a\u{2028}b\u{2029}c\u{200b}d\u{feff}e\u{e0041}f\u{a0}g\u{e000}"), "vim 'a\\u{2028}b\\u{2029}c\\u{200b}d\\u{feff}e\\u{e0041}f\\u{a0}g\\u{e000}'");
        // The entry's own text keeps its `\` (`printf '%s\n'`); only its `\u{` is doubled.
        let own = crate::tools::Line { cmd: "printf 'a\\n' \"${COXSWAIN_0}\"\n".into(), env: vec![("COXSWAIN_0".into(), "x".into())], ask: true };
        assert_eq!(shown(&own), "printf 'a\\n' x\\u{a}");
    }

    /// A byte that is no valid text is shown as its number: such a name looks like no other.
    #[cfg(unix)]
    #[test]
    fn the_shown_command_tells_a_broken_name() {
        use std::os::unix::ffi::OsStrExt;
        let name = |n: &[u8]| {
            let mut line = crate::tools::Line { ask: true, ..Default::default() };
            line.cmd = format!("vim {}", line.var(std::ffi::OsStr::from_bytes(n)));
            shown(&line)
        };
        assert_eq!(name(b"a\xff b"), "vim 'a\\xff b'");
        assert_eq!(name(b"a\xc3'\n"), "vim 'a\\xc3'\\\\''\\u{a}'");
        assert_eq!(name(b"\\xff"), "vim '\\\\xff'");
        assert_eq!(name("a\u{fffd}b".as_bytes()), "vim 'a\u{fffd}b'");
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
            assert!(at_once_on(line, false), "{line}");
        }
    }
}

