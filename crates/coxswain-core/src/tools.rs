//! Programs installed on the machine that Coxswain can use: found the way `which` finds them
//! (plus the folders their installers use off PATH), and run with a time limit.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Where installers put these outside PATH.
fn extra_paths(program: &str) -> Vec<PathBuf> {
    let v: &[&str] = match program {
        "soffice" if cfg!(target_os = "macos") => {
            &["/Applications/LibreOffice.app/Contents/MacOS/soffice"]
        }
        "soffice" if cfg!(windows) => &[r"C:\Program Files\LibreOffice\program\soffice.exe"],
        "tesseract" if cfg!(windows) => &[r"C:\Program Files\Tesseract-OCR\tesseract.exe"],
        "7z" if cfg!(windows) => &[r"C:\Program Files\7-Zip\7z.exe"],
        // Its installer adds nothing to PATH; `openscad.com` is the one for the command line.
        "openscad" if cfg!(windows) => &[r"C:\Program Files\OpenSCAD\openscad.com", r"C:\Program Files\OpenSCAD (Nightly)\openscad.com"],
        // KiCad's installers put kicad-cli on no PATH either.
        "kicad-cli" if cfg!(windows) => &[r"C:\Program Files\KiCad\9.0\bin\kicad-cli.exe"],
        "kicad-cli" if cfg!(target_os = "macos") => &["/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli"],
        "openscad" if cfg!(target_os = "macos") => &["/Applications/OpenSCAD.app/Contents/MacOS/OpenSCAD"],
        _ => &[],
    };
    v.iter().map(PathBuf::from).collect()
}

/// A program on PATH (or in its usual install folder), like `which`.
pub fn which(program: &str) -> Option<PathBuf> {
    let names = if cfg!(windows) {
        vec![
            format!("{program}.exe"),
            format!("{program}.cmd"),
            format!("{program}.bat"),
        ]
    } else {
        vec![program.to_string()]
    };
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        // An empty or relative entry would find the program in the working folder.
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .chain(extra_paths(program))
        .chain(
            flatpak()
                .into_iter()
                .flat_map(|_| ["usr/bin", "usr/local/bin"])
                .map(|d| Path::new(HOST).join(d).join(program)),
        )
        .find(|p| p.is_file())
}

/// podman or docker, as `[preview] container` allows: its name and where it is.
pub fn container_runtime(cfg: &crate::config::PreviewConfig) -> Option<(&'static str, PathBuf)> {
    let order: &[&'static str] = match cfg.container.as_str() {
        "off" => &[],
        "podman" => &["podman"],
        "docker" => &["docker"],
        _ => &["podman", "docker"],
    };
    order.iter().find_map(|&r| which(r).map(|p| (r, p)))
}

/// The bytes of the container image named exactly `image`, when the runtime `rt` has it.
pub fn image_size(rt: &Path, image: &str) -> Option<u64> {
    image_size_within(rt, image, IMAGE_SIZE_LIMIT)
}

/// How long `image_size` waits. Long: podman holds its storage lock while it writes a large
/// layer, and a size not known reads as an image not there (pulled again, forgotten). It only
/// keeps a runtime stuck on a stale lock from holding the thread for ever.
const IMAGE_SIZE_LIMIT: Duration = Duration::from_secs(300);

fn image_size_within(rt: &Path, image: &str, limit: Duration) -> Option<u64> {
    let mut c = command(rt);
    c.args(["image", "inspect", "--format", "{{.Size}}", image]);
    let out = capture_aside(c, limit, 4096).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().parse().ok())
        .flatten()
}

/// How long a quick question to podman or docker may take (whether it runs rootless, stopping
/// a container): one stuck on a stale lock would hold its thread for ever.
pub const ASK_RUNTIME: Duration = Duration::from_secs(15);

/// `capture` of a program that is not the file this thread reads: its time limit is not noted
/// as that file taking too long (`took_too_long`), and what was noted before stays.
pub fn capture_aside(c: Command, timeout: Duration, max: u64) -> std::io::Result<std::process::Output> {
    let before = took_too_long();
    let out = capture(c, timeout, max);
    let _ = took_too_long();
    if before {
        note_too_long();
    }
    out
}

/// The app id when Coxswain runs in a Flatpak. The host's programs are then seen under
/// `/run/host` (`--filesystem=host`), and run there with `flatpak-spawn --host`.
pub fn flatpak() -> Option<&'static str> {
    static ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        std::env::var("FLATPAK_ID")
            .ok()
            .filter(|_| Path::new("/.flatpak-info").is_file())
    })
    .as_deref()
}

/// Where a Flatpak sees the host's `/usr`.
const HOST: &str = "/run/host";

/// In a Flatpak, a program `which` found on the host: its path there.
fn host_path(program: &Path) -> Option<PathBuf> {
    flatpak()?;
    Some(Path::new("/").join(program.strip_prefix(HOST).ok()?))
}

/// `program` on the host, from inside the Flatpak. With `watch` it stops when Coxswain's side
/// of it is stopped (a time limit), else it may outlive the app (an editor).
fn on_host(program: &std::ffi::OsStr, watch: bool) -> Command {
    let mut c = Command::new("flatpak-spawn");
    c.arg("--host");
    if watch {
        c.arg("--watch-bus");
    }
    c.arg(program);
    c
}

/// A program the user asked for (the editor, a shell command, a script): in a Flatpak it runs
/// on the host, where the user's programs and terminal are.
pub fn user_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    if flatpak().is_some() {
        on_host(program.as_ref(), false)
    } else {
        command(program)
    }
}

/// A command line Coxswain builds (F2's entries, the viewer and editor, a program run with
/// Enter, a git tool), its file names put in by `word`, and the values it names on Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub cmd: String,
    /// On Windows, the values the line names as `%COXSWAIN_n%`.
    pub env: Vec<(String, String)>,
}

impl From<String> for Line {
    fn from(cmd: String) -> Line {
        Line { cmd, env: vec![] }
    }
}

/// Whether a place in a command line is inside quotes, as `quoting` finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quoted {
    No,
    /// In `'…'`, or in bash's `$'…'`.
    Single,
    Double,
    /// The character after an escaping `\` (sh) or `^` (cmd.exe).
    Escaped,
}

/// For each byte of `line`, how the shell reads it. sh (`single`): `'…'`, `"…"`, bash's
/// `$'…'`, a `\` escaping the next character outside single quotes, `$(…)` and `` `…` `` reading
/// as a line of their own (so `"$(basename "%f")"` is outside quotes at `%f`), and a `#` that
/// starts a word making the rest of its line a comment. cmd.exe: only `"…"`, a `^` escaping the
/// next character outside them. A quote that closes counts as inside.
pub fn quoting(line: &str, single: bool) -> Vec<Quoted> {
    #[derive(Clone, Copy, PartialEq)]
    enum Frame {
        Plain,
        Single,
        Ansi,
        Double,
        Subst,
        Tick,
    }
    let mut at = Vec::with_capacity(line.len());
    let mut stack = vec![Frame::Plain];
    let (mut escaped, mut comment, mut prev) = (false, false, ' ');
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        let f = *stack.last().unwrap_or(&Frame::Plain);
        let shown = if escaped {
            Quoted::Escaped
        } else {
            match f {
                Frame::Single | Frame::Ansi => Quoted::Single,
                Frame::Double => Quoted::Double,
                _ => Quoted::No,
            }
        };
        at.extend(std::iter::repeat_n(shown, c.len_utf8()));
        let open = matches!(f, Frame::Plain | Frame::Subst | Frame::Tick);
        if escaped {
            escaped = false;
        } else if comment {
            comment = c != '\n';
        } else if !single {
            match (f, c) {
                (Frame::Plain, '^') => escaped = true,
                (Frame::Plain, '"') => stack.push(Frame::Double),
                (Frame::Double, '"') => drop(stack.pop()),
                _ => {}
            }
        } else {
            match c {
                '\\' if f != Frame::Single => escaped = true,
                '\'' if open => stack.push(Frame::Single),
                '\'' if matches!(f, Frame::Single | Frame::Ansi) => drop(stack.pop()),
                '"' if open => stack.push(Frame::Double),
                '"' if f == Frame::Double => drop(stack.pop()),
                '$' if (open || f == Frame::Double) && it.peek() == Some(&'(') => {
                    stack.push(Frame::Subst);
                    at.push(shown);
                    it.next();
                }
                '$' if open && it.peek() == Some(&'\'') => {
                    stack.push(Frame::Ansi);
                    at.push(shown);
                    it.next();
                }
                ')' if f == Frame::Subst => drop(stack.pop()),
                '`' if f == Frame::Tick => drop(stack.pop()),
                '`' if open || f == Frame::Double => stack.push(Frame::Tick),
                '#' if open && (prev.is_whitespace() || ";|&()".contains(prev)) => comment = true,
                _ => {}
            }
        }
        prev = c;
        if stack.is_empty() {
            stack.push(Frame::Plain);
        }
    }
    at
}

/// `line` (read by sh) with each `placeholder` replaced by `word`, a word quoted by
/// `config::quote`. Inside the line's own quotes they are closed before it and opened again
/// after, so it stays the one word it is: in `"…"` sh would run the `$(…)` in `'$(…)'`.
pub fn put(line: &str, placeholder: &str, word: &str) -> String {
    let quoting = quoting(line, true);
    let (mut out, mut last) = (String::with_capacity(line.len()), 0);
    for (i, _) in line.match_indices(placeholder) {
        out += &line[last..i];
        match quoting[i] {
            Quoted::No => out += word,
            // `\` and a line break are no character at all to sh: the `\` escapes no quote.
            Quoted::Escaped => out += &format!("\n{word}"),
            Quoted::Single => out += &format!("'{word}'"),
            Quoted::Double => out += &format!("\"{word}\""),
        }
        last = i + placeholder.len();
    }
    out + &line[last..]
}

/// A placeholder (`%f`, `%d`, `%s`) of an F2 entry on Unix, as `names` finds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Name {
    /// Its byte offset in the template.
    pub at: usize,
    /// Inside the template's own `"…"`: there it goes in as `${COXSWAIN_n}`, already quoted.
    pub double: bool,
    /// Where the shell, or the program the entry names, would read a file's name as code.
    pub refused: bool,
}

/// Programs that read what they are given as a command line of their own, or run it through a
/// shell: no name goes to them (#1816).
const REREADERS: &[&str] = &[
    "read", "declare", "typeset", "local", "readonly", "export", "mapfile", "readarray", "xargs", "gxargs", "watch", "ssh", "su", "sg", "at", "batch", "parallel", "eval", "trap", "alias", "let",
    "busybox", "runuser", "chroot", "systemd-run", "tmux", "screen",
];
/// Programs that read what comes in through a pipe as code, or as names that may be options:
/// a name written into a pipe to one of them is refused (#1871). Shells and interpreters only
/// when they have no script or code of their own to run (`sh`, `python3 -`); the others always.
const PIPE_CODE: &[&str] = &[
    "perl", "python", "pypy", "ruby", "node", "nodejs", "bun", "deno", "php", "lua", "luajit", "tclsh", "wish", "osascript", "pwsh", "powershell", "rscript", "r", "julia",
    "guile", "nu", "elvish", "xonsh",
];
const PIPE_COMMANDS: &[&str] = &[
    "sqlite", "sqlite3", "m4", "bc", "dc", "psql", "mysql", "mariadb", "ed", "ex", "gdb", "ftp", "lftp", "sftp", "crontab", "irb", "gnuplot", "octave", "ghci", "expect", "mail", "mailx",
];
/// Programs that take what comes in through a pipe as data alone: a shell's name among their
/// words is a pattern or a file (`ls %d | grep sh`).
const PIPE_DATA: &[&str] = &[
    "grep", "egrep", "fgrep", "rg", "ag", "sort", "uniq", "head", "tail", "wc", "cut", "tr", "cat", "tac", "less", "more", "most", "column", "nl", "fold", "fmt", "rev", "tee",
    "od", "hexdump", "xxd", "base64", "sha256sum", "sha1sum", "md5sum", "b2sum", "cksum", "shasum", "jq", "fzf", "wl-copy", "xclip", "xsel", "pbcopy", "lp", "lpr", "awk",
    "gawk", "mawk", "nawk", "sed", "gsed", "gzip", "xz", "bzip2", "zstd", "iconv", "paste", "comm", "join", "expand", "unexpand", "strings", "bat", "batcat", "highlight",
];
/// What reads the pipe when named as a file.
const STDIN_FILES: &[&str] = &["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"];
/// Options whose value a program runs through a shell, reads as code or runs as a program
/// (`man -P`, `vim -c`, `emacs --eval`, `rg --pre`): a name there is refused (#1871). A long
/// option counts shortened too (`--eva`), and with its value joined (`--eval=…`, `-P…`).
const VALUE_RUNS: &[(&[&str], &[&str])] = &[
    (&["man"], &["-P", "--pager"]),
    (&["rg"], &["--pre", "--hostname-bin"]),
    (&["sort", "gsort"], &["--compress-program"]),
    (&["tar", "gtar", "bsdtar"], &["-I", "-F", "--use-compress-program", "--to-command", "--info-script", "--new-volume-script", "--rsh-command", "--rmt-command", "--checkpoint-action"]),
    (&["zip"], &["-TT", "--unzip-command"]),
    (&["bat", "batcat"], &["--pager"]),
    (&["scp", "sftp"], &["-S", "-o"]),
    (&["rsync"], &["-e", "--rsh", "--rsync-path"]),
    (&["git"], &["-c", "-x", "--extcmd", "--exec", "--upload-pack", "--receive-pack", "--config-env", "-O", "--open-files-in-pager"]),
    (&["entr"], &["-s"]),
    (&["nix-shell"], &["--run", "--command"]),
    (&["psql"], &["-c", "--command"]),
    (&["mysql", "mariadb"], &["-e", "--execute", "--init-command"]),
    (&["sqlite"], &["-cmd", "--cmd"]),
    (&["gdb"], &["-ex", "-iex", "--eval-command", "--init-eval-command"]),
    (&["gnuplot"], &["-e"]),
    (&["dc"], &["-e", "--expression"]),
    (&["r", "julia"], &["-e", "--eval", "-E", "--print"]),
    (&["vim", "nvim", "vi", "gvim", "view", "vimdiff", "nvi", "rvim", "gview", "ex"], &["-c", "--cmd", "--remote-send", "--remote-expr"]),
    (&["emacs", "xemacs"], &["--eval", "--execute", "-eval", "-execute", "--funcall", "-funcall", "-f"]),
    (&["emacsclient"], &["-e", "--eval", "-a", "--alternate-editor"]),
];
const SHELLS_RUN: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "mksh", "oksh", "pdksh", "yash", "ash", "fish", "csh", "tcsh"];
const TERMINALS_RUN: &[&str] = &[
    "xterm", "uxterm", "rxvt", "urxvt", "gnome-terminal", "mate-terminal", "xfce4-terminal", "lxterminal", "terminator", "x-terminal-emulator", "konsole",
    "alacritty", "kitty", "foot", "wezterm", "st", "tilix", "sakura", "qterminal", "terminology", "ghostty", "cool-retro-term",
];

/// One word of a command of the template: its text without quotes, as written, and the
/// placeholders in it (indices into `names`' list).
#[derive(Clone, Default)]
struct RuleWord {
    /// Whether it holds an unquoted `<` or `>`: a redirection.
    redir: bool,
    text: String,
    raw: String,
    names: Vec<usize>,
}

/// The placeholders of the F2 entry `line` (Unix), and whether one of them is a command's
/// program (`%f`, `timeout 30 %f`), where `expand` makes it a path. A name is refused inside
/// `'…'` or after `\`; inside `$(…)`, `` `…` ``, `<(…)` or `>(…)`; in or after a here-document
/// or here-string; as code for a shell (`sh -c "…%f…"`), `eval` or an interpreter (`perl -e`,
/// `python -c`, `node -e`, an awk or sed script); anywhere on a command of `xargs`, `watch`,
/// `ssh`, `su`, `sudo -s`/`-i`, `find -exec`, `env -S`, `at`, `batch` or `parallel`; and as a
/// terminal's one word after `-e`. Elsewhere it runs: the program gets it as one word, and one
/// that runs its arguments runs it.
pub fn names(line: &str) -> (Vec<Name>, bool) {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut names = Vec::new();
    let (mut single, mut ansi, mut double, mut esc, mut heredoc, mut lost) = (false, false, false, false, false, false);
    // Open substitutions (`(` or `` ` ``), each with whether it opened inside `"…"`.
    let mut stack: Vec<(char, bool)> = Vec::new();
    let (mut commands, mut words, mut word, mut open): (Vec<Vec<RuleWord>>, Vec<RuleWord>, RuleWord, bool) = (vec![], vec![], RuleWord::default(), false);
    // For each command, whether a `|` hands what it writes to the next one.
    let mut pipes: Vec<bool> = vec![];
    // The last character was a `|` that ends a command (so the next `|` makes `||`); and
    // whether a `case`'s pattern is being read, where `|` separates patterns (`sh|bash)`).
    let (mut bar, mut pattern, mut in_case) = (false, false, false);
    // A `|` read as a pattern separator whose `)` has not come yet.
    let mut open_pattern = false;
    let end = |words: &mut Vec<RuleWord>, word: &mut RuleWord, open: &mut bool| {
        if *open || !word.raw.is_empty() {
            words.push(std::mem::take(word));
        }
        *open = false;
    };
    let (mut plain_dollar, mut substitution, mut last_op) = (false, false, false);
    let mut k = 0;
    while k < chars.len() {
        let dollar_before = std::mem::take(&mut plain_dollar);
        let bar_before = std::mem::take(&mut bar);
        let op_before = std::mem::take(&mut last_op);
        let (at, c) = chars[k];
        let next = chars.get(k + 1).map(|n| n.1);
        if c == '%' {
            match next {
                Some('%') => {
                    word.text.push_str("%%");
                    word.raw.push_str("%%");
                    esc = false;
                    k += 2;
                    continue;
                }
                Some(p @ ('f' | 'd' | 's')) => {
                    word.names.push(names.len());
                    names.push(Name { at, double: double && stack.is_empty(), refused: single || esc || heredoc || !stack.is_empty() });
                    word.text.push('%');
                    word.text.push(p);
                    word.raw.push('%');
                    word.raw.push(p);
                    esc = false;
                    k += 2;
                    continue;
                }
                _ => {}
            }
        }
        word.raw.push(c);
        k += 1;
        if esc {
            esc = false;
            // `\` before a line break: neither is there, the word goes on.
            if c == '\n' {
                word.raw.pop();
                word.raw.pop();
            } else {
                word.text.push(c);
            }
            continue;
        }
        if single {
            match c {
                '\\' if ansi => esc = true,
                '\'' => (single, ansi) = (false, false),
                _ => word.text.push(c),
            }
            continue;
        }
        if c == '$' && !double {
            plain_dollar = true;
        }
        // An unquoted `<` or `>` (not `<(`, `>(`) makes the word a redirection. It ends the
        // word before it (`sh>log`), but for a descriptor's number or bash's `{fd}`.
        if matches!(c, '<' | '>') && !double && stack.is_empty() && next != Some('(') {
            let before = &word.text;
            let descriptor = before.chars().all(|c| c.is_ascii_digit()) || (before.starts_with('{') && before.ends_with('}') && before[1..before.len() - 1].chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
            if !word.redir && !descriptor && !(before == "&") {
                let raw_c = word.raw.pop();
                end(&mut words, &mut word, &mut open);
                word.raw.extend(raw_c);
            }
            last_op = true;
            word.redir = true;
        }
        match c {
            '\\' => esc = true,
            '"' => double = !double,
            // A quote inside `"${…}"` is read by rules this reader does not follow.
            '\'' if !double && stack.last().is_some_and(|s| s.0 == '{' && s.1) => {
                lost = true;
                word.text.push(c);
            }
            // A bracket or brace inside `$[…]` or `${…}`: not followed.
            '[' | '{' if !double && stack.last().is_some_and(|s| s.0 == c) => {
                lost = true;
                word.text.push(c);
            }
            '\'' if !double => {
                single = true;
                // bash's `$'…'` reads `\'` as a quote; not after `\$`.
                ansi = dollar_before && word.text.ends_with('$');
                if ansi {
                    word.text.pop();
                }
            }
            // `${…}` and bash's `$[…]` hold code of their own (`${v:%f}`, `$[%f]`).
            '$' if matches!(next, Some('{' | '[')) => {
                let open = next.unwrap_or('{');
                stack.push((open, double));
                double = false;
                word.text.push(c);
                word.text.push(open);
                word.raw.push(open);
                k += 1;
            }
            '}' if !double && stack.last().is_some_and(|s| s.0 == '{') => {
                double = stack.pop().is_some_and(|s| s.1);
                word.text.push(c);
            }
            ']' if !double && stack.last().is_some_and(|s| s.0 == '[') => {
                double = stack.pop().is_some_and(|s| s.1);
                word.text.push(c);
            }
            '$' | '<' | '>' if next == Some('(') && (c == '$' || !double) => {
                substitution = true;
                stack.push(('(', double));
                double = false;
                word.text.push(c);
                word.text.push('(');
                word.raw.push('(');
                k += 1;
            }
            '`' => {
                if let Some(&('`', d)) = stack.last() {
                    stack.pop();
                    double = d;
                } else {
                    stack.push(('`', double));
                    double = false;
                }
                word.text.push(c);
            }
            // bash's `(( … ))` evaluates what it holds.
            '(' if !double && stack.is_empty() && next == Some('(') => {
                stack.push(('(', false));
                stack.push(('(', false));
                word.text.push_str("((");
                word.raw.push('(');
                k += 1;
            }
            '(' if !double && !stack.is_empty() => {
                stack.push(('(', false));
                word.text.push(c);
            }
            ')' if !double && stack.last().is_some_and(|s| s.0 == '(') => {
                double = stack.pop().is_some_and(|s| s.1);
                word.text.push(c);
            }
            // A comment or a here-document inside a substitution: not followed.
            '#' | '<' if !double && stack.last().is_some_and(|s| s.0 == '(' || s.0 == '`') && (c == '#' || next == Some('<')) => {
                lost = true;
                word.text.push(c);
            }
            _ if double || !stack.is_empty() => word.text.push(c),
            '#' if word.raw.len() == 1 && !open => {
                // A comment, to the line's end.
                word.raw.clear();
                while k < chars.len() && chars[k].1 != '\n' {
                    k += 1;
                }
            }
            '<' if next == Some('<') => {
                heredoc = true;
                word.text.push(c);
            }
            // `>&`, `<&`, `>|` and `&>` are a redirection's, not a command's end.
            '&' if op_before => word.text.push(c),
            // `&>`: a redirection of its own (`sh&>log`).
            '&' if next == Some('>') && !double => {
                word.raw.pop();
                end(&mut words, &mut word, &mut open);
                word.raw.push(c);
                word.text.push(c);
            }
            '|' if op_before && word.text.ends_with('>') => word.text.push(c),
            c if c.is_whitespace() || ";&|()".contains(c) => {
                word.raw.pop();
                end(&mut words, &mut word, &mut open);
                if !c.is_whitespace() || c == '\n' {
                    // The keyword itself, as written, in command position: `case WORD in`.
                    let lead = words.iter().position(|w| !matches!(w.raw.as_str(), "then" | "do" | "else" | "elif" | "{" | "!" | "time")).unwrap_or(0);
                    if words.get(lead).is_some_and(|w| w.raw == "case") && words.get(lead + 2).is_some_and(|w| w.raw == "in") {
                        (pattern, in_case) = (true, true);
                    }
                    if words.iter().any(|w| w.raw == "esac") {
                        (pattern, in_case) = (false, false);
                    }
                    // A `|` or bash's `|&`, not `||`, nor one between a case's patterns.
                    let pipe = c == '|' && next != Some('|') && !bar_before && !pattern;
                    if c == '|' && pattern {
                        open_pattern = true;
                    }
                    bar = c == '|';
                    if pipe && next == Some('&') {
                        k += 1;
                    }
                    if pattern && c == ')' {
                        (pattern, open_pattern) = (false, false);
                    }
                    // `;;` ends a case's branch: its next pattern follows.
                    if c == ';' && next == Some(';') && in_case {
                        pattern = true;
                    }
                    commands.push(std::mem::take(&mut words));
                    pipes.push(pipe);
                }
            }
            _ => word.text.push(c),
        }
        if c == '"' || c == '\'' {
            open = true;
        }
    }
    end(&mut words, &mut word, &mut open);
    commands.push(words);
    pipes.push(false);
    // Quotes or substitutions that do not close, or what this reader does not follow: no name.
    // A `case` near a substitution: its patterns end in `)`, which this reader would take for
    // the substitution's end.
    let case = substitution && line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| w == "case");
    if lost || case || single || double || esc || open_pattern || !stack.is_empty() {
        names.iter_mut().for_each(|n| n.refused = true);
    }
    // A loop's variable or the positional parameters that took names (`for f in %s`,
    // `set -- %s`) are names too: every word that uses them holds those names, so every rule
    // below applies to them (`eval "$f"`, `echo "$f" | sh`); used outside quotes, where the
    // shell splits them and reads patterns in them, they are refused.
    // A variable that took names passes them on (`for g in "$f"`, `set -- "$f"`): taken again
    // until nothing more is.
    let mut taken: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
    let mut loose = false;
    loop {
        let mut grew = false;
        for command in &commands {
            let held: Vec<usize> = command.iter().flat_map(|w| w.names.iter().copied()).collect();
            let at = |k: &[&str]| command.iter().position(|w| k.contains(&w.raw.as_str()));
            let vars: Vec<String> = if let Some(f) = at(&["for", "select"]) {
                // `for g; do` takes the positional parameters, whatever they hold.
                loose |= command.get(f + 2).is_none_or(|w| w.raw != "in");
                command.get(f + 1).map(|v| vec![v.text.clone()]).unwrap_or_default()
            } else if at(&["set"]).is_some() {
                ["1", "2", "3", "4", "5", "6", "7", "8", "9", "@", "*"].map(String::from).to_vec()
            } else {
                vec![]
            };
            if held.is_empty() {
                continue;
            }
            for v in vars {
                let t = taken.entry(v).or_default();
                for &n in &held {
                    if !t.contains(&n) {
                        t.push(n);
                        grew = true;
                    }
                }
            }
        }
        for (var, held) in &taken {
            for w in commands.iter_mut().flatten() {
                if !uses_of(&w.raw, var).is_empty() {
                    for &n in held {
                        if !w.names.contains(&n) {
                            w.names.push(n);
                        }
                    }
                }
            }
        }
        if !grew {
            break;
        }
    }
    // What the rules below cannot follow a variable through refuses every name it took: a use
    // outside quotes, where the shell splits it and reads patterns; a substitution, a
    // here-document or here-string, a process substitution or arithmetic on the line (the
    // shell reads a variable there by its bare name, or as code: `$((f))`, `[[ $f -eq 1 ]]`);
    // a builtin that takes it as a variable's name (`printf -v "$f"`, `declare "$f"`); and a
    // loop that takes whatever the positional parameters hold (#1871).
    if !taken.is_empty() {
        let builtins = ["let", "declare", "typeset", "local", "export", "readonly", "unset", "printf", "read", "test", "[", "[[", "eval", "source", ".", "mapfile", "readarray", "getopts", "shift"];
        let line_wide = loose
            || ["$(", "`", "<<", "<(", ">(", "((", "$["].iter().any(|s| line.contains(s))
            || commands.iter().flatten().any(|w| builtins.contains(&w.raw.as_str()));
        for (var, held) in &taken {
            let outside = commands.iter().flatten().any(|w| uses_of(&w.raw, var).iter().any(|&quoted| !quoted));
            if line_wide || outside {
                for &n in held {
                    names[n].refused = true;
                }
            }
        }
    }
    let mut runs = false;
    for command in &commands {
        let (refused, program) = judge_names(command);
        runs |= program;
        for w in command {
            for &n in &w.names {
                names[n].refused |= refused.contains(&n);
            }
        }
    }
    // A name written into a pipe to a program that reads what comes in as code or as names
    // that may be options (`echo %f | sh`, `ls %d | tar -T -`) is refused, in every command of
    // the pipeline before that program (#1871).
    let mut start = 0;
    for (i, &piped) in pipes.iter().enumerate() {
        if piped {
            continue;
        }
        if let Some(last) = (start + 1..=i).rev().find(|&j| reads_pipe(&commands[j])) {
            // What a group, a subshell, an `if` or a loop writes goes into the pipe from all of
            // it (`{ echo %f; } | sh`): every name before it on the line.
            let closes = command_words(&commands[start]).first().is_none_or(|w| matches!(w.text.as_str(), "}" | "fi" | "done" | "esac"));
            let from = if closes { 0 } else { start };
            for n in commands[from..last].iter().flatten().flat_map(|w| w.names.iter()) {
                names[*n].refused = true;
            }
        }
        start = i + 1;
    }
    // A process substitution writing into a program (`tee >(sh)`, `> >(sh)`) is a pipe whose
    // program is not followed: no name on that command.
    // Behind a group, an `if` or a loop it takes what all of it writes (`done > >(sh)`).
    for (i, command) in commands.iter().enumerate() {
        if command.iter().any(|w| w.text.contains(">(")) {
            let closes = command_words(command).first().is_none_or(|w| matches!(w.text.as_str(), "}" | "fi" | "done" | "esac"));
            let from = if closes { 0 } else { i };
            for n in commands[from..=i].iter().flatten().flat_map(|w| w.names.iter()) {
                names[*n].refused = true;
            }
        }
    }
    (names, runs)
}

/// Where `raw` (a word as written) uses the variable `var` (`$f`, `${f}`, `${f%.*}`, `${#f}`):
/// for each use, whether it stands inside `"…"`. A use inside `'…'` is none.
fn uses_of(raw: &str, var: &str) -> Vec<bool> {
    let chars: Vec<char> = raw.chars().collect();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let v: Vec<char> = var.chars().collect();
    let (mut single, mut double, mut esc) = (false, false, false);
    let mut depth = 0usize;
    let mut out = vec![];
    for k in 0..chars.len() {
        let c = chars[k];
        if esc {
            esc = false;
            continue;
        }
        match c {
            '\\' if !single => esc = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '$' if !single => {
                let rest = &chars[k + 1..];
                let name_at = |r: &[char]| r.len() >= v.len() && r[..v.len()] == v[..] && (v.iter().all(|c| !ident(*c)) || r.get(v.len()).is_none_or(|c| !ident(*c)));
                let braced = rest.first() == Some(&'{') && {
                    let r = &rest[1..];
                    let r = if matches!(r.first(), Some('#' | '!')) { &r[1..] } else { r };
                    name_at(r)
                };
                // Only `${f}`, `${#f}` and `${f%…}`, `${f#…}`, `${f/…}`, `${f^…}`, `${f,…}` are
                // followed; `${!f}`, `${f@P}`, `${f:…}` and a use inside another `${…}`
                // (`${x:$f}`, an offset the shell reads as arithmetic) count as outside quotes.
                let plain = !braced || {
                    let r = &rest[1..];
                    r.first() != Some(&'!') && r.get(v.len() + usize::from(r.first() == Some(&'#'))).is_some_and(|c| "}%#/^,".contains(*c))
                };
                if braced || name_at(rest) {
                    out.push(double && plain && depth == 0);
                }
                if rest.first() == Some(&'{') {
                    depth += 1;
                }
            }
            '}' if !single && depth > 0 => depth -= 1,
            _ => {}
        }
    }
    out
}

/// Whether the command `words`, at the end of a pipe, may read what comes in as code or as
/// names that may be options. A group, a loop or a test (`| while read f`, `| { …; }`) is not
/// followed, and counts.
fn reads_pipe(words: &[RuleWord]) -> bool {
    let words = command_words(words);
    // A process substitution takes the pipe on to a program not followed (`tee >(sh)`).
    if words.iter().any(|w| w.text.contains(">(")) {
        return true;
    }
    let Some(first) = words.iter().position(|w| !assignment(&w.text) && w.text != "!") else {
        // Nothing but assignments; nothing at all is the start of a subshell `( … )`.
        return words.is_empty();
    };
    if matches!(words[first].text.as_str(), "while" | "until" | "for" | "select" | "if" | "case" | "{" | "function" | "coproc") {
        return true;
    }
    // `.` and `source` read the file named, which may be the pipe: builtins, so only in command
    // position (also after `command` or `builtin`).
    let builtin_at = words[first..].iter().find(|w| !matches!(w.text.as_str(), "command" | "builtin"));
    if builtin_at.is_some_and(|w| matches!(w.text.as_str(), "." | "source")) {
        return true;
    }
    // The program behind its wrappers, their options' values skipped (`nice -n 5 grep sh`,
    // `exec -a grep sh` is sh). A wrapper not known ends the walk at itself. An option not known
    // may take the next word: then what stands after it is not trusted to be the program, and
    // the command counts as reading the pipe.
    let mut p = first;
    let mut unsure = false;
    while let Some(takes) = words.get(p).and_then(|w| wrapper_takes(&program_name(w))) {
        let wrapper = program_name(&words[p]);
        p += 1;
        while let Some(o) = words.get(p) {
            let t = o.text.as_str();
            if wrapper == "env" && assignment(t) {
                p += 1;
                continue;
            }
            if t == "--" {
                p += 1;
                break;
            }
            if !t.starts_with('-') || t == "-" {
                break;
            }
            // sudo's and doas's shell reads the pipe (`| sudo -s`).
            if matches!(wrapper.as_str(), "sudo" | "doas") && (short_letters(t).contains(['s', 'i']) || long_option(t, &["--shell", "--login"])) {
                return true;
            }
            // A value joined (`-n5`, `--signal=x`) is in the word.
            let value = takes.contains(&t) || (t.starts_with("--") && !t.contains('=') && long_option(t, &takes.iter().copied().filter(|o| o.starts_with("--")).collect::<Vec<_>>()));
            let flag = matches!(wrapper.as_str(), "sudo" | "doas") && short_letters(t).len() + 1 == t.len() && short_letters(t).chars().all(|l| "EnHkKbASPvlBN".contains(l));
            unsure |= !value && !flag;
            p += if value { 2 } else { 1 };
        }
        // timeout's duration.
        if wrapper == "timeout" {
            p += 1;
        }
    }
    // An option not known: which word is the program cannot be told (#1871).
    if unsure {
        return true;
    }
    // `.` or `source` behind `command` or `builtin` (`command -p . /dev/stdin`).
    if words.get(p).is_some_and(|w| matches!(w.text.as_str(), "." | "source")) {
        return true;
    }
    let kind = |w: &RuleWord| program_name(w).trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-').to_string();
    // A script read from the pipe (`awk -f -`, `sed -f /dev/stdin`, `make -f -`).
    let script_in = |after: &[RuleWord]| after.windows(2).any(|w| matches!(w[0].text.as_str(), "-f" | "--file") && STDIN_FILES.contains(&w[1].text.as_str())) || after.iter().any(|a| a.text.strip_prefix("--file=").is_some_and(|f| STDIN_FILES.contains(&f)));
    if let Some(w) = words.get(p) {
        let k = kind(w);
        if matches!(k.as_str(), "awk" | "gawk" | "mawk" | "nawk" | "sed" | "gsed" | "make" | "gmake" | "bmake") && script_in(&words[p + 1..]) {
            return true;
        }
        if PIPE_DATA.contains(&program_name(w).as_str()) {
            return false;
        }
    } else if p > first {
        // A wrapper with nothing after it.
        return true;
    }
    // Any word may be the program that reads it (`strace -f xargs rm`).
    (first..words.len()).any(|j| {
        let w = &words[j];
        let (name, kind, after) = (program_name(w), kind(w), &words[j + 1..]);
        // A program named by a variable, a substitution or a pattern: which one cannot be told.
        if w.names.is_empty() && (w.text.starts_with(['$', '`']) || (j == p && w.text.contains(['*', '?', '[']))) {
            return true;
        }
        // (Its name as it is, or without a version: `m4`, `python3.12`.)
        let is = |list: &[&str]| list.contains(&name.as_str()) || list.contains(&kind.as_str());
        REREADERS.contains(&name.as_str())
            || is(PIPE_COMMANDS)
            || ((is(SHELLS_RUN) || is(PIPE_CODE)) && !own_program(&kind, after))
            // Vim reading Ex commands (`vim -es`).
            || (matches!(kind.as_str(), "vim" | "nvim" | "vi" | "view") && after.iter().any(|a| short_letters(&a.text).contains(['e', 'E', 's'])))
            // tar reads options from its list of names (`-T -`, `--files-from`).
            || (matches!(kind.as_str(), "tar" | "gtar" | "bsdtar") && after.iter().enumerate().any(|(k, a)| {
                let t = a.text.as_str();
                long_option(t, &["--files-from"]) || short_letters(t).contains('T') || (k == 0 && !t.starts_with('-') && t.chars().all(|c| c.is_ascii_alphabetic()) && t.contains('T'))
            }))
    })
}

/// Whether the shell or interpreter `kind`, with `args` after it, runs a program of its own
/// (a script, or code after `-c` or `-e`) rather than reading one from its input. Each
/// option's value is skipped, joined or the next word (`bash -o posix x.sh`, `perl -MFoo -e …`,
/// `python3 -W ignore tool.py`); `sh -s`, `-` and `/dev/stdin` read the input. An option not
/// listed for the interpreter is not trusted: it may take the word after it, or read the input
/// (`python3 -i`), so it counts as reading the input (#1871).
fn own_program(kind: &str, args: &[RuleWord]) -> bool {
    let shell = SHELLS_RUN.contains(&kind);
    let Some(o) = interpreter_options(kind) else {
        // An interpreter whose options are not listed: only a script with none before it.
        return args.first().is_some_and(|a| !a.text.starts_with(['-', '+']) && !STDIN_FILES.contains(&a.text.as_str()));
    };
    let mut k = 0;
    while let Some(a) = args.get(k) {
        let t = a.text.as_str();
        k += 1;
        if t == "--" {
            return args.get(k).is_some_and(|a| !STDIN_FILES.contains(&a.text.as_str()));
        }
        if let Some(long) = t.strip_prefix("--") {
            let (name, joined) = long.split_once('=').map_or((long, false), |(n, _)| (n, true));
            if o.long_code.contains(&name) {
                return true;
            }
            if o.long_script.contains(&name) {
                // The script named (`--file=x.R`), which may be the input.
                let script = if joined { long.split_once('=').map(|(_, v)| v) } else { args.get(k).map(|a| a.text.as_str()) };
                return script.is_some_and(|s| !STDIN_FILES.contains(&s));
            }
            if o.long_value.contains(&name) {
                if !joined {
                    k += 1;
                }
                continue;
            }
            if o.long_flag.contains(&name) {
                continue;
            }
            return false;
        }
        // A shell's `+o name`, `+x`.
        let plus = shell && t.starts_with('+') && t.len() > 1;
        if (t.starts_with('-') && t.len() > 1 && !STDIN_FILES.contains(&t)) || plus {
            for (n, l) in t[1..].char_indices() {
                let last = n + l.len_utf8() == t.len() - 1;
                if o.code.contains(l) {
                    return true;
                }
                if shell && l == 's' {
                    return false;
                }
                if o.script.contains(l) {
                    let script = if last { args.get(k).map(|a| a.text.as_str()) } else { Some(&t[n + 2..]) };
                    return script.is_some_and(|s| !STDIN_FILES.contains(&s));
                }
                if o.value.contains(l) {
                    // Joined (`-MFoo`), or the next word (`-W ignore`).
                    if last {
                        k += 1;
                    }
                    break;
                }
                if o.rest.contains(l) {
                    break;
                }
                if !o.flags.contains(l) {
                    return false;
                }
            }
            continue;
        }
        if t.starts_with('+') {
            return false;
        }
        return !STDIN_FILES.contains(&t);
    }
    false
}

/// An interpreter's options, each kind listed: letters that run code, name the script, take
/// the next word (or the rest of the cluster), take only the rest of the cluster, or take
/// nothing; long options the same.
struct Options {
    code: &'static str,
    script: &'static str,
    value: &'static str,
    rest: &'static str,
    flags: &'static str,
    long_code: &'static [&'static str],
    long_script: &'static [&'static str],
    long_value: &'static [&'static str],
    long_flag: &'static [&'static str],
}

/// The options of the interpreter `kind`, when they are listed. (Not listed: an interactive
/// mode, which reads the input, such as `-i`.)
fn interpreter_options(kind: &str) -> Option<Options> {
    let none: &'static [&'static str] = &[];
    let o = |code, script, value, rest, flags| Options { code, script, value, rest, flags, long_code: none, long_script: none, long_value: none, long_flag: none };
    Some(match kind {
        "sh" | "bash" | "dash" | "zsh" | "ksh" | "mksh" | "oksh" | "pdksh" | "yash" | "ash" => Options {
            long_value: &["rcfile", "init-file"],
            long_flag: &["posix", "norc", "noprofile", "login", "restricted", "noediting", "verbose", "debugger", "version", "help"],
            ..o("c", "", "oO", "", "aefhkmnpuvxBCEHPTlr")
        },
        "fish" => Options {
            // (`-C` runs its value first, then reads the input.)
            long_code: &["command"],
            long_value: &["init-command", "debug", "debug-output", "profile", "features"],
            long_flag: &["login", "no-execute", "private", "no-config", "version", "help"],
            ..o("c", "", "Cdopf", "", "lnPNvh")
        },
        "csh" | "tcsh" => o("c", "", "", "", "befnvxVXlmqdF"),
        "python" | "pypy" => Options {
            long_value: &["check-hash-based-pycs"],
            long_flag: &["help", "help-env", "help-xoptions", "help-all", "version"],
            ..o("cm", "", "WXQ", "", "bBdEhIOPqsSuvVxR3")
        },
        "perl" => o("eE", "", "IMm", "0CilxFdDV", "acnpsStTuUvwWXh"),
        "ruby" => Options {
            long_value: &["encoding", "external-encoding", "internal-encoding", "enable", "disable", "dump"],
            long_flag: &["version", "verbose", "help", "copyright", "jit", "yjit"],
            ..o("e", "", "rIEC", "0iFxKTW", "acdhlnpsSvwyU")
        },
        "node" | "nodejs" | "bun" | "deno" => Options {
            long_code: &["eval", "print"],
            long_value: &["require", "import", "loader", "experimental-loader", "input-type", "title", "env-file", "conditions"],
            long_flag: &[
                "no-warnings", "trace-warnings", "enable-source-maps", "experimental-vm-modules", "no-deprecation", "trace-deprecation", "check", "version", "help", "watch",
                "inspect", "inspect-brk", "trace-uncaught",
            ],
            ..o("ep", "", "rC", "", "hvc")
        },
        "php" => Options {
            // (`-B` and `-E` run with `-R` or `-F`, which take the input as data.)
            long_code: &["run", "process-code", "process-file"],
            long_script: &["file"],
            long_value: &["php-ini", "define", "docroot", "zend-extension", "process-begin", "process-end"],
            long_flag: &["no-php-ini", "no-header", "hide-args", "version", "help", "info", "modules", "syntax-check", "strip"],
            ..o("rRF", "f", "dcztSBE", "", "nqlswhvimH")
        },
        "lua" | "luajit" => o("e", "", "l", "", "vEW"),
        "julia" => Options {
            long_code: &["eval", "print"],
            long_value: &["threads", "procs", "sysimage", "cpu-target", "home", "load", "machine-file"],
            long_flag: &["quiet", "project", "startup-file", "history-file", "color", "banner", "compile", "depwarn", "optimize", "version", "help"],
            ..o("eE", "", "LtpJCH", "Og", "qvh")
        },
        "rscript" | "r" => Options {
            long_code: &["eval"],
            long_script: &["file"],
            long_value: &["default-packages"],
            long_flag: &["vanilla", "no-save", "no-restore", "no-environ", "no-site-file", "no-init-file", "quiet", "silent", "slave", "verbose", "version", "help"],
            ..o("e", "f", "", "", "qsv")
        },
        "osascript" => o("e", "", "ls", "", ""),
        _ => return None,
    })
}

/// The options that take a value, of a program that runs the command after it (`nice -n 5`);
/// `None` for any other program.
fn wrapper_takes(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "nohup" | "command" | "builtin" | "setsid" | "time" | "coproc" => &[],
        "exec" => &["-a"],
        "nice" => &["-n"],
        "timeout" => &["-s", "-k", "--signal", "--kill-after"],
        "stdbuf" => &["-i", "-o", "-e"],
        "ionice" => &["-c", "-n", "-p"],
        "env" => &["-u", "-C", "--unset", "--chdir"],
        "sudo" | "doas" => &[
            "-u", "-g", "-C", "-D", "-h", "-p", "-U", "-r", "-t", "-T", "-R", "-a", "-c", "--user", "--group", "--chdir", "--chroot", "--host", "--prompt", "--other-user", "--role",
            "--type", "--close-from", "--auth-type", "--login-class",
        ],
        _ => return None,
    })
}

/// Whether `t` sets a shell variable (`X=…`).
fn assignment(t: &str) -> bool {
    // (`x+=…` appends.)
    t.split_once('=').map(|(n, _)| n.strip_suffix('+').unwrap_or(n)).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.starts_with(|c: char| c.is_ascii_digit()))
}

/// A short option's letters, also with a value joined (`-qc"…"`, `-iS"sh -c"`); none for a
/// long option or a word that is no option.
fn short_letters(t: &str) -> String {
    t.strip_prefix('-').filter(|r| !r.starts_with('-')).map(|r| r.chars().take_while(char::is_ascii_alphabetic).collect::<String>()).unwrap_or_default()
}

/// The words of a command without its redirections and their targets (`sh 2>/dev/null -c …`).
fn command_words(words: &[RuleWord]) -> Vec<RuleWord> {
    let mut kept = Vec::new();
    let mut skip = false;
    for w in words {
        let op = w.text.trim_start_matches(|c: char| c.is_ascii_digit());
        let op = if op.starts_with('{') { op.split_once('}').map_or(op, |(_, r)| r) } else { op };
        if std::mem::take(&mut skip) {
            continue;
        }
        if w.redir && (op.starts_with(['<', '>']) || op.starts_with("&>")) {
            skip = op.trim_start_matches(['<', '>', '&', '|']).is_empty();
            continue;
        }
        kept.push(w.clone());
    }
    kept
}

/// The placeholders of one command that are refused, and whether a placeholder is its program.
fn judge_names(words: &[RuleWord]) -> (Vec<usize>, bool) {
    // Redirections and their targets are no words of the command (`sh 2>/dev/null -c …`).
    let kept = command_words(words);
    let words = &kept[..];
    let all = || words.iter().flat_map(|w| w.names.iter().copied()).collect::<Vec<_>>();
    let base = program_name;
    let short = |t: &str| t.strip_prefix('-').filter(|c| !c.is_empty() && !c.starts_with('-') && c.chars().all(|l| l.is_ascii_alphabetic())).map(str::to_string);
    // bash evaluates what stands in `[[ … ]]` and `(( … ))` (`a[$(…)]`).
    if words.iter().any(|w| w.text == "[[" || w.text.starts_with("((")) {
        return (all(), false);
    }
    let mut i = 0;
    // A name kept in a variable is read again wherever the variable is used, by the shell
    // (`x=%f; sh -c "$x"`, `n=%f; echo $((n+1))`) or by the program it is set for
    // (`FILE=%f make`, `LESSOPEN=%f less x`): refused (#1871).
    let mut assigned: Vec<usize> = vec![];
    // Keywords, assignments and the wrappers that run the command after them.
    while let Some(w) = words.get(i) {
        let t = w.text.as_str();
        let assign = assignment(t);
        if assign {
            assigned.extend(w.names.iter().copied());
        }
        if assign || matches!(t, "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "!" | "{" | "}") {
            i += 1;
            continue;
        }
        let Some(takes) = wrapper_takes(&base(w)) else { break };
        let wrapper = base(w);
        i += 1;
        while let Some(o) = words.get(i) {
            let t = o.text.as_str();
            if wrapper == "env" && (t.split_once('=').is_some_and(|(n, _)| !n.is_empty() && !n.starts_with('-'))) {
                assigned.extend(o.names.iter().copied());
                i += 1;
                continue;
            }
            if !t.starts_with('-') || t == "-" {
                break;
            }
            if t == "--" {
                i += 1;
                break;
            }
            let cluster = short(t).unwrap_or_default();
            let long = long_kind(&wrapper, t);
            if (wrapper == "env" && cluster.contains('S')) || (matches!(wrapper.as_str(), "sudo" | "doas") && cluster.contains(['s', 'i'])) || matches!(long, Some(Long::Code | Long::Unknown)) {
                return (all(), false);
            }
            i += if takes.contains(&t) || long == Some(Long::Value) { 2 } else { 1 };
        }
        // timeout's duration.
        if wrapper == "timeout" {
            i += 1;
        }
    }
    let Some(program) = words.get(i) else { return (assigned, false) };
    let placeholder = |w: &RuleWord| matches!(w.raw.as_str(), "%f" | "\"%f\"" | "%s" | "\"%s\"" | "%d" | "\"%d\"");
    // Run as the program, also by a terminal (`xterm -e %f -x`), or by `.` or `source`, which
    // look on PATH for a name without a `/`.
    let after_e = words[i + 1..].iter().position(|w| w.text == "-e").and_then(|j| words.get(i + 2 + j));
    let runs = placeholder(program)
        || (TERMINALS_RUN.contains(&base(program).as_str()) && after_e.is_some_and(placeholder))
        || (matches!(base(program).as_str(), "." | "source") && words.get(i + 1).is_some_and(placeholder));
    // A program named by a variable, a substitution or a pattern (`$X`, `/bin/s*`): which one
    // runs cannot be told.
    if !runs && program.text.contains(['$', '`', '*', '?', '[']) && program.text != "[" && program.text != "[[" {
        return (all(), false);
    }
    // Every word judged as if it were the program, so nothing in front of a program hides it
    // (`strace -o x xargs vim %f`, `flock l -c %f`); a word refuses only through its own rule,
    // and `grep sh %f` hands the file to sh as a script, the user's choice.
    // make as the program, or behind a program that runs it (`strace make %f`); not a word given
    // as data (`grep make %f`, `git commit -m make %f`).
    let is_make = |w: &RuleWord| matches!(base(w).as_str(), "make" | "gmake" | "bmake" | "pmake");
    let data = PIPE_DATA.contains(&base(program).as_str()) || matches!(base(program).as_str(), "git" | "echo" | "printf" | "ls" | "find" | "man" | "which" | "type" | "locate" | "test" | "[");
    let made: Vec<usize> = (i..words.len()).filter(|&j| is_make(&words[j]) && (j == i || !data)).flat_map(|j| make_names(&words[j + 1..])).collect();
    let mut refused: Vec<usize> = (0..words.len()).flat_map(|j| program_rule(words, j)).chain(assigned).chain(made).collect();
    refused.sort_unstable();
    refused.dedup();
    (refused, runs)
}

/// The placeholders of a command refused when its word `i` is taken for its program.
/// Whether `t` is one of `options`, or a GNU abbreviation of one (`--split` for
/// `--split-string`, `--s=x` for `--shell`).
fn long_option(t: &str, options: &[&str]) -> bool {
    let t = t.split_once('=').map_or(t, |(n, _)| n);
    t.starts_with("--") && t.len() > 2 && options.iter().any(|o| o.starts_with(t))
}

/// What a long option of env, sudo, doas, flock or script does before its command.
#[derive(PartialEq)]
enum Long {
    /// Runs its value, or the command, through a shell (`--command`, `--shell`).
    Code,
    /// Takes the next word.
    Value,
    /// Takes none, or its value after `=`.
    Plain,
    /// Not known: it may be either of the first two.
    Unknown,
}

fn long_kind(program: &str, t: &str) -> Option<Long> {
    if !t.starts_with("--") || t == "--" {
        return None;
    }
    let (code, value, plain): (&[&str], &[&str], &[&str]) = match program {
        "env" => (&["--split-string"], &["--unset", "--chdir"], &["--ignore-environment", "--null", "--debug", "--default-signal", "--ignore-signal", "--block-signal", "--list-signal-handling", "--help", "--version"]),
        "sudo" | "doas" => (
            &["--shell", "--login"],
            &["--user", "--group", "--chdir", "--chroot", "--host", "--prompt", "--other-user", "--role", "--type", "--close-from"],
            &["--background", "--preserve-env", "--edit", "--set-home", "--non-interactive", "--stdin", "--reset-timestamp", "--remove-timestamp", "--list", "--validate", "--askpass", "--bell", "--preserve-groups", "--help", "--version"],
        ),
        "flock" => (&["--command"], &["--timeout", "--wait", "--conflict-exit-code"], &["--shared", "--exclusive", "--unlock", "--nonblock", "--nb", "--no-fork", "--close", "--verbose", "--fcntl", "--help", "--version"]),
        "script" => (&["--command"], &["--echo", "--log-in", "--log-out", "--log-io", "--log-timing", "--logging-format", "--output-limit"], &["--append", "--return", "--flush", "--force", "--quiet", "--timing", "--help", "--version"]),
        _ => return None,
    };
    Some(if long_option(t, code) {
        Long::Code
    } else if long_option(t, value) {
        if t.contains('=') { Long::Plain } else { Long::Value }
    } else if long_option(t, plain) {
        Long::Plain
    } else {
        Long::Unknown
    })
}

/// A program's name as the rules know it: its last part (after `/` or `\`), in lower case,
/// without `.exe`, `.cmd`, `.bat` or `.com` (`C:\…\PowerShell.exe` is `powershell`).
fn program_name(w: &RuleWord) -> String {
    let source = if w.raw.contains('\\') { w.raw.as_str() } else { w.text.as_str() };
    let last = source.rsplit(['/', '\\']).next().unwrap_or(source).trim_matches(['"', '\'']).to_ascii_lowercase();
    [".exe", ".cmd", ".bat", ".com"].iter().find_map(|x| last.strip_suffix(x)).map_or(last.clone(), str::to_string)
}

fn program_rule(words: &[RuleWord], i: usize) -> Vec<usize> {
    let all = || words.iter().flat_map(|w| w.names.iter().copied()).collect::<Vec<_>>();
    let base = program_name;
    let short = |t: &str| t.strip_prefix('-').filter(|c| !c.is_empty() && !c.starts_with('-') && c.chars().all(|l| l.is_ascii_alphabetic())).map(str::to_string);
    let program = &words[i];
    let name = base(program);
    let args = &words[i + 1..];
    // A word named by `$`, a substitution or a pattern may be a shell (`xterm -e $SHELL -c`).
    let kind = if program.text.contains(['$', '`', '*', '?']) && program.names.is_empty() { "unknown" } else { name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-') };
    // bash evaluates a subscript in a name (`a[$(…)]`): `printf -v`, `test -v`.
    if (name == "printf" && args.first().is_some_and(|a| a.text.starts_with("-v"))) || (matches!(name.as_str(), "test" | "[") && args.iter().any(|a| a.text == "-v")) {
        return all();
    }
    if REREADERS.contains(&name.as_str()) || (matches!(name.as_str(), "find" | "gfind") && args.iter().any(|a| matches!(a.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))) || (name == "deno" && args.first().is_some_and(|a| a.text == "eval")) {
        return all();
    }
    // flock and script run their `-c` through a shell; sudo's `-s` and `-i`, env's `-S` too.
    // Its own options, before its command: sudo's values skipped (`sudo --chdir /x -s`).
    let own: Vec<&RuleWord> = {
        let mut v = vec![];
        let mut k = 0;
        while let Some(a) = args.get(k) {
            let t = a.text.as_str();
            if !t.starts_with('-') || t == "--" {
                break;
            }
            v.push(a);
            let value = (matches!(name.as_str(), "sudo" | "doas") && matches!(t, "-u" | "-g" | "-C" | "-D" | "-h" | "-p" | "-U" | "-r" | "-t" | "-T" | "-R")) || long_kind(&name, t) == Some(Long::Value);
            k += if value { 2 } else { 1 };
        }
        v
    };
    let letters_of = short_letters;
    let shell_option = |t: &str| {
        let cluster = short(t).unwrap_or_default();
        // (A long option not known may take the command to a shell: fail closed.)
        matches!(long_kind(&name, t), Some(Long::Code | Long::Unknown))
            || match name.as_str() {
                "flock" | "script" => t == "-c" || letters_of(t).contains('c'),
                "sudo" | "doas" => cluster.contains(['s', 'i']),
                "env" => letters_of(t).contains('S'),
                _ => false,
            }
    };
    // (flock's own options stand before its second free word: its lock, then its command.)
    let second = {
        let (mut free, mut k, mut at) = (0, 0, args.len());
        while k < args.len() {
            let t = args[k].text.as_str();
            if long_kind("flock", t) == Some(Long::Value) || short(t).is_some_and(|c| c.ends_with(['w', 'E'])) {
                k += 2;
                continue;
            }
            if !t.starts_with('-') {
                free += 1;
                if free == 2 {
                    at = k;
                    break;
                }
            }
            k += 1;
        }
        at
    };
    let mine = match name.as_str() {
        "script" => args.iter().any(|a| shell_option(&a.text)),
        "flock" => args[..second].iter().any(|a| shell_option(&a.text)),
        _ => own.iter().any(|a| shell_option(&a.text)),
    };
    if mine {
        return all();
    }
    // A terminal's one word after `-e` goes to a shell.
    if TERMINALS_RUN.contains(&name.as_str()) {
        if let Some(j) = args.iter().position(|a| a.text == "-e")
            && j + 2 == args.len()
        {
            return args[j + 1].names.clone();
        }
        return vec![];
    }
    // PowerShell and php fail closed: past any option not known to be harmless, a name may be
    // code (PowerShell takes `-`, `--` or `/` and any start of a name, in any case). A script
    // (`-File x`, php's `-f x`, or a first plain word for pwsh and php) ends their options.
    if matches!(kind, "pwsh" | "powershell" | "php") {
        let mut k = 0;
        while let Some(a) = args.get(k) {
            let t = a.text.as_str();
            let param = t.starts_with('-') || (kind != "php" && t.starts_with('/') && !t[1..].contains('/'));
            if !param {
                // Windows PowerShell's first plain word is its command, not a script.
                return if kind == "powershell" { args[k..].iter().flat_map(|w| w.names.iter().copied()).collect() } else { vec![] };
            }
            let harmless = if kind == "php" {
                t == "--" || t.strip_prefix('-').is_some_and(|c| c.len() == 1 && "nqHCailsvmhwe".contains(c)) || t == "-f"
            } else {
                let p = t.trim_start_matches(['-', '/']).to_ascii_lowercase();
                p.len() >= 3 && (["noprofile", "nologo", "noninteractive", "file"].iter().any(|o| o.starts_with(&p)) || matches!(p.as_str(), "nop" | "nol" | "noni"))
            };
            if !harmless {
                return args[k..].iter().flat_map(|w| w.names.iter().copied()).collect();
            }
            if t == "--" || (kind != "php" && "file".starts_with(&t.trim_start_matches(['-', '/']).to_ascii_lowercase())) {
                return vec![];
            }
            // php's `-f` takes its script; options may follow it.
            k += if t == "-f" { 2 } else { 1 };
        }
        return vec![];
    }
    let refused = value_runs(kind, args);
    if !refused.is_empty() {
        return refused;
    }
    // Code options, and whether a short cluster ending in one of these letters takes code.
    let (options, letters): (&[&str], &str) = match kind {
        k if SHELLS_RUN.contains(&k) => (&["-c", "--command", "-C", "--init-command"], "c"),
        "unknown" => (&["-c", "--command"], "c"),
        "perl" => (&["-e", "-E"], "eE"),
        "ruby" => (&["-e"], "e"),
        "python" | "pypy" => (&["-c"], "c"),
        "node" | "nodejs" | "bun" => (&["-e", "-p", "--eval", "--print"], ""),
        "lua" | "luajit" | "rscript" | "osascript" => (&["-e"], ""),
        "awk" | "gawk" | "mawk" | "nawk" => (&["-e", "--source"], ""),
        "sed" | "gsed" => (&["-e", "--expression"], ""),
        _ => return vec![],
    };
    let text_tools = matches!(kind, "awk" | "gawk" | "mawk" | "nawk" | "sed" | "gsed");
    let fixed = |w: Option<&RuleWord>| w.is_some_and(|c| c.names.is_empty() && c.raw.len() > 1 && c.raw.starts_with('\'') && c.raw.ends_with('\''));
    if !text_tools {
        // A shell's or interpreter's code option, wherever it stands (a cluster holding its
        // letter too: `sh -ce`, `bash -xc`), takes no name, unless the code is fixed in `'…'`
        // (`sh -c 'vim "$1"' _ %f`) or it belongs to a script that comes before it, with only
        // options known to take no value before that (`python3 tool.py -c %f`). Otherwise the
        // program is unclear: an option may take the next word (`bash -O x -c`).
        // Options known to take no value: only for python and the POSIX shells; for any other
        // program every option may take one.
        let known = match kind {
            "python" | "pypy" => "xvuOBEsqIbdRSW",
            "sh" | "bash" | "dash" | "zsh" => "xvuefnhaBCEHmPTb",
            _ => "",
        };
        let known = known.chars().filter(|l| !letters.contains(*l) && *l != 'W').collect::<String>();
        let no_value = |t: &str| !known.is_empty() && (matches!(t, "--norc" | "--noprofile" | "--login" | "--posix" | "--verbose") || short(t).is_some_and(|c| c.chars().all(|l| known.contains(l))));
        let is_code = |t: &str| options.contains(&t) || short(t).is_some_and(|c| c.contains(|l| letters.contains(l)));
        let is_joined = |t: &str| {
            let prefix: String = t.strip_prefix('-').filter(|r| !r.starts_with('-')).map(|r| r.chars().take_while(char::is_ascii_alphabetic).collect()).unwrap_or_default();
            !is_code(t) && (options.iter().any(|o| t.starts_with(o) && t.len() > o.len()) || (!letters.is_empty() && prefix.contains(|l| letters.contains(l)) && prefix.len() + 1 < t.len()))
        };
        let codes: Vec<usize> = args.iter().enumerate().filter(|(_, a)| is_code(&a.text) || is_joined(&a.text)).map(|(k, _)| k).collect();
        if codes.is_empty() {
            return vec![];
        }
        let free = args.iter().position(|a| !a.text.starts_with(['-', '+']) || a.text == "-");
        if free.is_some_and(|f| f < codes[0] && args[..f].iter().all(|a| no_value(&a.text))) {
            return vec![];
        }
        // Each code option: alone (or in a cluster whose other letters take no value), with
        // fixed code in `'…'` after it.
        let plain = |t: &str| options.contains(&t) || short(t).is_some_and(|c| c.chars().all(|l| letters.contains(l) || known.contains(l)));
        let ok = codes.iter().all(|&k| !is_joined(&args[k].text) && plain(&args[k].text) && fixed(args.get(k + 1)));
        return if ok { vec![] } else { all() };
    }
    // awk and sed: names in their script (after `-e`, joined, or their first word without
    // `-e` or `-f`) are refused.
    let mut refused = vec![];
    let mut script = false;
    let mut first_free = None;
    let mut j = 0;
    while j < args.len() {
        let t = args[j].text.as_str();
        if !t.starts_with(['-', '+']) || t == "-" {
            first_free.get_or_insert(j);
            j += 1;
            continue;
        }
        if t == "--" {
            first_free.get_or_insert(j + 1);
            break;
        }
        // A long option counts shortened too (`sed --expr=…`).
        let long = |t: &str| t.starts_with("--") && long_option(t, &options.iter().copied().filter(|o| o.starts_with("--")).collect::<Vec<_>>());
        if options.contains(&t) || (long(t) && !t.contains('=')) {
            refused.extend(args.get(j + 1).map(|a| a.names.clone()).unwrap_or_default());
            script = true;
            j += 2;
            continue;
        }
        if options.iter().any(|o| t.starts_with(o) && t.len() > o.len()) || (long(t) && t.contains('=')) {
            refused.extend(args[j].names.iter().copied());
            script = true;
        }
        if matches!(t, "-f" | "--file") || t.starts_with("--file=") {
            script = true;
        }
        if matches!(kind, "awk" | "gawk" | "mawk" | "nawk") && matches!(t, "-v" | "-F" | "-i" | "--include" | "-l" | "--load" | "--assign" | "--field-separator") {
            j += 1;
        }
        // GNU sed's `-l` takes a value; BSD sed's `-i` and `-I` do (`sed -i '' …`).
        if matches!(kind, "sed" | "gsed") {
            let gnu = kind == "gsed" || cfg!(any(target_os = "linux", target_os = "android"));
            // (An empty word after `-i` is a suffix in either: `sed -i '' …`.)
            let empty = t == "-i" && args.get(j + 1).is_some_and(|a| a.text.is_empty() && a.raw != a.text);
            if (gnu && t == "-l") || (!gnu && matches!(t, "-i" | "-I")) || empty {
                j += 2;
                continue;
            }
        }
        j += 1;
    }
    if !script && let Some(f) = first_free.and_then(|f| args.get(f)) {
        refused.extend(f.names.iter().copied());
    }
    refused
}

const VIMS: &[&str] = &["vim", "nvim", "vi", "gvim", "view", "vimdiff", "nvi", "rvim", "gview", "ex"];

/// make's names, but for a makefile or folder after `-f`, `-C` or `-I` (the user's choice, as
/// `./%f` is): its rules hand targets and variables to the shell. Only as the program, so
/// `grep make %f` runs.
fn make_names(args: &[RuleWord]) -> Vec<usize> {
    let chosen = |k: usize| {
        let t = args[k].text.as_str();
        k > 0 && matches!(args[k - 1].text.as_str(), "-f" | "-C" | "--file" | "--makefile" | "--directory" | "-I" | "--include-dir")
            || ["--file=", "--makefile=", "--directory=", "--include-dir="].iter().any(|p| t.starts_with(p))
            || (["-f", "-C", "-I"].iter().any(|p| t.starts_with(p) && t.len() > 2) && !t.starts_with("--"))
    };
    (0..args.len()).filter(|&k| !chosen(k)).flat_map(|k| args[k].names.iter().copied()).collect()
}

/// The names a program of `kind` reads as code, runs through a shell or runs as a program,
/// among its `args`: the value of an option in `VALUE_RUNS`; for vim and less a `+command`;
/// sqlite3's SQL after the database; whatever follows python's `-m timeit`; every word of
/// emacsclient with `-e`.
fn value_runs(kind: &str, args: &[RuleWord]) -> Vec<usize> {
    let names = |w: &[RuleWord]| w.iter().flat_map(|w| w.names.iter().copied()).collect::<Vec<_>>();
    let mut refused = vec![];
    if let Some((_, options)) = VALUE_RUNS.iter().find(|(programs, _)| programs.contains(&kind)) {
        for (k, a) in args.iter().enumerate() {
            let t = a.text.as_str();
            let (long, single) = (t.starts_with("--"), t.starts_with('-') && !t.starts_with("--"));
            // A one-letter option also at the end of a cluster of them (`rsync -ave "ssh …"`).
            // (git's clusters are its subcommands' own: `git clean -fdx`.)
            let cluster = |o: &str| kind != "git" && o.len() == 2 && t.len() > 2 && t[1..].chars().all(|c| c.is_ascii_alphabetic()) && t.ends_with(&o[1..]);
            // Vim takes its long options whole: `--remote %f` opens the file.
            let vim = VIMS.contains(&kind);
            let long_is = |o: &str| if vim { t == o || t.strip_prefix(o).is_some_and(|r| r.starts_with('=')) } else { long_option(t, &[o]) };
            let named = options.iter().find(|o| if o.starts_with("--") { long && long_is(o) } else { single && (t.starts_with(*o) || cluster(o)) });
            let Some(o) = named else { continue };
            // Its value joined (`--eval=x`, `-Px`), else the next word.
            let joined = if o.starts_with("--") { t.contains('=') } else { t.len() > o.len() && !cluster(o) };
            refused.extend(a.names.iter().copied());
            if !joined {
                refused.extend(args.get(k + 1).map(|v| v.names.clone()).unwrap_or_default());

            }
        }
    }
    let free = |a: &&RuleWord| !a.text.starts_with('-');
    match kind {
        // emacsclient's `-e` makes every word an expression, before it too (getopt moves it).
        "emacsclient" if args.iter().any(|a| a.text == "-e" || long_option(&a.text, &["--eval"]) || short_letters(&a.text).ends_with('e')) => refused.extend(names(args)),
        k if VIMS.contains(&k) || matches!(k, "less" | "more") => {
            refused.extend(args.iter().filter(|a| a.text.starts_with('+')).flat_map(|a| a.names.iter().copied()));
        }
        // tar's `-I` and `-F` in a cluster take what follows them in it, or the next word.
        "tar" | "gtar" | "bsdtar" => {
            let old_style = args.first().filter(|a| !a.text.starts_with('-')).map(|a| a.text.clone()).unwrap_or_default();
            if args.iter().any(|a| short_letters(&a.text).contains(['I', 'F'])) || old_style.contains(['I', 'F']) {
                refused.extend(names(args));
            }
        }
        "sqlite" => {
            if let Some(db) = args.iter().position(|a| free(&a)) {
                refused.extend(names(&args[db + 1..]));
            }
        }
        "python" | "pypy" => {
            if let Some(m) = args.iter().position(|a| a.text == "-mtimeit").or_else(|| args.windows(2).position(|w| w[0].text == "-m" && w[1].text == "timeit")) {
                refused.extend(names(&args[m + 1..]));
            }
        }
        _ => {}
    }
    refused
}

impl Line {
    /// `s` as one word of the line: quoted for sh, as `config::quote` does. On Windows a
    /// variable instead, which cmd.exe replaces with `s` as it is: it would expand a `%PATH%`
    /// in `s` even inside quotes, but never what a variable holds. (A `"`, which no Windows
    /// file name has, keeps `quote`'s doubling: a variable holding one would end the quotes.)
    pub fn word(&mut self, s: &str) -> String {
        let q = crate::config::quote(s);
        if cfg!(windows) && q != s && !s.contains('"') {
            let name = format!("COXSWAIN_{}", self.env.len());
            let w = format!("\"%{name}%\"");
            self.env.push((name, s.into()));
            w
        } else {
            q
        }
    }

    /// `s` as a word of a template the user wrote (F2's entries): on Unix a variable the line
    /// sets before it (`COXSWAIN_n='…'`), read as `"${COXSWAIN_n}"`, so whatever quotes, `$(…)`
    /// or comments the template has around it, sh only ever expands the value, never reads it
    /// as code. On Windows `word`.
    pub fn var(&mut self, s: &str) -> String {
        if cfg!(windows) {
            return self.word(s);
        }
        // Always a variable, even for a plain name: next to the template's text a raw `2` in
        // `sort %f>out` would be a file descriptor, and `$%f` a variable.
        let name = format!("COXSWAIN_{}", self.env.len());
        self.env.push((name.clone(), s.into()));
        format!("\"${{{name}}}\"")
    }

    /// The line as it reads with its values in, for showing.
    pub fn shown(&self) -> String {
        self.env.iter().fold(self.cmd.clone(), |l, (k, v)| {
            l.replace(&format!("\"${{{k}}}\""), &crate::config::quote(v)).replace(&format!("${{{k}}}"), v).replace(&format!("%{k}%"), v)
        })
    }

    /// The line run by `sh -c` on Unix (Termux has its `sh` on PATH too) and `cmd /S /C` on
    /// Windows, in a Flatpak on the host. Never by the user's `$SHELL`: `word` quotes for sh,
    /// and fish, for one, reads `\'` inside single quotes as a quote, so a file named
    /// `x\';echo hi;#` would end the quoting there and run `echo hi`.
    pub fn command(&self) -> Command {
        #[cfg(windows)]
        {
            // Passed as it is: Rust would write each inner `"` as `\"`, which cmd.exe does not
            // read. `/S` takes only the outer quotes away, whatever the line holds.
            let mut c = user_command("cmd");
            std::os::windows::process::CommandExt::raw_arg(
                &mut c,
                format!("/S /C \"{}\"", self.cmd),
            );
            c.envs(self.env.iter().map(|(k, v)| (k, v)));
            c
        }
        #[cfg(not(windows))]
        {
            // `var`'s values, set by the line itself: an environment would not reach a host
            // program through flatpak-spawn.
            let set: String = self.env.iter().map(|(k, v)| format!("{k}={}\n", crate::config::quote(v))).collect();
            let mut c = user_command("sh");
            c.arg("-c").arg(set + &self.cmd);
            c
        }
    }
}

/// A command line the user typed in the terminal app: by their `$SHELL` on Unix, in its own
/// syntax (a name pasted in is quoted for it, `config::quote_for`); by cmd.exe on Windows.
pub fn typed_line(cmd: &str) -> Command {
    match std::env::var_os("SHELL").filter(|s| cfg!(unix) && !s.is_empty()) {
        Some(sh) => {
            let mut c = user_command(sh);
            c.arg("-c").arg(cmd);
            c
        }
        None => Line::from(cmd.to_string()).command(),
    }
}

/// `c` with its environment as flatpak-spawn's `--env` options, when it runs on the host:
/// flatpak-spawn does not pass its own environment on (PlantUML's allowlist is set there).
/// Anything else comes back as it is.
pub fn hosted(c: Command) -> Command {
    if c.get_program() != "flatpak-spawn" {
        return c;
    }
    let args: Vec<&std::ffi::OsStr> = c.get_args().collect();
    let at = args
        .iter()
        .position(|a| !a.to_string_lossy().starts_with("--"))
        .unwrap_or(args.len());
    let mut h = Command::new("flatpak-spawn");
    h.args(&args[..at]);
    for (k, v) in c.get_envs() {
        if let Some(v) = v {
            let mut o = OsString::from("--env=");
            o.push(k);
            o.push("=");
            o.push(v);
            h.arg(o);
        }
    }
    h.args(&args[at..]);
    if let Some(d) = c.get_current_dir() {
        h.current_dir(d);
    }
    h
}

/// In a Flatpak, temporary files go under the app's cache folder in the home, which the host's
/// programs see at the same path; its `/tmp` is its own. Call first, before any thread starts.
pub fn flatpak_tmp() {
    if flatpak().is_none() {
        return;
    }
    if let Some(d) = crate::dirs::cache_dir()
        .map(|d| d.join("tmp"))
        .filter(|d| std::fs::create_dir_all(d).is_ok())
    {
        // Safety: called first thing in main, so no other thread reads the environment.
        unsafe { std::env::set_var("TMPDIR", d) };
    }
}

/// Video and sound in the desktop app's preview, on Linux and the BSDs: WebKit plays them with GStreamer,
/// and without the `autodetect` plugin (gst-plugins-good) the page's process aborts as soon as
/// a `<video>` or `<audio>` is shown. `None` when the plugins it needs are where GStreamer
/// looks; else the reason, said in the preview instead of playing.
pub fn media_missing() -> Option<String> {
    if cfg!(any(windows, target_os = "macos")) {
        return None;
    }
    let vars = |names: &[&str]| -> Option<Vec<PathBuf>> {
        let v: Vec<PathBuf> = names
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
            .collect();
        (!v.is_empty()).then_some(v)
    };
    let appimage = std::env::var_os("APPDIR").is_some();
    // The system folder, unless the environment names it: an AppImage brings a GStreamer built
    // on Ubuntu, which looks only where Ubuntu keeps the plugins.
    // ponytail: the usual folders of the distributions, not the one compiled into libgstreamer;
    // asking GStreamer itself means linking it.
    let ubuntu = PathBuf::from(format!(
        "/usr/lib/{}-linux-gnu/gstreamer-1.0",
        std::env::consts::ARCH
    ));
    let system =
        vars(&["GST_PLUGIN_SYSTEM_PATH_1_0", "GST_PLUGIN_SYSTEM_PATH"]).unwrap_or_else(|| {
            if appimage {
                vec![ubuntu.clone()]
            } else {
                [
                    "/usr/lib/gstreamer-1.0",
                    "/usr/lib64/gstreamer-1.0",
                    "/usr/local/lib/gstreamer-1.0",
                    "/home/linuxbrew/.linuxbrew/lib/gstreamer-1.0",
                ]
                .into_iter()
                .map(PathBuf::from)
                .chain([ubuntu.clone()])
                .collect()
            }
        });
    let local = crate::dirs::data_dir().map(|d| d.join("gstreamer-1.0/plugins"));
    let dirs: Vec<PathBuf> = vars(&["GST_PLUGIN_PATH_1_0", "GST_PLUGIN_PATH"])
        .unwrap_or_default()
        .into_iter()
        .chain(system)
        .chain(local)
        .collect();
    let has = |plugin: &str| {
        dirs.iter()
            .any(|d| d.join(format!("libgst{plugin}.so")).is_file())
    };
    if has("autodetect") && has("playback") {
        return None;
    }
    Some(if appimage {
        crate::t!("preview.media_appimage")
    } else if install("gst-good").is_some() {
        crate::t!("preview.media_missing_cmd", "cmd" => install("gst-good").unwrap_or_default())
    } else {
        crate::t!("preview.media_missing")
    })
}

/// Chinese, Japanese, Korean, Persian, Armenian or Georgian in use on Linux or a BSD, and fontconfig has
/// no font for it: the desktop app would show its letters as boxes. False elsewhere, or when
/// `fc-list` cannot be asked.
pub fn script_font_missing() -> bool {
    let lang = crate::i18n::language();
    if cfg!(any(windows, target_os = "macos")) || !matches!(lang, "ja" | "ko" | "zh-TW" | "zh-SG" | "fa" | "hy" | "ka")
    {
        return false;
    }
    let out = command("fc-list")
        .args([format!(":lang={lang}"), "family".into()])
        .output();
    out.is_ok_and(|o| o.status.success() && o.stdout.trim_ascii().is_empty())
}

/// The packages with a font for `lang` (Persian, Armenian, Georgian), as the notice names them.
pub fn script_fonts(lang: &str) -> String {
    if cfg!(target_os = "freebsd") {
        return "noto (pkg install noto)".into();
    }
    if cfg!(target_os = "netbsd") {
        return "noto-ttf (pkgin install noto-ttf)".into();
    }
    if cfg!(target_os = "openbsd") {
        return "noto-fonts (pkg_add noto-fonts)".into();
    }
    // illumos and the rest: no package known by name, so the font's own.
    if !cfg!(target_os = "linux") {
        return "Noto".into();
    }
    let fedora = match lang {
        "fa" => "arabic",
        "hy" => "armenian",
        _ => "georgian",
    };
    format!(
        "noto-fonts (Arch), fonts-noto-core (Debian, Ubuntu), google-noto-sans-{fedora}-fonts (Fedora)"
    )
}

/// The package managers whose install line Coxswain can write, as this system has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    Pkg,
    Pkgin,
    PkgAdd,
    Ips,
    Pacman,
    Apt,
    Dnf,
    Zypper,
    Brew,
    Winget,
}

impl Manager {
    /// This system's: pkg on FreeBSD, pkgin on NetBSD, pkg_add on OpenBSD, IPS's
    /// pkg on illumos, on Linux the first of pacman, apt, dnf and zypper that is installed,
    /// Homebrew on a Mac, winget on Windows.
    pub fn here() -> Option<Manager> {
        if cfg!(target_os = "freebsd") {
            Some(Manager::Pkg)
        } else if cfg!(target_os = "netbsd") {
            Some(Manager::Pkgin)
        } else if cfg!(target_os = "openbsd") {
            Some(Manager::PkgAdd)
        } else if cfg!(any(target_os = "illumos", target_os = "solaris")) {
            Some(Manager::Ips)
        } else if cfg!(target_os = "macos") {
            Some(Manager::Brew)
        } else if cfg!(windows) {
            Some(Manager::Winget)
        } else {
            [
                ("pacman", Manager::Pacman),
                ("apt", Manager::Apt),
                ("dnf", Manager::Dnf),
                ("zypper", Manager::Zypper),
            ]
            .into_iter()
            .find(|(p, _)| which(p).is_some())
            .map(|(_, m)| m)
        }
    }
}

/// The line that installs `program` with `manager`, for the user to copy and run: Coxswain never
/// runs it. `program` is what Coxswain looks for: `tesseract`, `pdftoppm`, `soffice`, `latex`,
/// `plantuml`, `pandoc`, `ocrmypdf`, `gs` (Ghostscript), `typst`, `asciidoctor-pdf`, `nerd-font` (a font with the icons), or for the desktop app `gst-good`
/// (video and sound) and `cjk-font` (Chinese, Japanese and Korean letters). `None` when that manager has no
/// package for it; the hint then says where to get it.
pub fn install_line(program: &str, manager: Manager) -> Option<String> {
    use Manager::*;
    // (pkg, pkgin, pkg_add, IPS, pacman, apt, dnf, zypper, brew, winget); empty: none.
    let row: [&str; 10] = match program {
        "tesseract" => [
            "tesseract",
            "tesseract",
            "tesseract",
            "",
            "tesseract tesseract-data-eng",
            "tesseract-ocr",
            "tesseract",
            "tesseract-ocr",
            "tesseract",
            "UB-Mannheim.TesseractOCR",
        ],
        "pdftoppm" => [
            "poppler-utils",
            "poppler-utils",
            "poppler-utils",
            "",
            "poppler",
            "poppler-utils",
            "poppler-utils",
            "poppler-tools",
            "poppler",
            "",
        ],
        "soffice" => [
            "libreoffice",
            "libreoffice",
            "libreoffice",
            "",
            "libreoffice-fresh",
            "libreoffice",
            "libreoffice",
            "libreoffice",
            "--cask libreoffice",
            "TheDocumentFoundation.LibreOffice",
        ],
        "latex" => [
            "texlive-full",
            "",
            "texlive_texmf-full",
            "ooce/application/texlive",
            "texlive-basic texlive-latexextra texlive-binextra",
            "texlive-latex-extra latexmk",
            "texlive-scheme-medium latexmk",
            "texlive-latexmk texlive-collection-latexextra",
            "--cask mactex-no-gui",
            "MiKTeX.MiKTeX",
        ],
        "plantuml" => [
            "plantuml", "", "", "", "plantuml", "plantuml", "plantuml", "plantuml", "plantuml", "",
        ],
        // 7-Zip, which reads disk images (`disk_image`); p7zip where the system has no other.
        "7z" => [
            "7-zip", "7-zip", "p7zip", "compress/7zip", "7zip", "7zip", "7zip", "7zip", "sevenzip", "7zip.7zip",
        ],
        "ocrmypdf" => [
            "", "", "ocrmypdf", "", "ocrmypdf", "ocrmypdf", "ocrmypdf", "", "ocrmypdf", "",
        ],
        // calibre's ebook-convert (`ebook`).
        "calibre" => [
            "calibre", "", "", "", "calibre", "calibre", "calibre", "calibre", "--cask calibre", "calibre.calibre",
        ],
        "gs" => [
            "ghostscript10",
            "ghostscript-agpl",
            "ghostscript",
            "",
            "ghostscript",
            "ghostscript",
            "ghostscript",
            "ghostscript",
            "ghostscript",
            "ArtifexSoftware.GhostScript",
        ],
        "typst" => [
            "typst", "typst", "typst", "", "typst", "", "typst", "typst", "typst", "Typst.Typst",
        ],
        // ffmpeg and ffprobe, for video and sound (`media`); Fedora's is ffmpeg-free.
        "ffmpeg" => [
            "ffmpeg",
            "ffmpeg7",
            "ffmpeg",
            "ooce/multimedia/ffmpeg",
            "ffmpeg",
            "ffmpeg",
            "ffmpeg-free",
            "ffmpeg",
            "ffmpeg",
            "Gyan.FFmpeg",
        ],
        // GDAL's programs, for geodata (`geo`); OmniOS and winget have none.
        "gdalinfo" => [
            "gdal", "gdal", "gdal", "", "gdal", "gdal-bin", "gdal", "gdal", "gdal", "",
        ],
        // KiCad's kicad-cli, for schematics and boards (`kicad`); OmniOS has none.
        "kicad-cli" => [
            "kicad", "kicad", "kicad", "", "kicad", "kicad", "kicad", "kicad", "--cask kicad", "KiCad.KiCad",
        ],
        // OpenSCAD, for models (`scad`); OmniOS has none, Homebrew's is a cask.
        "openscad" => [
            "openscad", "openscad", "openscad", "", "openscad", "openscad", "openscad", "openscad", "--cask openscad", "OpenSCAD.OpenSCAD",
        ],
        // smartmontools' smartctl and btrfs-progs, for Space's disk health (`health`).
        "smartctl" => [
            "smartmontools", "smartmontools", "smartmontools", "", "smartmontools", "smartmontools", "smartmontools", "smartmontools", "smartmontools", "",
        ],
        "btrfs" => ["", "", "", "", "btrfs-progs", "btrfs-progs", "btrfs-progs", "btrfsprogs", "", ""],
        // ImageMagick 7 (`magick`), for pictures (`media`).
        "magick" => [
            "ImageMagick7",
            "ImageMagick",
            "ImageMagick",
            "",
            "imagemagick",
            "imagemagick",
            "ImageMagick",
            "ImageMagick",
            "imagemagick",
            "ImageMagick.ImageMagick",
        ],
        "pandoc" => [
            "hs-pandoc",
            "pandoc-cli",
            "pandoc",
            "",
            "pandoc-cli",
            "pandoc",
            "pandoc",
            "pandoc",
            "pandoc",
            "JohnMacFarlane.Pandoc",
        ],
        // *Build PDF of AsciiDoc* (`export`); Homebrew's asciidoctor has Asciidoctor PDF in it.
        "asciidoctor-pdf" => [
            "rubygem-asciidoctor-pdf", "", "", "", "", "ruby-asciidoctor-pdf", "rubygem-asciidoctor-pdf", "", "asciidoctor", "",
        ],
        // *Export draw.io diagram* (`export`): draw.io's desktop app.
        // What the desktop app's preview and its letters need, where a notice names the line.
        "gst-good" => [
            "gstreamer1-plugins-good",
            "gst-plugins1-good",
            "gst-plugins-good",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        "cjk-font" => [
            "noto-sans-jp noto-sans-kr noto-sans-sc noto-sans-tc",
            "noto-cjk-fonts",
            "noto-cjk",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        // A git tool, for the notice when "Open in your git tool" finds none.
        // OpenBSD has no package of lazygit or tig.
        "lazygit" => [
            "lazygit",
            "lazygit",
            "",
            "",
            "lazygit",
            "lazygit",
            "",
            "lazygit",
            "lazygit",
            "JesseDuffield.lazygit",
        ],
        // The chess engines Settings lists (`chess::play::KNOWN`), from official repositories
        // only: Arch has them in the AUR alone, IPS has none. Fruit on FreeBSD and in Homebrew
        // is another program of that name.
        "stockfish" => [
            "stockfish", "stockfish", "stockfish", "", "", "stockfish", "stockfish", "stockfish", "stockfish", "Stockfish.Stockfish",
        ],
        "lc0" => ["", "", "", "", "", "", "", "", "lc0", ""],
        "ethereal-chess" => ["", "", "", "", "", "ethereal-chess", "", "", "", ""],
        "fruit" => ["", "fruit", "", "", "", "", "fruit", "", "", ""],
        "fairy-stockfish" => ["", "", "", "", "", "fairy-stockfish", "", "", "fairy-stockfish", ""],
        "tig" => [
            "tig", "tig", "", "ooce/application/tig", "tig", "tig", "tig", "tig", "tig", "",
        ],
        "nerd-font" => [
            "nerd-fonts",
            "nerd-fonts-Symbols",
            "symbolsonly-nerd-fonts",
            "",
            "ttf-nerd-fonts-symbols",
            "",
            "",
            "",
            "--cask font-symbols-only-nerd-font",
            "",
        ],
        _ => return None,
    };
    let package = row[match manager {
        Pkg => 0,
        Pkgin => 1,
        PkgAdd => 2,
        Ips => 3,
        Pacman => 4,
        Apt => 5,
        Dnf => 6,
        Zypper => 7,
        Brew => 8,
        Winget => 9,
    }];
    if package.is_empty() {
        return None;
    }
    Some(match manager {
        Pkg | Ips => format!("pkg install {package}"),
        Pkgin => format!("pkgin install {package}"),
        PkgAdd => format!("pkg_add {package}"),
        Pacman => format!("sudo pacman -S {package}"),
        Apt => format!("sudo apt install {package}"),
        Dnf => format!("sudo dnf install {package}"),
        Zypper => format!("sudo zypper install {package}"),
        Brew => format!("brew install {package}"),
        Winget => format!("winget install --id {package} -e"),
    })
}

/// Why previews have no container: neither podman nor docker is installed. On the BSDs and
/// illumos, where neither runs the previews' Linux images, the program itself is the way, and
/// the line that installs the LaTeX one says so.
pub fn no_runtime() -> String {
    let elsewhere = cfg!(any(
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "illumos",
        target_os = "solaris"
    ));
    match install("latex").filter(|_| elsewhere) {
        Some(line) => crate::t!("convert.no_runtime_here", "line" => line),
        None => crate::t!("convert.no_runtime"),
    }
}

/// The line that installs `program` here, if Coxswain knows one.
pub fn install(program: &str) -> Option<String> {
    install_line(program, Manager::here()?)
}

/// Whether a Nerd Font is installed, where that can be told: fontconfig on Linux and the BSDs,
/// the font folders on a Mac and on Windows. `None`: it cannot be told.
pub fn nerd_font() -> Option<bool> {
    let named = |name: &str| name.to_lowercase().contains("nerd");
    if cfg!(any(windows, target_os = "macos")) {
        let dirs: Vec<PathBuf> = if cfg!(windows) {
            [
                std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts")),
                crate::dirs::data_local_dir().map(|d| d.join("Microsoft/Windows/Fonts")),
            ]
            .into_iter()
            .flatten()
            .collect()
        } else {
            [
                Some(PathBuf::from("/Library/Fonts")),
                crate::dirs::home_dir().map(|h| h.join("Library/Fonts")),
            ]
            .into_iter()
            .flatten()
            .collect()
        };
        return Some(
            dirs.iter()
                .filter_map(|d| std::fs::read_dir(d).ok())
                .flatten()
                .flatten()
                .any(|e| named(&e.file_name().to_string_lossy())),
        );
    }
    let out = command("fc-list")
        .args([":", "family"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(named(&String::from_utf8_lossy(&out.stdout)))
}

/// This app's program: the AppImage file when it runs from one (the binary itself is inside a
/// mount that goes when the app closes), else the running binary.
pub fn this_app() -> std::io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(image) => Ok(PathBuf::from(image)),
        None => std::env::current_exe(),
    }
}

/// Take the PATH of the user's login shell: a Mac's Dock and launchd give the bare system one.
/// Called first thing, before other threads run, since it changes the environment.
pub fn login_path() {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    // Not in a process group of its own (`capture`): started from a terminal, a login shell
    // that touches it would be stopped. One that waits for something is ended after 10 s.
    let Ok(mut child) = command(shell).args(["-lc", "echo $PATH"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return };
    let (tx, rx) = std::sync::mpsc::channel();
    let pipe = child.stdout.take();
    std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut p) = pipe {
            let _ = (&mut p).take(64 << 10).read_to_string(&mut s);
        }
        let _ = tx.send(s);
    });
    let before = took_too_long();
    let done = wait(&mut child, Duration::from_secs(10)).is_ok_and(|s| s.success());
    let _ = took_too_long();
    if before {
        note_too_long();
    }
    // A program the rc files left running could hold the pipe open: not waited for long.
    let path = if done { rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default() } else { String::new() };
    let path = path.trim();
    if !path.is_empty() {
        // Safety: nothing else runs yet, so no other thread reads the environment.
        unsafe { std::env::set_var("PATH", path) };
    }
}

/// A command for a program other than Coxswain. In an AppImage, Coxswain's environment points
/// at the libraries and GTK files packed inside it; other programs must not load those
/// (LibreOffice stops with a symbol lookup error in the packed libcurl's companions), so every
/// setting that names the AppImage's folder loses those entries, and what the AppImage set
/// for its own window goes.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    if let Some(host) = host_path(Path::new(program.as_ref())) {
        return on_host(host.as_os_str(), true);
    }
    let mut c = Command::new(program);
    if let Some(appdir) = std::env::var_os("APPDIR") {
        outside(&mut c, Path::new(&appdir), std::env::vars_os());
    }
    #[cfg(windows)]
    // Windows gives a console program its own window when its parent has none: from the
    // desktop app and the detached helper, every git, cmd or converter would flash a black
    // box (the terminal app has a console, and its children share it, as an editor must).
    if unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() }.is_null() {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut c, CREATE_NO_WINDOW);
    }
    c
}

/// `c` without what an AppImage unpacked at `appdir` put in the environment `vars`.
fn outside(c: &mut Command, appdir: &Path, vars: impl Iterator<Item = (OsString, OsString)>) {
    for (key, value) in vars {
        if !value.to_string_lossy().contains(&*appdir.to_string_lossy()) {
            continue;
        }
        let kept: Vec<PathBuf> = std::env::split_paths(&value)
            .filter(|p| !p.starts_with(appdir) && !p.as_os_str().is_empty())
            .collect();
        match std::env::join_paths(&kept) {
            Ok(v) if !kept.is_empty() => c.env(&key, v),
            _ => c.env_remove(&key),
        };
    }
    for key in ["APPDIR", "APPIMAGE", "ARGV0", "GDK_BACKEND", "GTK_THEME"] {
        c.env_remove(key);
    }
}

/// How a watched program stopped: its exit code and its stderr (or the status text).
#[derive(Debug)]
pub struct Exited {
    pub code: Option<i32>,
    pub text: String,
}

impl std::fmt::Display for Exited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Exited {}

/// Start `c` detached, with no input or output, but watch it for `grace`: a program that
/// stops at once with an error (not found, no application for the file) reports it, where a
/// plain spawn would say nothing. One that is still running is left to itself, and reaped
/// when it ends.
pub fn spawn_watched(mut c: Command, grace: Duration) -> std::io::Result<()> {
    let mut child = c
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    while start.elapsed() < grace {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            let err = err.trim();
            let text = if err.is_empty() { status.to_string() } else { err.to_string() };
            return Err(std::io::Error::other(Exited { code: status.code(), text }));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Its errors go nowhere from here (a closed pipe would stop it), and it is reaped.
    std::thread::spawn(move || {
        if let Some(mut e) = child.stderr.take() {
            let _ = std::io::copy(&mut e, &mut std::io::sink());
        }
        let _ = child.wait();
    });
    Ok(())
}

/// `c` started in a process group of its own (Unix), so `kill_tree` ends what it starts too:
/// LibreOffice's `soffice` is a launcher whose `soffice.bin` outlived a time limit by days.
pub fn own_group(c: &mut Command) -> &mut Command {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(c, 0);
    c
}

/// `child` and everything it started, ended, and reaped. On Unix the group is killed only when
/// `child` leads it, which is a group `own_group` made; on Windows `taskkill /T` ends its tree.
pub fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        // Not reaped yet, so the pid is still this child's and its group ours.
        let pid = child.id() as libc::pid_t;
        if unsafe { libc::getpgid(pid) } == pid {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
    #[cfg(windows)]
    let _ = command("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

thread_local! {
    static TOO_LONG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a program `wait` ran on this thread ran past its time limit since the last call.
pub fn took_too_long() -> bool {
    TOO_LONG.with(|t| t.replace(false))
}

/// Notes on this thread that a program ran past its time limit, for `took_too_long`.
pub fn note_too_long() {
    TOO_LONG.with(|t| t.set(true));
}

/// Wait for `child`, ending it and what it started (`kill_tree`) when it runs past `timeout`.
pub fn wait(child: &mut Child, timeout: Duration) -> std::io::Result<ExitStatus> {
    let start = Instant::now();
    // Short at first: most programs here end in a few milliseconds.
    let mut nap = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() > timeout {
            kill_tree(child);
            note_too_long();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "took too long",
            ));
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(20));
    }
}

/// What a program wrote, to its end, of which the last 64 KiB are kept: the pipe stays open
/// until it is done, so a tool that says much is not stopped by a closed pipe.
pub fn tail(mut r: impl Read) -> String {
    const CAP: usize = 64 * 1024;
    let (mut keep, mut buf) = (Vec::new(), [0u8; 8192]);
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        keep.extend_from_slice(&buf[..n]);
        if keep.len() > 2 * CAP {
            keep.drain(..keep.len() - CAP);
        }
    }
    String::from_utf8_lossy(&keep[keep.len().saturating_sub(CAP)..]).into_owned()
}

/// What a program wrote, read to its end like `tail`; `None` when that was more than `max`
/// bytes (the rest is read and thrown away) or the read failed, so a cut result is never taken
/// for a whole one.
pub fn capped(r: impl Read, max: u64) -> Option<Vec<u8>> {
    let mut r = r.take(max.saturating_add(1));
    let mut v = vec![];
    let read = r.read_to_end(&mut v);
    let _ = std::io::copy(&mut r.into_inner(), &mut std::io::sink());
    (read.is_ok() && v.len() as u64 <= max).then_some(v)
}

/// `program` with `args` at the lowest priority, no input, its output kept up to `max` bytes;
/// `None` when it fails or runs past `timeout`.
pub fn output(
    program: &std::path::Path,
    args: &[&std::ffi::OsStr],
    timeout: Duration,
    max: u64,
) -> Option<Vec<u8>> {
    let mut c = low(program);
    c.args(args);
    capture(c, timeout, max)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| o.stdout)
}

/// What `c` prints, with no input, given `timeout`: its output up to `max` bytes, and up to
/// 64 KB of its complaints. Both are read while it runs, so a long output never fills a pipe
/// and holds it up; whatever is past the limit is drained.
pub fn capture(
    mut c: Command,
    timeout: Duration,
    max: u64,
) -> std::io::Result<std::process::Output> {
    fn drain(
        pipe: Option<impl Read + Send + 'static>,
        max: u64,
    ) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut v = vec![];
            if let Some(mut p) = pipe {
                let _ = (&mut p).take(max).read_to_end(&mut v);
                let _ = std::io::copy(&mut p, &mut std::io::sink());
            }
            v
        })
    }
    own_group(&mut c)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn()?;
    let (out, err) = (
        drain(child.stdout.take(), max),
        drain(child.stderr.take(), 64 << 10),
    );
    let status = wait(&mut child, timeout)?;
    Ok(std::process::Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// What a command the user ran printed (`run_stoppable`).
#[derive(Debug, Default)]
pub struct Ran {
    /// Its output.
    pub out: Vec<u8>,
    /// Its complaints; with `out`, `cap` bytes at most.
    pub err: Vec<u8>,
    /// How it ended; none when it was stopped or cut and had not ended by itself.
    pub status: Option<ExitStatus>,
    /// It printed more than `cap` bytes: it was ended there.
    pub cut: bool,
    /// `stop` was set: it was ended.
    pub stopped: bool,
}

/// Run `c` in `dir` with no input, keeping what it prints up to `cap` bytes in all. Past `cap`
/// it is ended (`cut`), and so it is when `stop` is set (`stopped`): only its own process, by
/// its PID; what it started ends when it next writes to the pipes, which are closed then. What
/// was printed until then is kept, also of a side whose pipe a program it started still holds.
/// A command that prints for ever (`yes`) costs `cap` bytes; one that never ends (`tail -f`)
/// lasts until it is stopped.
pub fn run_stoppable(mut c: Command, dir: &Path, cap: usize, stop: &std::sync::atomic::AtomicBool) -> std::io::Result<Ran> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    let mut child = c.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // Both sides' bytes, appended as they come: taken as they are when it ends or is ended.
    let kept: Arc<Mutex<[Vec<u8>; 2]>> = Arc::default();
    let full = Arc::new(AtomicBool::new(false));
    // Set when it is ended: a reader stops at its next read and closes its pipe.
    let over = Arc::new(AtomicBool::new(false));
    let (done, finished) = mpsc::channel::<()>();
    let read = |side: usize, pipe: Option<Box<dyn Read + Send>>| {
        let (kept, full, over, done) = (kept.clone(), full.clone(), over.clone(), done.clone());
        std::thread::spawn(move || {
            if let Some(mut p) = pipe {
                let mut buf = vec![0u8; 64 << 10];
                while !over.load(Ordering::Relaxed) {
                    let n = match p.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let mut k = kept.lock().unwrap_or_else(|e| e.into_inner());
                    let room = cap - k[0].len() - k[1].len();
                    k[side].extend_from_slice(&buf[..n.min(room)]);
                    if n > room {
                        full.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
            let _ = done.send(());
        });
    };
    read(0, child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    read(1, child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    drop(done);
    let mut ran = Ran::default();
    let (mut open, mut ended) = (2, None);
    loop {
        if stop.load(Ordering::Relaxed) || full.load(Ordering::SeqCst) {
            ran.stopped = stop.load(Ordering::Relaxed);
            ran.cut = full.load(Ordering::SeqCst);
            break;
        }
        if ended.is_none() {
            match child.try_wait() {
                Ok(s) => ended = s,
                Err(_) => break,
            }
        }
        // Ended, and both pipes closed: what a program it started in the background still
        // writes is waited for too, as a shell would, until it is stopped.
        if open == 0 && ended.is_some() {
            break;
        }
        match finished.recv_timeout(Duration::from_millis(20)) {
            Ok(()) => open -= 1,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => open = 0,
        }
    }
    over.store(true, Ordering::Relaxed);
    if ended.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let [out, err] = std::mem::take(&mut *kept.lock().unwrap_or_else(|e| e.into_inner()));
    (ran.out, ran.err, ran.status) = (out, err, ended);
    Ok(ran)
}

/// `program` at the lowest priority the platform offers.
pub fn low(program: &std::path::Path) -> Command {
    // A host program gets the host's nice, which can start it.
    let host = host_path(program);
    let nice = if host.is_some() {
        Some(Path::new(HOST).join("usr/bin/nice"))
    } else {
        which("nice")
    };
    match nice.filter(|_| cfg!(unix)) {
        Some(nice) => {
            let mut c = command(nice);
            c.args(["-n", "19"]).arg(host.as_deref().unwrap_or(program));
            c
        }
        None => {
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut c = command(program);
            #[cfg(windows)]
            // IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW
            std::os::windows::process::CommandExt::creation_flags(
                &mut c,
                0x0000_0040 | 0x0800_0000,
            );
            c
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command that prints without end costs the cap's worth of bytes, not the app's memory,
    /// and is ended there (#1796).
    #[cfg(unix)]
    #[test]
    fn a_command_that_prints_for_ever_is_cut_at_the_cap() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut c = command("sh");
        c.args(["-c", "yes"]);
        let ran = run_stoppable(c, &std::env::temp_dir(), 100_000, &stop).unwrap();
        assert!(ran.cut && !ran.stopped);
        assert_eq!(ran.out.len() + ran.err.len(), 100_000, "the cap's worth, counted");
        assert!(ran.out.starts_with(b"y\ny\n"));
        // One that ends by itself is kept whole, its output then its complaints.
        let mut c = command("sh");
        c.args(["-c", "echo out; echo err >&2; exit 3"]);
        let ran = run_stoppable(c, &std::env::temp_dir(), 100_000, &stop).unwrap();
        assert_eq!((ran.out.as_slice(), ran.err.as_slice(), ran.cut, ran.stopped), (&b"out\n"[..], &b"err\n"[..], false, false));
        assert_eq!(ran.status.and_then(|s| s.code()), Some(3));
    }

    /// A command that never ends by itself (`tail -f`) ends when it is stopped.
    #[cfg(unix)]
    #[test]
    fn a_command_that_never_ends_is_stopped() {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let s = stop.clone();
        std::thread::spawn(move || {
            let mut c = command("sh");
            c.args(["-c", "echo started; exec sleep 100000"]);
            let _ = tx.send(run_stoppable(c, &std::env::temp_dir(), 1 << 20, &s).unwrap());
        });
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let ran = rx.recv_timeout(crate::test_limit(Duration::from_secs(10))).expect("stopped");
        assert!(ran.stopped && !ran.cut && ran.status.is_none());
    }

    /// Stopped while a program it started still holds its pipe, printing nothing more: what it
    /// printed so far is kept, and the stop does not wait for that program.
    #[cfg(unix)]
    #[test]
    fn a_stopped_command_keeps_what_it_printed() {
        let dir = std::env::temp_dir().join(format!("coxswain-run-stop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let (s, d) = (stop.clone(), dir.clone());
        std::thread::spawn(move || {
            // `sleep` in the background holds the pipe; its PID is written down to end it after.
            let mut c = command("sh");
            c.args(["-c", "echo hi; sleep 100000 & echo $! > pid; touch started; wait"]);
            let _ = tx.send(run_stoppable(c, &d, 1 << 20, &s).unwrap());
        });
        // Stopped once it is running: the state of the code, the limit only against a hang.
        let limit = std::time::Instant::now() + crate::test_limit(Duration::from_secs(10));
        while !dir.join("started").exists() {
            assert!(std::time::Instant::now() < limit, "never started");
            std::thread::yield_now();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let ran = rx.recv_timeout(crate::test_limit(Duration::from_secs(10))).expect("stopped without waiting for the program it started");
        let pid: i32 = std::fs::read_to_string(dir.join("pid")).unwrap().trim().parse().unwrap();
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(ran.stopped);
        assert_eq!(ran.out, b"hi\n", "what it printed before the stop");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A runtime that never answers (stuck on a stale lock) does not hold the asking thread for
    /// ever: its image size is unknown once the limit has passed (#1816).
    #[cfg(unix)]
    #[test]
    fn a_stuck_runtime_is_not_waited_for_for_ever() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("coxswain-stuck-rt-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (rt, started) = (d.join("podman"), d.join("started"));
        std::fs::write(&rt, format!("#!/bin/sh\ntouch '{}'\nexec sleep 600\n", started.display())).unwrap();
        std::fs::set_permissions(&rt, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let asked = rt.clone();
        std::thread::spawn(move || tx.send(image_size_within(&asked, "x", Duration::from_secs(1))).unwrap());
        // Only a guard against a hang: the answer itself proves it.
        assert_eq!(rx.recv_timeout(crate::test_limit(Duration::from_secs(10))).expect("image_size waited for ever"), None);
        assert!(started.exists(), "the runtime was asked");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn quoting_follows_sh_and_cmd() {
        use Quoted::*;
        let q = quoting(r#"a 'b' "c\"d" \'e"#, true);
        assert_eq!((q[0], q[3], q[8], q[10], q[11], q[15]), (No, Single, Double, Double, Double, No));
        // cmd.exe: no single quotes, `^` escapes.
        let q = quoting(r#"it's "a" ^"b"#, false);
        assert_eq!((q[3], q[6], q[11]), (No, Double, No));
    }

    #[test]
    fn quoting_sees_substitutions_ansi_quotes_and_comments() {
        use Quoted::*;
        let at = |line: &str, needle: &str| quoting(line, true)[line.find(needle).unwrap()];
        assert_eq!(at(r#"a "$(b "@")""#, "@"), Double);
        assert_eq!(at(r#"a "$(b @)""#, "@"), No);
        assert_eq!(at("a \"`b @`\"", "@"), No);
        assert_eq!(at(r"a $'it\'s' '@'", "@"), Single);
        assert_eq!(at(r"a \@", "@"), Escaped);
        assert_eq!(at("# it's\n'@'", "@"), Single);
        assert_eq!(at("a#'b' @", "@"), No, "a # inside a word starts no comment");
    }

    /// A placeholder inside the line's own quotes gets a word that sh reads as that word,
    /// never as code (#1816).
    #[cfg(unix)]
    #[test]
    fn put_keeps_a_word_one_word_inside_quotes() {
        let evil = "$(echo INJECTED) x'y";
        let w = crate::config::quote(evil);
        for line in ["printf '%s\\n' @", "printf '%s\\n' \"@\"", "printf '%s\\n' '@'", "printf '%s\\n' \"[@]\"", "printf '%s\\n' \"$(printf '%s' @)\"", "printf '%s\\n' \\@"] {
            let out = std::process::Command::new("sh").arg("-c").arg(put(line, "@", &w)).output().unwrap();
            let want = if line.contains('[') { format!("[{evil}]\n") } else { format!("{evil}\n") };
            assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{line}");
        }
    }

    #[test]
    fn tail_reads_to_the_end_and_keeps_the_last_part() {
        let said = "x".repeat(300 * 1024) + "\nthe error\n";
        let kept = tail(said.as_bytes());
        assert_eq!(kept.len(), 64 * 1024);
        assert!(kept.ends_with("the error\n"));
    }

    #[test]
    fn capped_never_passes_a_cut_output() {
        assert_eq!(capped(&b"12345"[..], 5).as_deref(), Some(&b"12345"[..]));
        assert_eq!(capped(&b"123456"[..], 5), None);
        assert_eq!(capped(&b""[..], 5).as_deref(), Some(&b""[..]));
    }

    #[test]
    #[cfg(unix)]
    fn tools_spawn_watched_reports_a_quick_failure() {
        let mut c = Command::new("sh");
        c.args(["-c", "echo nope >&2; exit 3"]);
        let err = spawn_watched(c, Duration::from_secs(2)).unwrap_err();
        assert_eq!(err.to_string(), "nope");
        assert_eq!(err.get_ref().unwrap().downcast_ref::<Exited>().unwrap().code, Some(3));
        let mut c = Command::new("sh");
        c.args(["-c", "sleep 2"]);
        assert!(spawn_watched(c, Duration::from_millis(100)).is_ok());
    }

    #[test]
    fn tools_say_how_to_install_what_is_missing() {
        assert_eq!(
            install_line("tesseract", Manager::Pkg).as_deref(),
            Some("pkg install tesseract")
        );
        assert_eq!(
            install_line("7z", Manager::Pkg).as_deref(),
            Some("pkg install 7-zip")
        );
        assert_eq!(
            install_line("7z", Manager::Winget).as_deref(),
            Some("winget install --id 7zip.7zip -e")
        );
        assert_eq!(
            install_line("pdftoppm", Manager::Apt).as_deref(),
            Some("sudo apt install poppler-utils")
        );
        assert_eq!(
            install_line("soffice", Manager::Brew).as_deref(),
            Some("brew install --cask libreoffice")
        );
        assert_eq!(
            install_line("latex", Manager::Winget).as_deref(),
            Some("winget install --id MiKTeX.MiKTeX -e")
        );
        assert_eq!(
            install_line("plantuml", Manager::Dnf).as_deref(),
            Some("sudo dnf install plantuml")
        );
        assert_eq!(
            install_line("pdftoppm", Manager::Winget),
            None,
            "no package: the hint says where to get it"
        );
        assert_eq!(install_line("nope", Manager::Pacman), None);
        assert_eq!(
            install_line("pdftoppm", Manager::Pkgin).as_deref(),
            Some("pkgin install poppler-utils")
        );
        assert_eq!(
            install_line("tesseract", Manager::PkgAdd).as_deref(),
            Some("pkg_add tesseract")
        );
        assert_eq!(
            install_line("gst-good", Manager::Pkg).as_deref(),
            Some("pkg install gstreamer1-plugins-good")
        );
        assert_eq!(
            install_line("gst-good", Manager::PkgAdd).as_deref(),
            Some("pkg_add gst-plugins-good")
        );
        assert_eq!(install_line("tig", Manager::PkgAdd), None);
        // OmniOS: 7-Zip in its core repository, tig in omnios-extra; OpenBSD and NetBSD: Typst.
        assert_eq!(install_line("7z", Manager::Ips).as_deref(), Some("pkg install compress/7zip"));
        assert_eq!(install_line("tig", Manager::Ips).as_deref(), Some("pkg install ooce/application/tig"));
        assert_eq!(install_line("typst", Manager::PkgAdd).as_deref(), Some("pkg_add typst"));
        assert_eq!(install_line("typst", Manager::Pkgin).as_deref(), Some("pkgin install typst"));
        assert_eq!(install_line("ocrmypdf", Manager::PkgAdd).as_deref(), Some("pkg_add ocrmypdf"));
        assert_eq!(
            install_line("gst-good", Manager::Apt),
            None,
            "Linux: the notice names the packages of each distribution"
        );
        if cfg!(target_os = "freebsd") {
            assert_eq!(Manager::here(), Some(Manager::Pkg));
        }
    }

    #[test]
    fn tools_run_with_a_limit() {
        assert_eq!(which("no-such-program-coxswain"), None);
        assert!(this_app().is_ok());
        #[cfg(unix)]
        {
            let sh = which("sh").unwrap();
            let args = |s: &str| {
                [std::ffi::OsStr::new("-c"), std::ffi::OsStr::new(s)].map(|a| a.to_owned())
            };
            let run = |s: &str, t: u64, max: u64| {
                output(
                    &sh,
                    &args(s).iter().map(|a| a.as_os_str()).collect::<Vec<_>>(),
                    Duration::from_millis(t),
                    max,
                )
            };
            assert_eq!(run("echo hello", 5000, 100), Some(b"hello\n".to_vec()));
            assert_eq!(
                run("yes | head -n 50000", 5000, 10).map(|v| v.len()),
                Some(10),
                "cut at the limit, the rest drained"
            );
            assert_eq!(run("exit 3", 5000, 100), None);
            // Stopped at the time limit, not waited for: a sleep that ran out would have said
            // Some(nothing), the time limit is noted, and the call returns long before the sleep
            // would end (600 s, past the hang guard on the slowest machine).
            let (tx, rx) = std::sync::mpsc::channel();
            let (sh2, a) = (sh.clone(), args("sleep 600"));
            std::thread::spawn(move || {
                let out = output(&sh2, &a.iter().map(|a| a.as_os_str()).collect::<Vec<_>>(), Duration::from_millis(200), 100);
                let _ = tx.send((out, took_too_long(), took_too_long()));
            });
            let (out, noted, again) = rx
                .recv_timeout(crate::test_limit(Duration::from_secs(5)))
                .expect("the sleep was waited for, not stopped at the time limit");
            assert_eq!(out, None);
            assert!(noted && !again, "noted once");
            // A launcher whose child outlives it, as LibreOffice's soffice and soffice.bin:
            // both are gone at the time limit, not only the launcher.
            let dir = std::env::temp_dir().join(format!("coxswain-tree-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let pid = dir.join("pid");
            let script = format!("sleep 600 & echo $! > '{}'; wait", pid.display());
            assert_eq!(run(&script, 1000, 100), None);
            let child: i32 = std::fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
            let gone = Instant::now();
            // Killed, then reaped by init: gone within moments.
            while unsafe { libc::kill(child, 0) } == 0 && gone.elapsed() < crate::test_limit(Duration::from_secs(10)) {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_ne!(unsafe { libc::kill(child, 0) }, 0, "the forked child is gone too");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn tools_hand_a_host_program_its_environment() {
        let mut c = on_host("/usr/bin/plantuml".as_ref(), true);
        c.arg("-tsvg")
            .env("PLANTUML_SECURITY_PROFILE", "ALLOWLIST")
            .current_dir("/home/me");
        let h = hosted(c);
        let args: Vec<_> = h
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "--host",
                "--watch-bus",
                "--env=PLANTUML_SECURITY_PROFILE=ALLOWLIST",
                "/usr/bin/plantuml",
                "-tsvg"
            ]
        );
        assert_eq!(h.get_current_dir(), Some(Path::new("/home/me")));
        let mut c = Command::new("git");
        c.env("GIT_OPTIONAL_LOCKS", "0");
        assert_eq!(
            hosted(c).get_envs().count(),
            1,
            "a program inside keeps its environment"
        );
        assert_eq!(
            host_path(Path::new("/run/host/usr/bin/tesseract")).is_some(),
            flatpak().is_some(),
            "outside a Flatpak nothing is the host's"
        );
    }

    /// AppImages are Linux's, with `:` between the folders of a path list.
    #[cfg(unix)]
    #[test]
    fn tools_start_programs_without_the_appimage_inside() {
        let mut c = Command::new("soffice");
        let vars = [
            (
                "LD_LIBRARY_PATH",
                "/tmp/.mount_Cox/usr/lib/:/tmp/.mount_Cox/usr/lib64/:/opt/lib",
            ),
            ("GTK_PATH", "/tmp/.mount_Cox//usr/lib/gtk-3.0"),
            ("XDG_DATA_DIRS", "/tmp/.mount_Cox/usr/share:/usr/share"),
            ("HOME", "/home/me"),
        ];
        outside(
            &mut c,
            Path::new("/tmp/.mount_Cox"),
            vars.iter()
                .map(|(k, v)| (OsString::from(k), OsString::from(v))),
        );
        let env: Vec<(String, Option<String>)> = c
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!(
            get("LD_LIBRARY_PATH"),
            Some(Some("/opt/lib".into())),
            "only the AppImage's own folders go"
        );
        assert_eq!(get("XDG_DATA_DIRS"), Some(Some("/usr/share".into())));
        assert_eq!(
            get("GTK_PATH"),
            Some(None),
            "all of it the AppImage's: gone"
        );
        assert_eq!(
            (get("HOME"), get("GDK_BACKEND")),
            (None, Some(None)),
            "the rest as it is; what the AppImage set for its window goes"
        );
    }
}
