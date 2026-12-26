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
/// Enter, a git tool), its file names put in by `word` or `var`, and the values it names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub cmd: String,
    /// The values the line names: on Windows as `%COXSWAIN_n%` (`word`), on Unix as
    /// `"${COXSWAIN_n}"` (`var`), set at the start of the line by `command`.
    pub env: Vec<(String, String)>,
}

impl From<String> for Line {
    fn from(cmd: String) -> Line {
        Line { cmd, env: vec![] }
    }
}

/// Where a placeholder may stand in a command line sh reads, as `places` finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// An argument of a command, outside quotes: its value goes in as `"${COXSWAIN_n}"`.
    Plain,
    /// An argument of a command, inside `"…"`: its value goes in as `${COXSWAIN_n}`.
    Double,
    /// An argument of a command, inside `'…'`: the quote is closed around its value
    /// (`'"${COXSWAIN_n}"'`).
    Single,
    /// Anywhere else.
    Refused,
}

/// Builtins that take names or sums, not data: bash evaluates `let x=a[$(cmd)]` and
/// `read`'s, `declare`'s and `unset`'s names, ksh `shift`'s and `exit`'s numbers, and `eval`,
/// `source` and `trap` run their words.
const TAKES_NAMES: &[&str] = &[
    "let", "declare", "typeset", "local", "export", "readonly", "unset", "read", "mapfile", "readarray", "getopts", "eval",
    "source", ".", "trap", "alias", "[[", "shift", "exit", "return", "break", "continue", "integer", "float", "nameref",
];
/// Words that leave the next word the command: reserved words, and programs that run the
/// program their arguments name (`command let …` is `let`).
const BEFORE_COMMAND: &[&str] = &[
    "if", "then", "else", "elif", "do", "while", "until", "!", "time", "coproc", "function", "command", "builtin", "exec", "env",
    "nohup", "sudo", "doas", "nice", "setsid", "stdbuf", "xargs",
];
/// Shells and interpreters (a version may follow the name: `python3.12`, `pypy3`): their first
/// positional argument is the program they run (a script, or the code itself after a shell's
/// `-c`), and their options may hold code (`-e`, `--eval`).
const SHELLS: &[&str] = &[
    "sh", "bash", "dash", "zsh", "ksh", "mksh", "oksh", "ash", "yash", "busybox", "fish", "csh", "tcsh", "pwsh", "powershell", "nu",
    "elvish", "xonsh", "rc", "python", "pypy", "perl", "ruby", "node", "nodejs", "deno", "bun", "php", "lua", "tclsh", "osascript",
    "cmd", "Rscript", "julia", "guile", "racket", "sbcl", "jshell",
];
/// Other programs that run code they are given: awk's and sed's first positional argument is
/// their program text; find runs what follows `-exec`; an editor runs what its options say.
const RUNS_CODE: &[&str] = &["$", "awk", "gawk", "mawk", "nawk", "sed", "gsed", "find", "vim", "nvim", "vi", "ex", "emacs"];
/// Options that, for any program, take a command line: a name built into a longer word after
/// one (`xterm -e "vim %f"`) is read as code once more.
const COMMAND_LINE_OPTIONS: &[&str] = &["-c", "-e", "-E", "-x", "-r", "-p", "-ex", "--run", "--command", "--exec", "--eval", "--print"];
/// Programs that hand their words to a shell once more: any argument is code to them.
const RESHELLS: &[&str] = &["watch", "ssh", "tmux", "script", "flock", "su", "runuser", "nix-shell"];
/// An editor's options whose value it runs or reads as code (`vim -c`, `emacs --eval`).
const EDITOR_CODE_OPTIONS: &[&str] = &[
    "-c", "-S", "-s", "-u", "-U", "-i", "-T", "-t", "-q", "-w", "-W", "-x", "--cmd", "--startuptime", "-l", "--load", "-f", "--funcall",
    "--eval", "--execute", "--script", "-eval", "-execute", "-load", "-funcall", "-script",
];

/// The name of a program as the lists above have it: `/usr/bin/python3.12` is `python`, and a
/// word whose base name holds a `$` (`$SHELL`, `/bin/$X`, `python$V`) is `$`: which program it
/// is cannot be told.
fn program(word: &str) -> &str {
    let base = word.rsplit('/').next().unwrap_or(word);
    // `$X`, `/bin/$X`, `python$V`, `/bin/s[h]`: which program cannot be told
    // (`$HOME/bin/python3` can).
    if base.contains(['$', '*', '?']) || (base.contains('[') && base != "[" && base != "[[") {
        return "$";
    }
    let name = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-');
    if SHELLS.contains(&name) || RUNS_CODE.contains(&name) { name } else { base }
}

/// Programs known to run none of their arguments: a shell's or interpreter's name among
/// them is data (`grep sed %f`).
const RUNS_NO_ARGUMENT: &[&str] = &[
    "cd", "pushd", "lp", "lpr", "grep", "egrep", "fgrep", "rg", "ag", "echo", "printf", "cat", "bat", "less", "more", "head", "tail", "wc", "ls", "cp", "mv", "rm",
    "mkdir", "rmdir", "touch", "ln", "chmod", "chown", "file", "stat", "du", "sort", "uniq", "cut", "tr", "diff", "cmp", "man", "zip",
    "unzip", "tar", "gzip", "xz", "bzip2", "zstd", "xdg-open", "open", "notify-send", "code", "gimp", "sha256sum", "sha256", "shasum",
    "cksum", "digest",
];

/// The words of a simple command that may be the program it runs: its command word, and every
/// later word that names a shell, a code runner, a re-reader or a variable (`foo bash -c`,
/// `sudo -u x sh`), unless the command word is known to run none of its arguments.
fn programs(words: &[String], k: usize) -> impl Iterator<Item = (usize, &str)> {
    let plain = RUNS_NO_ARGUMENT.contains(&program(&words[k]));
    words.iter().enumerate().skip(k).filter(move |(i, w)| {
        let p = program(w);
        // A `$` word with a blank in it is text only as the code right after a shell's `-c`
        // (`fish -c 'for f in $argv; …'`); anywhere else it may be a program.
        let text = p == "$"
            && w.contains(char::is_whitespace)
            && *i >= k + 2
            && matches!(words[i - 1].as_str(), "-c" | "--command")
            && words[k..i - 1].iter().any(|v| SHELLS.contains(&program(v)));
        *i == k || (!plain && !text && (SHELLS.contains(&p) || RUNS_CODE.contains(&p) || RESHELLS.contains(&p)))
    }).map(|(i, w)| (i, program(w)))
}

/// Programs known to take names as data anywhere on their command line.
const SAFE_PROGRAMS: &[&str] = &[
    "echo", "printf", "cat", "bat", "less", "more", "head", "tail", "wc", "ls", "cp", "mv", "rm", "mkdir", "rmdir", "touch", "ln", "chmod",
    "file", "stat", "du", "sort", "uniq", "diff", "cmp", "grep", "egrep", "fgrep", "rg", "zip", "unzip", "7z", "tar", "gzip", "gunzip",
    "xz", "bzip2", "zstd", "xdg-open", "open", "gio", "notify-send", "code", "codium", "gimp", "inkscape", "scid", "vim", "nvim", "emacs",
    "sha256sum", "sha256", "shasum", "cksum", "digest", "md5sum", "b2sum", "test", "[", "true", "cd", "pushd", "lp", "lpr", "printenv",
];
/// Terminals: a name only as the folder they open in (`--working-directory=%d`), never what
/// they run (`xterm -e %f` falls back to `sh -c`).
const TERMINAL_PROGRAMS: &[&str] = &[
    "alacritty", "kitty", "wezterm", "ghostty", "foot", "footclient", "konsole", "gnome-terminal", "ptyxis", "kgx", "lxterminal", "tilix",
    "xfce4-terminal", "mate-terminal", "terminator", "qterminal", "urxvt", "xterm", "st", "x-terminal-emulator",
];
/// Terminals that hand the command they run on as its words, and the words that introduce it
/// there (`""`: its first word that is no option). The others (gnome-terminal through its
/// server, xfce4-terminal, mate-terminal, lxterminal, terminator, x-terminal-emulator, st)
/// get no name in what they run.
const TERMINAL_LAUNCH: &[(&str, &[&str])] =
    &[("xterm", &["-e"]), ("alacritty", &["-e"]), ("konsole", &["-e"]), ("foot", &["", "--"]), ("kitty", &["", "--"]), ("wezterm", &["--"])];
const FOLDER_OPTIONS: &[&str] = &["--working-directory", "--workdir", "--directory", "--cwd", "-cd", "-D"];
/// tar's long options that only name data: any other one puts tar on the strict path.
const TAR_DATA_OPTIONS: &[&str] = &[
    "--exclude", "--file", "--directory", "--create", "--extract", "--get", "--list", "--verbose", "--gzip", "--gunzip", "--bzip2", "--xz", "--zstd", "--lzip", "--lzma",
    "--auto-compress", "--files-from", "--strip-components", "--append", "--update", "--preserve-permissions", "--same-permissions", "--keep-old-files", "--overwrite",
    "--no-recursion", "--recursion", "--wildcards", "--exclude-vcs", "--one-file-system", "--totals", "--gzip", "--numeric-owner", "--owner", "--group", "--mode", "--mtime",
    "--sort", "--transform", "--null", "--show-transformed-names",
];
/// Options that run a command of their own (tar's scripts and checkpoints, zip's test
/// command): with one on the line every word of the command is checked.
const RUNNER_OPTIONS: &[&str] = &["--rsh-command", "--rmt-command", "--info-script", "--new-volume-script", "--checkpoint-action", "--unzip-command", "--to-command", "--use-compress-program"];
/// Options that hand their value to a shell or run it with words split, for any program.
const REREADING_OPTIONS: &[&str] = &["--to-command", "--use-compress-program", "--pre", "--compress-program", "--pager", "--rsh"];
/// What `git` may do with a name anywhere: none of these runs it.
const SAFE_GIT: &[&str] = &["add", "blame", "commit", "diff", "log", "mv", "restore", "rm", "show", "status"];
/// Shells whose `-c 'code' name…` keeps the names as positional parameters.
const POSITIONAL_SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "mksh", "oksh", "ash", "yash", "fish"];
/// Programs that hand what they are given to a shell or run it as a command.
const DANGERS: &[&str] = &[
    "watch", "ssh", "su", "runuser", "xargs", "at", "batch", "tmux", "screen", "script", "flock", "nix-shell", "eval", "source", ".",
    "parallel", "swaymsg", "i3-msg", "hyprctl", "adb", "mosh", "autossh", "watchexec", "hyperfine", "sg",
];

/// The user menu's rule over the whole line (#1816), on top of `places`: no command on it is a
/// named danger (a shell or interpreter but in `prog script.sh …` or `sh -c '…' _ names…`,
/// perl ever, a re-reader, `find -exec`, `sudo -s`, `env -S`, `eval`, a program word with `$`
/// or a glob); and a name given to a program not on `SAFE_PROGRAMS` is a whole argument, not
/// after an option that may take code (`mpv %f`, `ffmpeg -i %f`; not `foo -e %f`, `mpv --script=%f`). `%f`, `%d` and `%s` are the placeholders.
pub fn menu_line(line: &str) -> bool {
    let placeholder = |w: &str| {
        let w = w.replace("%%", "");
        w.contains("%f") || w.contains("%d") || w.contains("%s")
    };
    names_stay_data(line, &placeholder, true)
}

/// The line's rule for `line` (a template, or fixed `sh -c` code) whose names are the words
/// `placeholder` says.
/// `splits`: the shell splits an unquoted variable (fish does not).
fn names_stay_data(line: &str, placeholder: &dyn Fn(&str) -> bool, splits: bool) -> bool {
    let commands = commands(line);
    let named = commands.iter().any(|(c, _)| c.iter().any(|w| placeholder(&w.raw)));
    if !named {
        return commands.iter().all(|(c, _)| menu_command(c, placeholder));
    }
    let keyword = |w: &&MenuWord| matches!(w.text.as_str(), "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "!" | "done" | "fi");
    // A variable that took a name (`for f in %s`, `set -- %s`, `x=%f`) used unquoted would split
    // it, and a `$(…)` on such a line is not followed.
    let takes = commands.iter().any(|(c, _)| {
        let first = c.iter().find(|w| !keyword(w));
        let loops = first.is_some_and(|w| matches!(w.text.as_str(), "for" | "select" | "set"));
        let assigns = c.iter().any(|w| w.text.split_once('=').is_some_and(|(n, v)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && placeholder(v)));
        (loops && c.iter().any(|w| placeholder(&w.raw))) || assigns
    });
    // Into a folder by its name (`cd %d`), the current folder's name is one too.
    let enters = commands.iter().any(|(c, _)| {
        let words = command_words(c);
        matches!(program_at(&words), Program::At(i) if matches!(words[i].text.as_str(), "cd" | "pushd")) && c.iter().any(|w| placeholder(&w.raw))
    });
    if (takes || enters) && ((splits && !dollars_quoted(line)) || line.contains("$(") || line.contains('`')) {
        return false;
    }
    // The folder's name, unquoted or through `pwd` (`tar czf x.tgz $PWD`, `$(pwd)`).
    if !dollars_quoted_if(line, &|rest| rest.starts_with("PWD") || rest.starts_with("{PWD")) {
        return false;
    }
    // The entry runs in the panel's folder, so any substitution may print a name: backquotes
    // never, `$(…)` only inside `"…"` and holding no expansion of its own
    // (`tar czf "b-$(date +%F).tgz" %s`).
    // (An arithmetic `$((2 + 3))` of numbers alone is no substitution.)
    let arithmetic = |inner: &str| inner.starts_with('(') && inner.ends_with(')') && inner.chars().all(|c| c.is_ascii_digit() || " ()+-*/%<>=!&|^~".contains(c));
    if substitutions(line).iter().any(|(inner, quoted, tick)| !arithmetic(inner) && (*tick || !quoted || inner.contains(['$', '`']))) {
        return false;
    }
    // A process substitution takes what is written like a pipe.
    if line.contains(">(") {
        return false;
    }
    // A here-document or here-string on a line with a name.
    if line.contains("<<") {
        return false;
    }
    // A line that writes a name to a file reads files only into programs that run nothing
    // (`echo %f > list; sh < list`).
    // (`echo %f > list; sh list`, `sort -o list`, `tee list`): after a write to a file every
    // later command runs nothing it reads. Not `>/dev/null`, `2>&1`.
    let writes = |c: &[MenuWord]| {
        c.iter().enumerate().any(|(j, w)| {
            let t = w.text.trim_start_matches(|c: char| c.is_ascii_digit());
            // `<>list` opens it for writing too.
            let Some(rest) = t.strip_prefix('>').or_else(|| t.strip_prefix("<>")) else {
                return false;
            };
            let target = rest.trim_start_matches(['>', '|']);
            let target = if target.is_empty() { c.get(j + 1).map_or("", |n| n.text.as_str()) } else { target };
            // `2>&1`, `>&2`, `>&-` duplicate; `>&list`, `&>list` write.
            let dup = target.strip_prefix('&').is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit() || c == '-'));
            target != "/dev/null" && !dup
        }) || program_of(c).is_some_and(|p| p == "tee")
            || c.iter().any(|w| w.text == "--output" || w.text.starts_with("--output=") || (w.text.starts_with("-o") && !w.text.starts_with("--")))
    };
    // Anywhere on the line, before the write too (a loop runs it again): no other command
    // that reads a file, through `<` or an argument, into a program that may run it.
    // (A command alone on its line has nothing else to read what it writes: `pandoc -o x.pdf %f`.)
    if commands.iter().filter(|(c, _)| !c.is_empty()).count() > 1 && commands.iter().any(|(c, _)| writes(c)) {
        let reads = |c: &[MenuWord]| {
            let words = command_words(c);
            let into = c.iter().any(|w| w.text.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with('<'));
            match program_at(&words) {
                // (`command_words` leaves out redirections and their targets.)
                Program::At(i) => !RUNS_NO_ARGUMENT.contains(&program(&words[i].text)) && (into || i + 1 < words.len()),
                Program::None => false,
                Program::Unsure => true,
            }
        };
        if commands.iter().any(|(c, _)| !c.is_empty() && reads(c)) {
            return false;
        }
    }
    // Every `$` expansion on a line with a name counts as one (`cd %d; sh -c "$PWD"`, `read x
    // <<< %f; $x`): variables are not followed. Not inside `'…'`, where `$` is no expansion.
    let tainted = |w: &str| placeholder(w) || expands(w);
    let placeholder: &dyn Fn(&str) -> bool = &tainted;
    pipes_keep_names(&commands, placeholder) && commands.iter().all(|(c, _)| menu_command(c, placeholder))
}

/// The `$(…)` and `` `…` `` of `line` outside `'…'`: each one's text, whether it stands in
/// `"…"`, and whether it is a backquote (one that does not close runs to the end).
fn substitutions(line: &str) -> Vec<(String, bool, bool)> {
    let chars: Vec<char> = line.chars().collect();
    let (mut out, mut i, mut single, mut double) = (vec![], 0, false, false);
    while i < chars.len() {
        match chars[i] {
            '\\' if !single => i += 1,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '$' if !single && chars.get(i + 1) == Some(&'(') => {
                let (mut depth, mut j) = (1, i + 2);
                while j < chars.len() && depth > 0 {
                    match chars[j] {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                out.push((chars[i + 2..j.saturating_sub(usize::from(depth == 0)).max(i + 2)].iter().collect(), double, false));
                i = j;
                continue;
            }
            '`' if !single => {
                let j = chars[i + 1..].iter().position(|&c| c == '`').map_or(chars.len(), |p| i + 1 + p);
                out.push((chars[i + 1..j].iter().collect(), double, true));
                i = j + 1;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Whether a word's raw text holds a `$` outside `'…'`.
fn expands(raw: &str) -> bool {
    let mut single = false;
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if !single => {
                chars.next();
            }
            '\'' => single = !single,
            '$' if !single => return true,
            _ => {}
        }
    }
    false
}

/// A command's program, as `program_at` reads it: `Some("")` when that cannot be told.
fn program_of(c: &[MenuWord]) -> Option<String> {
    let words = command_words(c);
    match program_at(&words) {
        Program::At(i) => Some(program(&words[i].text).to_string()),
        Program::None => None,
        Program::Unsure => Some(String::new()),
    }
}

/// A name written into a pipe goes only to programs that run nothing they read (not
/// `echo ".import %f t" | sqlite3 db`, `ls %d | sh`), also out of a group or a loop.
fn pipes_keep_names(commands: &[(Vec<MenuWord>, bool)], placeholder: &dyn Fn(&str) -> bool) -> bool {
    // From the first command that holds a name on, every command after a pipe (also after a
    // loop's `done` or a group's end) reads it: only programs that run nothing they read.
    let Some(k) = commands.iter().position(|(c, _)| c.iter().any(|w| placeholder(&w.raw))) else { return true };
    let mut after_pipe = false;
    for (c, pipe) in &commands[k..] {
        if !c.is_empty() && after_pipe && program_of(c).is_some_and(|p| !RUNS_NO_ARGUMENT.contains(&p.as_str())) {
            return false;
        }
        // Once piped, everything after: a group, `if` or loop after the pipe reads it too.
        after_pipe |= *pipe;
    }
    true
}

/// Whether every `$name`, `$1`, `$@`, `${…}` in sh text stands inside `"…"` (or `'…'`, where
/// it is no variable).
fn dollars_quoted(code: &str) -> bool {
    dollars_quoted_if(code, &|_| true)
}

/// `dollars_quoted` for the expansions whose text after `$` `which` takes.
fn dollars_quoted_if(code: &str, which: &dyn Fn(&str) -> bool) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let (mut double, mut single, mut i) = (false, false, 0);
    while i < chars.len() {
        match chars[i] {
            '\\' if !single => i += 1,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '$' if !double && !single && chars.get(i + 1).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '*' | '{')) && which(&chars[i + 1..].iter().collect::<String>()) => return false,
            _ => {}
        }
        i += 1;
    }
    true
}

/// Whether some command of `line` runs a placeholder on its own as its program (`%f`,
/// `timeout 30 %f`, `nice -n 10 "%f"`): there a bare name would be looked up on PATH, so
/// `expand` gives `./name`. Generous on purpose: wrappers, their options and numbers are
/// skipped.
pub fn placeholder_runs(line: &str) -> bool {
    commands(line).iter().any(|(words, _)| {
        let words = command_words(words);
        match program_at(&words) {
            // Run as the program, or handed to a program off the safe list, which may run it
            // (`strace %f`, `foot nice %f`): a path, never a bare name.
            Program::At(i) => {
                let base = words[i].text.rsplit('/').next().unwrap_or(&words[i].text);
                RUN_AS_PROGRAM.contains(&words[i].raw.as_str()) || (!SAFE_PROGRAMS.contains(&base) && words[i + 1..].iter().any(|w| RUN_AS_PROGRAM.contains(&w.raw.as_str())))
            }
            _ => false,
        }
    })
}

/// The only ways a placeholder may be a command's program: alone (a path is made of it).
const RUN_AS_PROGRAM: &[&str] = &["%f", "%s", "\"%f\"", "\"%s\""];

/// A command's words without its redirections and, when one stands alone (`2> log`), its
/// target.
fn command_words(words: &[MenuWord]) -> Vec<&MenuWord> {
    let redirect = |w: &MenuWord| w.text.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(['>', '<']);
    let mut target = false;
    words
        .iter()
        .filter(|w| {
            let skip = std::mem::take(&mut target) || redirect(w);
            if redirect(w) && w.text.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['>', '<', '&']).is_empty() {
                target = true;
            }
            !skip
        })
        .collect()
}

/// Which word of a command is its program, after keywords, assignments and the programs that
/// run the next one with their options.
enum Program {
    At(usize),
    /// None (an empty command, a `for` list): nothing runs a name.
    None,
    /// It cannot be told (an unknown wrapper option, a strange duration) or the wrapper
    /// re-reads through a shell (`sudo -s`, `env -S`): refused.
    Unsure,
}

/// The one reading of where a command's program stands, for `menu_command` and for
/// `placeholder_runs` both.
fn program_at(words: &[&MenuWord]) -> Program {
    let assignment = |w: &str| w.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    let mut i = 0;
    while words.get(i).is_some_and(|w| assignment(&w.text) || matches!(w.text.as_str(), "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "!" | "done" | "fi")) {
        i += 1;
    }
    // A wrapper's options: `flags` take no value, `values` take the next word (or one joined);
    // any other option is unsure. `--` ends them.
    let opts = |from: usize, flags: &[&str], values: &[&str]| -> Option<usize> {
        let mut j = from;
        while let Some(o) = words.get(j).map(|o| o.text.as_str()).filter(|o| o.starts_with('-') && *o != "--") {
            let joined = values.iter().any(|v| o.len() > v.len() && o.starts_with(v) && (v.len() == 2 || o.as_bytes()[v.len()] == b'='));
            j += if values.contains(&o) {
                2
            } else if joined || flags.contains(&o) {
                1
            } else {
                return None;
            };
        }
        Some(j + usize::from(words.get(j).is_some_and(|o| o.text == "--")))
    };
    loop {
        let Some(w) = words.get(i) else { return Program::None };
        let next = match w.text.as_str() {
            "for" | "select" => return Program::None,
            "nohup" | "builtin" => Some(i + 1),
            "command" => opts(i + 1, &["-p"], &[]),
            "exec" => opts(i + 1, &["-c", "-l"], &["-a"]),
            "time" => opts(i + 1, &["-p"], &[]),
            "setsid" => opts(i + 1, &["-f", "-w", "-c", "--fork", "--wait", "--ctty"], &[]),
            "nice" => {
                // `nice -10` is a number.
                let numeric = words.get(i + 1).is_some_and(|o| o.text.len() > 1 && o.text.starts_with('-') && o.text[1..].chars().all(|c| c.is_ascii_digit()));
                if numeric { Some(i + 2) } else { opts(i + 1, &[], &["-n", "--adjustment"]) }
            }
            "ionice" => opts(i + 1, &["-t"], &["-c", "-n", "--class", "--classdata"]),
            "stdbuf" => opts(i + 1, &[], &["-i", "-o", "-e", "--input", "--output", "--error"]),
            "timeout" => opts(i + 1, &["--preserve-status", "--foreground", "-v", "--verbose"], &["-s", "-k", "--signal", "--kill-after"]).and_then(|j| {
                // The duration: a number with an optional unit.
                let d = words.get(j)?.text.trim_end_matches(['s', 'm', 'h', 'd']);
                (!d.is_empty() && d.chars().all(|c| c.is_ascii_digit() || c == '.')).then_some(j + 1)
            }),
            "env" => {
                if words[i + 1..].iter().any(|o| o.text.starts_with("-S") || o.text.starts_with("--split-string")) {
                    return Program::Unsure;
                }
                opts(i + 1, &["-i", "-0", "--ignore-environment", "--null"], &["-u", "-C", "--unset", "--chdir"]).map(|mut j| {
                    while words.get(j).is_some_and(|w| assignment(&w.text)) {
                        j += 1;
                    }
                    j
                })
            }
            "sudo" | "doas" => opts(
                i + 1,
                &["-E", "-H", "-n", "-P", "-b", "-k", "-K", "-A", "-S", "-B", "-N", "--preserve-env", "--set-home", "--non-interactive", "--background", "--stdin"],
                &["-u", "-g", "-h", "-p", "-C", "-D", "-r", "-t", "-U", "-T", "--user", "--group", "--host", "--prompt", "--chdir", "--role", "--type", "--other-user", "--command-timeout"],
            ),
            _ => return Program::At(i),
        };
        match next {
            Some(j) => i = j,
            None => return Program::Unsure,
        }
    }
}

/// One word of a command: its text without quotes, and whether it was all one `'…'`.
struct MenuWord {
    text: String,
    raw: String,
}

/// The simple commands of `line`, also those inside `$(…)`, `` `…` `` and groups.
/// Each with whether a pipe (`|`, not `||`) follows it.
fn commands(line: &str) -> Vec<(Vec<MenuWord>, bool)> {
    let (mut commands, mut words): (Vec<(Vec<MenuWord>, bool)>, Vec<MenuWord>) = (vec![], vec![]);
    let (mut text, mut raw, mut q, mut esc, mut open, mut prev, mut comment) = (String::new(), String::new(), None::<char>, false, false, ' ', false);
    let end = |words: &mut Vec<MenuWord>, text: &mut String, raw: &mut String, open: &mut bool| {
        if *open || !text.is_empty() {
            words.push(MenuWord { text: std::mem::take(text), raw: std::mem::take(raw) });
            *open = false;
        }
    };
    let chars: Vec<char> = line.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let before = std::mem::replace(&mut prev, c);
        if comment && c != '\n' {
            continue;
        }
        comment = false;
        if esc {
            esc = false;
            // An escaped character is no operator (`\>&`).
            prev = '_';
            // `\` before a line break: the line goes on.
            if c != '\n' {
                open = true;
                text.push(c);
                raw.push(c);
            }
            continue;
        }
        match q {
            // Inside `"…"` sh takes `\` before `"`, `\`, `$`, `` ` `` and a line break.
            Some('"') if c == '\\' && matches!(chars.get(i + 1), Some('"' | '\\' | '$' | '`' | '\n')) => {
                esc = true;
                raw.push(c);
                continue;
            }
            Some(e) if c == e => {
                q = None;
                raw.push(c);
                continue;
            }
            Some(_) => {
                text.push(c);
                raw.push(c);
                continue;
            }
            None => {}
        }
        match c {
            '"' | '\'' => {
                (q, open) = (Some(c), true);
                raw.push(c);
            }
            '\\' => {
                esc = true;
                raw.push(c);
            }
            // Only at a word's start (not `$(date)#`, where it goes on the word).
            '#' if text.is_empty() && !open && (before.is_whitespace() || ";&|".contains(before)) => comment = true,
            // A redirection ends the word before it (`%f>list`, `sh<l`), but not its own
            // number (`2>&1`) or its second sign (`>>`, `<>`).
            '<' | '>' if (!text.is_empty() || open) && !text.chars().all(|c| c.is_ascii_digit()) && !text.ends_with(['<', '>', '&']) => {
                end(&mut words, &mut text, &mut raw, &mut open);
                text.push(c);
                raw.push(c);
            }
            // `2>&1`: the `&` is the redirection's.
            '&' if before == '>' || before == '<' => {
                text.push(c);
                raw.push(c);
            }
            // `$(`: what follows is a command of its own.
            '$' if chars.get(i + 1) == Some(&'(') => {}
            // `{}` and `a{b}` are words; a group's braces stand alone.
            '{' if !(text.is_empty() && !open && chars.get(i + 1).is_some_and(|n| n.is_whitespace())) => {
                text.push(c);
                raw.push(c);
            }
            '}' if !text.is_empty() || open => {
                text.push(c);
                raw.push(c);
            }
            c if c.is_whitespace() || ";&|(){}`".contains(c) => {
                end(&mut words, &mut text, &mut raw, &mut open);
                if !c.is_whitespace() || c == '\n' {
                    let pipe = (c == '|' && chars.get(i + 1) != Some(&'|') && before != '|') || (c == '&' && before == '|');
                    if c == '&' && before == '|' {
                        if let Some(last) = commands.last_mut() {
                            *last = (std::mem::take(&mut last.0), true);
                        }
                        continue;
                    }
                    commands.push((std::mem::take(&mut words), pipe));
                }
            }
            c => {
                text.push(c);
                raw.push(c);
            }
        }
    }
    end(&mut words, &mut text, &mut raw, &mut open);
    commands.push((words, false));
    commands
}

fn menu_command(words: &[MenuWord], placeholder: &dyn Fn(&str) -> bool) -> bool {
    judge(&command_words(words), placeholder)
}

/// `menu_command` for a command's words (also a terminal's inner command).
fn judge(words: &[&MenuWord], placeholder: &dyn Fn(&str) -> bool) -> bool {
    let i = match program_at(words) {
        Program::At(i) => i,
        Program::None => return true,
        Program::Unsure => return false,
    };
    // A program under the home folder (`$HOME/bin/tool`, `~/bin/tool`) is judged by its name;
    // only in that place, and only with nothing else to expand.
    let home = ["$HOME/", "${HOME}/", "~/"].iter().find_map(|h| words[i].raw.strip_prefix(h)).filter(|rest| !rest.is_empty() && !rest.contains(['$', '%', '*', '?', '[', '"', '\'', '\\', '=', '`']) && !rest.contains(char::is_whitespace));
    let first = &home.map_or_else(|| words[i].text.clone(), |rest| format!("/~/{rest}"));
    let args = &words[i + 1..];
    // Every word, not only the program's: a shell, perl or a re-reader anywhere on the command
    // may be what runs (`firejail perl …`, `strace sh …`). Texts of several words aside.
    // (`.` as an argument is a folder.)
    // A program on the safe list runs none of its arguments: there `grep sh %f` is data.
    let base0 = first.rsplit('/').next().unwrap_or(first);
    // …unless one of its options runs a command (`tar -I sh`, `zip -TT sh`): then every word counts.
    let runner = args.iter().any(|a| {
        let t = a.text.as_str();
        let long = t.split_once('=').map_or(t, |(o, _)| o);
        REREADING_OPTIONS.iter().chain(RUNNER_OPTIONS).any(|o| long == *o || (long.len() >= 4 && long.starts_with("--") && o.starts_with(long)))
            || (base0 == "zip" && t.starts_with('-') && !t.starts_with("--") && t.contains("TT"))
            || t.starts_with("-TT")
            || t.contains("exec=")
            || (base0 == "tar" && short_cluster(t).contains(['I', 'F']))
    });
    let safe = !runner && (SAFE_PROGRAMS.contains(&base0) || (base0 == "git" && args.first().is_some_and(|s| SAFE_GIT.contains(&s.text.as_str()))));
    // (An option's joined value counts too: `--new-volume-script=sh`, `exec=sh`.)
    let value = |w: &str| w.rsplit('=').next().unwrap_or(w).to_string();
    let program_like = |w: &&MenuWord| !w.text.contains(char::is_whitespace) && w.text != "." && { let p = value(&w.text); let p = program(&p); p == "perl" || DANGERS.contains(&p) };
    let shell_like = |w: &&MenuWord| !w.text.contains(char::is_whitespace) && { let p = value(&w.text); SHELLS.contains(&program(&p)) };
    // tar runs commands through many options (`-I`, `-F`, `--to-command`, `--rsh-command` …,
    // also clustered in a dashless first word: `tar xIf`): any option outside those that only
    // name data, and no name on the command.
    let tar_strict = matches!(base0, "tar" | "bsdtar" | "gtar")
        && args.iter().enumerate().any(|(j, a)| {
            let t = a.text.as_str();
            let cluster = if j == 0 && !t.starts_with('-') { Some(t) } else { t.strip_prefix('-').filter(|c| !c.starts_with('-')) };
            if let Some(c) = cluster {
                return !c.chars().all(|l| "cxtrufvzjJapCT".contains(l));
            }
            t.starts_with("--") && !TAR_DATA_OPTIONS.contains(&t.split_once('=').map_or(t, |(o, _)| o))
        });
    // On a command with an option that runs a command, no name at all, also before the program
    // (`tar --info-script %f`, `FILE=%f tar … --to-command …`).
    if (runner || tar_strict) && words.iter().any(|a| placeholder(&a.raw)) {
        return false;
    }
    if words[..=i].iter().any(program_like) || (!safe && !TERMINAL_PROGRAMS.contains(&base0) && (args.iter().any(program_like) || args.iter().any(shell_like))) {
        return false;
    }

    if matches!(first.as_str(), "$EDITOR" | "${EDITOR}" | "$VISUAL" | "${VISUAL}") {
        return true;
    }
    let base = first.rsplit('/').next().unwrap_or(first);
    // A name given to a variable before the program (also after `env`, `timeout 5 env`):
    // only to one that holds data, and never several (`FILES=%s` splits into commands).
    for w in &words[..i] {
        if let Some((n, _)) = w.text.split_once('=')
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && placeholder(&w.raw)
            && (!data_variable(n) || ["%s", "$@", "$*"].iter().any(|m| w.raw.contains(m)))
        {
            return false;
        }
    }
    // A brace in the program word: bash (`/bin/sh` on some systems) expands `{perl,x.pl}`.
    if first.contains(['{', '}']) && !matches!(first.as_str(), "{" | "}" | "{}") {
        return false;
    }
    // `x+=/ls` is an assignment to bash, not the program `ls`; make reads assigned names as
    // its own code (`FILE=%f make`).
    if first.contains('=') || (matches!(base, "make" | "gmake" | "bmake") && words[..i].iter().any(|w| placeholder(&w.raw))) {
        return false;
    }
    if first.contains('$') || base.contains(['*', '?']) || (base.contains('[') && base != "[" && base != "[[") {
        return false;
    }
    // The file itself run, by exec as one word (`timeout 30 %f`): `expand` makes it a path
    // (`placeholder_runs`, which reads the line through the same `program_at`), so no program
    // of the same name on PATH runs instead. Only alone, or as `./%f` and `%d/%f`, already paths.
    if home.is_none() && placeholder(&words[i].raw) {
        return RUN_AS_PROGRAM.contains(&words[i].raw.as_str()) || matches!(words[i].raw.as_str(), "./%f" | "%d/%f" | "\"%d\"/%f" | "\"%d/%f\"");
    }
    let name = program(first);
    if DANGERS.contains(&name) || (name == "find" && args.iter().any(|a| a.text.starts_with("-exec") || a.text.starts_with("-ok"))) {
        return false;
    }
    if SHELLS.contains(&name) {
        // `sh -c 'code' name…`: fixed code, the names its positional parameters.
        let positional = POSITIONAL_SHELLS.contains(&name)
            && args.first().is_some_and(|a| a.text == "-c")
            && args.get(1).is_some_and(|code| code.raw.starts_with('\'') && code.raw.ends_with('\'') && code.raw.len() > 1 && !code.raw[1..code.raw.len() - 1].contains('\'') && !placeholder(&code.raw))
            // Plain code: its variables in `"…"`, where sh does not split them (fish never does),
            // no `$(…)`, `[[`, `((` or `for`, and every command in it passes this rule with the
            // parameters as the names.
            && args.get(1).is_some_and(|code| code_keeps_names(&code.text, name == "fish"));
        // `python3 tool.py %f`: a script, no option before it.
        let script = name != "perl" && args.first().is_some_and(|a| !a.text.starts_with(['-', '+']) && !placeholder(&a.raw));
        return positional || script;
    }
    let code_option = |o: &str| {
        if let Some(long) = o.strip_prefix("--") {
            ["command", "eval", "exec", "execute", "expr", "expression", "script", "run", "init", "rcfile"].iter().any(|k| long.contains(k))
        } else {
            short_cluster(o).contains(['c', 'e'])
        }
    };
    // An option that re-reads its value through a shell or splits it into words.
    let rereads = |prev: &str, w: &str| {
        // GNU takes any unambiguous start of a long option (`--to-comm`).
        let abbreviates = |full: &&str| prev.len() >= 4 && prev.starts_with("--") && full.starts_with(prev);
        REREADING_OPTIONS.iter().chain(RUNNER_OPTIONS).any(abbreviates)
            || prev == "-TT"
            || (base == "tar" && short_cluster(prev).ends_with(['I', 'F']))
            || (base == "scp" && short_cluster(prev).ends_with('S'))
            || w.contains("ProxyCommand")
    };
    // kitty's `+runpy`, `+kitten`, `@ launch`: its own commands, which run what they are given.
    if base == "kitty" && args.first().is_some_and(|a| a.text.starts_with(['+', '@'])) {
        return !args.iter().any(|a| placeholder(&a.raw));
    }
    if TERMINAL_PROGRAMS.contains(&base) {
        // Where its command starts: after its run option, or its first word that is no option.
        let mut j = usize::from(base == "wezterm" && args.first().is_some_and(|a| a.text == "start"));
        let (mut inner, mut unknown) = (None, false);
        while j < args.len() {
            let a = args[j].text.as_str();
            if matches!(a, "-e" | "-x" | "--" | "--command") {
                inner = Some((a, j + 1));
                break;
            }
            if FOLDER_OPTIONS.contains(&a) {
                j += 2;
                continue;
            }
            if !a.starts_with('-') {
                inner = Some(("", j));
                break;
            }
            // An option of its own may take the next word (`-T title`): what runs is unsure.
            unknown |= !FOLDER_OPTIONS.iter().any(|o| a.strip_prefix(o).is_some_and(|v| v.starts_with('=')));
            j += 1;
        }
        let before = inner.map_or(args.len(), |(_, k)| k.min(args.len()));
        let opening = args[..before].iter().enumerate().all(|(j, a)| {
            !placeholder(&a.raw)
                || FOLDER_OPTIONS.iter().any(|o| a.text.strip_prefix(o).is_some_and(|v| v.starts_with('=')))
                || (j > 0 && FOLDER_OPTIONS.contains(&args[j - 1].text.as_str()) && !a.text.starts_with('-'))
        });
        let runs = match inner {
            None => true,
            Some((how, k)) => {
                let command = &args[k.min(args.len())..];
                // Only a terminal that hands its command on as it is, in its own form, with a
                // program and at least one word (one word after `-e` goes to a shell).
                let kept = !unknown && TERMINAL_LAUNCH.iter().any(|(t, forms)| *t == base && forms.contains(&how));
                if !kept {
                    !command.iter().any(|w| placeholder(&w.raw))
                } else {
                    command.len() >= 2 && !placeholder(&command[0].raw) && !command[0].text.contains(char::is_whitespace) && judge(command, placeholder)
                }
            }
        };
        return opening && runs;
    }
    let git_message = base == "git" && args.first().is_some_and(|s| s.text == "commit");
    if SAFE_PROGRAMS.contains(&base) || (base == "git" && args.first().is_some_and(|s| SAFE_GIT.contains(&s.text.as_str()))) {
        // `test` and `[` take operators, `echo` and `printf` print their words (`places` judges
        // `-v`, `-eq` and printf's format).
        if matches!(base, "test" | "[" | "echo" | "printf") {
            return true;
        }
        // In a word, but never joined to an option (`--pre=%f`, `less +!%f`) or after one that
        // may take code or re-reads its value (`grep -e`, `rg --pre`, `tar -I`).
        return args.iter().enumerate().all(|(j, a)| {
            let prev = if j > 0 { args[j - 1].text.as_str() } else { "" };
            let message = git_message && (matches!(prev, "-m" | "--message") || (short_cluster(prev).ends_with('m') && Some(short_cluster(prev).as_str()) == prev.get(1..)));
            // (Their short options are their own: `wc -c %f`, `gzip -c %f`; an editor's code
            // options are not: `vim -c %f`, `emacs -eval %f`.)
            let editor_code = matches!(base, "vim" | "nvim" | "emacs")
                && (EDITOR_CODE_OPTIONS.contains(&prev)
                    || (base != "emacs" && prev.starts_with("--remote")) || (base != "emacs" && short_cluster(prev).contains(['c', 'S', 's', 'u', 'U', 'i', 'T', 't', 'w', 'W', 'x', 'q'])));
            !placeholder(&a.raw) || message || (!a.text.starts_with(['-', '+']) && !rereads(prev, &a.text) && !editor_code)
        });
    }
    // Any other program: a name only as a whole argument (`mpv %f`, `"%f"`, `ffmpeg -i %f`),
    // never joined to an option (`mpv --script=%f`) or after one that may take code (`-e`,
    // `-xc`, `--exec`, `--run-script`) or re-reads its value.
    args.iter().enumerate().all(|(j, a)| {
        let prev = if j > 0 { args[j - 1].text.as_str() } else { "" };
        !placeholder(&a.raw) || (matches!(a.raw.as_str(), "%f" | "%d" | "%s" | "\"%f\"" | "\"%d\"" | "\"%s\"") && !code_option(prev) && !rereads(prev, &a.text))
    })
}

/// Whether the fixed code of `sh -c 'code' _ names…` keeps the names data.
fn code_keeps_names(code: &str, fish: bool) -> bool {
    let parameter = |w: &str| ["$0", "$1", "$2", "$3", "$4", "$5", "$6", "$7", "$8", "$9", "$@", "$*", "$argv", "${"].iter().any(|p| w.contains(p));
    let plain = !["$(", "`", "[[", "((", "<(", ">(", "<<"].iter().any(|t| code.contains(t));
    let loops = commands(code).iter().any(|(c, _)| c.first().is_some_and(|w| w.text == "for" || w.text == "select") && !fish);
    plain && !loops && (fish || dollars_quoted(code)) && names_stay_data(code, &parameter, !fish)
}

/// Whether `cur` is the message of `git commit -m` (`words` from `git` on): text git does not
/// run. Only `commit` right after `git` (no `-c` or `-C` before it), and no `-F`, `--file` or
/// `--template` on the line, which would read a file instead.
fn commit_message(words: &[String], cur: &str, line: &str) -> bool {
    let from_file = line.split_whitespace().any(|t| {
        let t = t.trim_matches(|c| c == '"' || c == '\'');
        t.starts_with("--template") || t.starts_with("--file") || short_cluster(t).contains('F')
    });
    // `-m "…"`, `-am "…"`, `--message "…"`, or joined: `--message="…"`.
    let last = &words[words.len() - 1];
    let message = (words.len() >= 3 && (last == "--message" || (short_cluster(last).ends_with('m') && Some(short_cluster(last).as_str()) == last.get(1..))))
        || cur.starts_with("-m")
        || cur.starts_with("--message=");
    words.len() >= 2 && words[0] == "git" && words[1] == "commit" && !from_file && message
}

/// Whether the rest of the word `rest` starts in (inside the quote `q`, if any) holds a blank
/// in quotes or after a `\`.
fn blank_ahead(rest: &[char], q: Option<char>) -> bool {
    let mut q = q;
    let mut i = 0;
    while i < rest.len() {
        let c = rest[i];
        match q {
            Some(e) if c == e => q = None,
            Some('"') if c == '\\' => i += 1,
            Some(_) if c.is_whitespace() => return true,
            Some(_) => {}
            None if c == '"' || c == '\'' => q = Some(c),
            None if c == '\\' => {
                if rest.get(i + 1).is_some_and(|n| n.is_whitespace()) {
                    return true;
                }
                i += 1;
            }
            None if c.is_whitespace() || ";&|<>()".contains(c) => return false,
            None => {}
        }
        i += 1;
    }
    false
}

/// The letters of a cluster of short options (`-lc` is `lc`; `--x` and words none).
fn short_cluster(w: &str) -> String {
    w.strip_prefix('-').filter(|r| !r.starts_with('-')).unwrap_or("").chars().take_while(char::is_ascii_alphanumeric).collect()
}

/// What an option of a code-running program is.
#[derive(Clone, Copy, PartialEq)]
enum Opt {
    /// It takes no value.
    Flag,
    /// Its value is the next word; `true` when that value is the program (code or its file).
    Takes(bool),
    /// Its value is joined to it (`-F:`, `--eval=…`); `true` when that is the program.
    Joined(bool),
    /// The rest of the line is the program (`pwsh -Command`, `cmd /c`).
    Rest,
    /// Not known: whether the next word is its value cannot be told.
    Unknown,
}

/// A program's short options (letters that are flags, take the program, take another value,
/// or take an optional value joined to them) and long ones; unknown long ones without `=`
/// count as flags when `long_flags`.
struct Opts {
    flags: &'static str,
    program: &'static str,
    value: &'static str,
    joined: &'static str,
    /// Letters whose value is joined, or else (it cannot tell) the next word.
    joined_or_next: &'static str,
    long_program: &'static [&'static str],
    long_value: &'static [&'static str],
    long_flags: bool,
    /// Its first positional argument is a subcommand (`deno run`, `busybox sh`); `eval` is code.
    subcommand: bool,
}

fn opts(name: &str) -> Option<Opts> {
    let o = |flags, program, value, joined, long_program, long_value, long_flags| Opts { flags, program, value, joined, joined_or_next: "", long_program, long_value, long_flags, subcommand: false };
    Some(match name {
        // A shell's `-c` makes its first positional argument code: a flag here.
        "sh" | "bash" | "dash" | "zsh" | "ksh" | "mksh" | "oksh" | "ash" | "yash" | "csh" | "tcsh" | "rc" | "elvish" | "xonsh" => {
            o("abcefhiklmnprstuvxBCEHPT", "", "oO", "", &[], &["--rcfile", "--init-file"], true)
        }
        "busybox" => Opts { subcommand: true, ..o("abcefhiklmnprstuvxBCEHPT", "", "oO", "", &[], &[], true) },
        "fish" => o("ilnpPvhNo", "c", "Cd", "", &["--command", "--init-command"], &["--debug", "--profile"], true),
        "nu" => o("ilhn", "ce", "", "", &["--commands", "--execute"], &["--config", "--env-config"], true),
        "python" | "pypy" => o("bBdEhiIOqsSuvVxPR", "cm", "WXQ", "", &[], &[], false),
        "perl" => Opts { joined_or_next: "IMm", ..o("naslpwtTcuUvVdDS", "eE", "", "0ilFCx", &[], &[], false) },
        "ruby" => o("naslpwvdychU", "e", "rICEF", "0KWx", &[], &[], false),
        "node" | "nodejs" => o("ichv", "ep", "r", "", &["--eval", "--print"], &["--require", "--import", "--loader", "--experimental-loader"], true),
        "deno" | "bun" => Opts { subcommand: true, ..o("hqA", "ep", "r", "", &["--eval", "--print"], &["--require", "--import"], true) },
        "php" => o("ahilmnqsvwH", "rRBEf", "cdztSF", "", &[], &[], false),
        "lua" => o("ivEW", "e", "l", "", &[], &[], false),
        // Read by `opt` itself.
        "pwsh" | "powershell" | "cmd" | "tclsh" => o("", "", "", "", &[], &[], false),
        "osascript" => o("i", "e", "ls", "", &[], &[], false),
        "Rscript" => o("", "e", "", "", &[], &[], true),
        "julia" => o("hiqvg", "eE", "LpJtC", "O", &["--eval", "--print"], &["--load", "--project", "--threads"], true),
        "guile" => o("hqv", "cs", "lLexC", "", &[], &[], true),
        "racket" => o("ivqVhnNWm", "efrtlu", "kSI", "", &[], &[], true),
        "sbcl" => o("", "", "", "", &["--eval", "--load", "--script"], &["--core", "--dynamic-space-size", "--control-stack-size"], true),
        "jshell" => o("q", "", "RJ", "", &[], &["--class-path", "--module-path", "--add-modules", "--startup", "--feedback"], true),
        "awk" | "gawk" | "mawk" | "nawk" => o("bcCghLMnNOPrsStV", "fe", "FvilW", "dDop", &["--file", "--source", "--exec"], &["--field-separator", "--assign", "--include", "--load"], true),
        "sed" | "gsed" => o("nErsuzb", "ef", "l", "i", &["--expression", "--file"], &["--line-length"], true),
        _ => return None,
    })
}

/// What `w`, an option word, is to the program `name` with options `o`.
fn opt(name: &str, o: &Opts, w: &str) -> Opt {
    if let Some(long) = w.strip_prefix("--") {
        let (key, joined) = match long.split_once('=') {
            Some((k, _)) => (format!("--{k}"), true),
            None => (w.to_string(), false),
        };
        let program = o.long_program.contains(&key.as_str());
        return if program || o.long_value.contains(&key.as_str()) {
            if joined { Opt::Joined(program) } else { Opt::Takes(program) }
        } else if joined || o.long_flags {
            Opt::Flag
        } else {
            Opt::Unknown
        };
    }
    if matches!(name, "pwsh" | "powershell") {
        let l = w.to_lowercase();
        return if l.len() >= 2 && "-command".starts_with(&l) {
            Opt::Rest
        } else if l.starts_with("-e") || l.starts_with("-f") && "-file".starts_with(&l) {
            Opt::Takes(true)
        } else {
            Opt::Unknown
        };
    }
    if name == "cmd" {
        return if matches!(w.to_lowercase().as_str(), "/c" | "/k") { Opt::Rest } else { Opt::Unknown };
    }
    let letters: Vec<char> = w.chars().skip(1).collect();
    for (n, c) in letters.iter().enumerate() {
        let rest = n + 1 < letters.len();
        if o.joined.contains(*c) {
            return Opt::Flag;
        }
        if o.joined_or_next.contains(*c) {
            return if rest { Opt::Flag } else { Opt::Unknown };
        }
        let program = o.program.contains(*c);
        if program || o.value.contains(*c) {
            return if rest { Opt::Joined(program) } else { Opt::Takes(program) };
        }
        if !o.flags.contains(*c) {
            return Opt::Unknown;
        }
    }
    Opt::Flag
}

/// Whether a placeholder after the words `words` of a simple command (`k` its command word),
/// in a word that so far reads `cur`, is where a program of `SHELLS` or `RUNS_CODE` reads code:
/// anywhere among its options (their values too) and as its first positional argument (the
/// script, the code after a shell's `-c`, awk's and sed's program), until a value or a
/// positional argument has given the program; for find inside `-exec`; for an editor among
/// the options that run code. When it cannot tell where the options end, it says yes.
fn code_place(words: &[String], k: usize, cur: &str) -> bool {
    let env_s = |w: &str| w == "-S" || w == "--split-string" || w.starts_with("-S");
    if program(&words[k]) == "env" && (words.last().is_some_and(|p| env_s(p)) || env_s(cur)) {
        return true;
    }
    // Each word that may be the program is judged; any one that reads code refuses.
    programs(words, k).filter(|(_, p)| SHELLS.contains(p) || RUNS_CODE.contains(p)).any(|(j, name)| reads_code(words, j, name, cur))
}

/// `code_place` for the program `name` at `words[j]`.
fn reads_code(words: &[String], j: usize, name: &str, cur: &str) -> bool {
    let args = &words[j + 1..];
    if name == "find" {
        // Inside `-exec … ;` the words are a command of their own.
        let Some(e) = args.iter().rposition(|w| matches!(w.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")) else { return false };
        let inner = &args[e + 1..];
        return !inner.iter().any(|w| w == ";" || w == "+")
            && (inner.is_empty() || programs(inner, 0).any(|(_, p)| RESHELLS.contains(&p)) || code_place(inner, 0, cur));
    }
    if name == "$" {
        // Which program it is cannot be told: read as an editor, a name as a positional
        // argument (`$EDITOR %f`), never after an option (`$SHELL -c %f`, `$X -l %f`).
        return cur.starts_with(['-', '+']) || args.iter().any(|w| w.starts_with(['-', '+']));
    }
    if matches!(name, "vim" | "nvim" | "vi" | "ex" | "emacs") {
        // `+10` (a line) runs nothing; `+cmd` does.
        let line_number = |p: &str| p.len() > 1 && p[1..].chars().all(|c| c.is_ascii_digit());
        return cur.starts_with(['-', '+']) || words.last().is_some_and(|p| EDITOR_CODE_OPTIONS.contains(&p.as_str()) || (p.starts_with('+') && !line_number(p)));
    }
    // Perl's `-n`, `-p` and `-i` open each name with its two-argument `open`, where `cmd|` runs
    // and `>file` empties the file; so does `<>` in its code. (`-l` and `-0` take digits only:
    // the letters after them are options still.)
    let loops = |a: &String| short_cluster(a).chars().take_while(|c| !"IMmeExFC".contains(*c)).any(|c| matches!(c, 'n' | 'p' | 'i'));
    if name == "perl" && (args.iter().any(loops) || args.iter().any(|a| a.contains('<'))) {
        return true;
    }
    let Some(o) = opts(name) else { return true };
    // `given`: an option's value gave the program (`-e code`, `-f file`); options go on to the
    // first positional argument or `--`, and a name as any code option's value is refused.
    let (mut takes, mut unsure, mut dashes, mut sub, mut given) = (None, false, false, o.subcommand, false);
    for w in args {
        if let Some(program) = takes.take() {
            given |= program;
            continue;
        }
        let option = !dashes && w.len() > 1 && (w.starts_with('-') || (name == "cmd" && w.starts_with('/')) || (SHELLS.contains(&name) && w.starts_with('+')));
        if !dashes && w == "--" {
            dashes = true;
            continue;
        }
        if !option {
            if unsure {
                // An unknown option's value, or the program: it cannot tell.
                return true;
            }
            if std::mem::take(&mut sub) {
                if w == "eval" {
                    takes = Some(true);
                }
                continue;
            }
            // The program, or data after a program given: what follows it is data.
            return false;
        }
        unsure = false;
        match opt(name, &o, w) {
            Opt::Flag | Opt::Joined(false) => {}
            Opt::Takes(program) => takes = Some(program),
            Opt::Joined(true) => given = true,
            Opt::Rest => return true,
            Opt::Unknown => unsure = true,
        }
    }
    // The placeholder: an option's value, an option, after an unknown option, or the first
    // positional argument, which is data only when an option gave the program.
    takes.is_some() || unsure || cur.starts_with('-') || !given
}

/// Whether `test`'s or `[`'s operators compare numbers (ksh works the sides out as sums).
fn compares_numbers(words: &[String], command: Option<usize>) -> bool {
    command.is_some_and(|k| matches!(program(&words[k]), "test" | "[") && words[k + 1..].iter().any(|w| matches!(w.as_str(), "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge")))
}

/// Whether a shell or interpreter would read its code from stdin: no operand after it.
fn reads_code_from_stdin(words: &[String], command: Option<usize>) -> bool {
    let stdin = |rest: &[String]| {
        rest.iter().all(|w| w.starts_with('-')) || rest.iter().any(|w| w == "-s") || rest.iter().find(|w| !w.starts_with('-') || w.as_str() == "-").is_some_and(|w| w == "-" || w == "/dev/stdin")
    };
    command.is_some_and(|k| programs(words, k).any(|(i, p)| RESHELLS.contains(&p) || ((SHELLS.contains(&p) || p == "$") && stdin(&words[i + 1..]))))
}

/// Whether a `printf` format (as the template writes it, `%%` for `%`) converts only text:
/// `%s`, `%b`, `%q`. A number (`%d`, `%f`, a `*` width) bash and ksh work out as a sum.
fn text_format(format: &str) -> bool {
    let f = format.replace("%%", "%");
    let mut it = f.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            continue;
        }
        if it.peek() == Some(&'%') {
            it.next();
            continue;
        }
        while it.peek().is_some_and(|c| "-+ #0'.".contains(*c) || c.is_ascii_digit()) {
            it.next();
        }
        if !it.next().is_some_and(|c| "sbq".contains(c)) {
            return false;
        }
    }
    true
}

/// Upper-case variables a name may go in before a command: programs read upper-case ones as
/// options or commands (`TAR_OPTIONS`, `GIT_SSH_COMMAND`), so only these and the user's own.
const DATA_VARIABLES: &[&str] = &[
    "FILE", "FILES", "FILENAME", "NAME", "DIR", "FOLDER", "TARGET", "SRC", "SOURCE", "DEST", "INPUT", "OUTPUT", "IN", "OUT", "WINEPREFIX",
];

/// Whether a name may be given to the variable `name` before a command (`FILE=%f ./x.sh`):
/// one of `DATA_VARIABLES`, or one of the user's own, with a lower-case letter (no program's;
/// the `*_proxy` ones aside).
fn data_variable(name: &str) -> bool {
    DATA_VARIABLES.contains(&name) || (name.chars().any(|c| c.is_ascii_lowercase()) && !name.to_ascii_lowercase().ends_with("_proxy"))
}

/// The end (one past) of the `$(…)`, `<(…)`, `${…}`, `$'…'` or `` `…` `` whose first
/// character after its opening is at `i` (`close` the closing character), so the line goes on
/// after it; None when it does not close, or holds what this reader cannot follow (a `case`,
/// whose patterns end in `)`, a comment, a here-document).
fn skip(chars: &[char], mut i: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 1;
    let mut word = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            if matches!(word.as_str(), "case" | "esac") {
                return None;
            }
            word.clear();
        }
        match c {
            '\\' if close != '\'' => i += 1,
            '\'' if close == '\'' => return Some(i + 1),
            '\'' if close != '`' => i = chars[i + 1..].iter().position(|&c| c == '\'')? + i + 1,
            '"' if close != '\'' => {
                i += 1;
                while chars.get(i)? != &'"' {
                    if chars[i] == '\\' {
                        i += 1;
                    } else if chars[i] == '$' && matches!(chars.get(i + 1), Some('(' | '{')) {
                        let (o, c) = if chars[i + 1] == '(' { ('(', ')') } else { ('{', '}') };
                        i = skip(chars, i + 2, o, c)? - 1;
                    } else if chars[i] == '`' {
                        i = skip(chars, i + 1, '`', '`')? - 1;
                    }
                    i += 1;
                }
            }
            '`' if close == '`' => return Some(i + 1),
            '`' => i = skip(chars, i + 1, '`', '`')? - 1,
            '#' if close != '\'' && (i == 0 || chars[i - 1].is_whitespace()) => return None,
            '<' if close != '\'' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') => return None,
            c if c == open && open != close => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// For each byte of `line`, a line sh reads, whether a placeholder starting there is data
/// (an allow-list, #1816): an argument of an ordinary command, as a word of its own, part of
/// one, inside `"…"` or `'…'`; a path to run (`./%f`); the value of a variable set before a
/// command (`FILE=%f ./x.sh`) when no `declare`-like word is on the line, the variable is no
/// command one (`EDITOR`, `PATH` …) and the command runs no code. Refused: the command word and
/// a lone assignment; after a `\`; the arguments of a builtin that takes names or sums (`let`,
/// `declare`, `read`, `printf -v`, `test -v` …); where a program reads code (`code_place`);
/// any argument of `watch`, `ssh`, `tmux` …; a name built into a terminal's `-e` command
/// line; a `printf` whose format converts anything but text and a `test` that compares
/// numbers (the whole command); inside `$(…)`, `` `…` ``, `${…}`, `<(…)`, `$'…'` (the line
/// goes on after them); everything after what this reader does not follow: `((`, `[[`, `<<`,
/// a `case` inside `$(…)`, braces in a word. A `( … )` subshell and a `{ …; }` group are read
/// like the line. After a `#` comment only its line.
pub fn places(line: &str) -> Vec<Place> {
    /// The word being read.
    #[derive(Default)]
    struct Word {
        text: String,
        open: bool,
        /// It has quotes or a `\`: no reserved word, no assignment.
        quoted: bool,
        /// It is `name=…` before the command word.
        assign: bool,
        /// It is a redirection's target: no word of the command.
        redirect: bool,
    }
    impl Word {
        /// The word ends: an assignment, a word that leaves the next one the command
        /// (`if`, `env`, an option of `env` …), the command word, or an argument.
        fn end(&mut self, words: &mut Vec<String>, command: &mut Option<usize>) {
            if !self.open {
                return;
            }
            let w = std::mem::take(self);
            if w.redirect {
                return;
            }
            let keeps = !w.quoted && (BEFORE_COMMAND.contains(&w.text.as_str()) || (!words.is_empty() && w.text.starts_with('-')));
            if command.is_none() && !w.assign && !keeps {
                *command = Some(words.len());
            }
            words.push(w.text);
        }
    }
    #[derive(PartialEq)]
    enum Q {
        No,
        Single,
        Double,
    }
    let chars: Vec<char> = line.chars().collect();
    let mut at = Vec::with_capacity(line.len());
    let mut q = Q::No;
    let (mut escaped, mut lost, mut comment) = (false, false, false);
    // This simple command's words so far (quotes taken away), and where its command word is.
    let mut words: Vec<String> = Vec::new();
    let mut command: Option<usize> = None;
    let mut w = Word::default();
    // The `(` and `{` of the subshells and groups the line is in.
    // Each open group: its sign, the pipeline start before it, whether its stdin is a pipe.
    let mut groups: Vec<(char, usize, bool)> = Vec::new();
    // The first `case`: its patterns end in `)`, which this reader cannot follow.
    let case_at = {
        let mut at = None;
        let mut word = String::new();
        for (n, c) in chars.iter().enumerate().chain(std::iter::once((chars.len(), &' '))) {
            if c.is_ascii_alphanumeric() || *c == '_' {
                word.push(*c);
            } else {
                if word == "case" {
                    at = Some(n - 4);
                    break;
                }
                word.clear();
            }
        }
        at
    };
    // A word that makes a variable work out sums (`declare -i`): no `NAME=%f` on such a line.
    // (Read without quotes and backslashes, so `de\clare` counts; a path's `local` does not.)
    let declares = line.replace(['"', '\'', '\\'], "").split(|c: char| c.is_whitespace() || ";&|(){}`".contains(c)).any(|t| {
        matches!(t, "declare" | "typeset" | "local" | "let" | "export" | "readonly" | "integer" | "float" | "nameref")
    });
    let refused = |words: &[String], command: Option<usize>, cur: &str, quoted: bool| {
        let Some(k) = command else { return true };
        let cmd = program(&words[k]);
        let args = &words[k + 1..];
        let prev = words.last().map(String::as_str).unwrap_or("");
        let command_line = |o: &str| COMMAND_LINE_OPTIONS.contains(&o) || short_cluster(o).contains(['c', 'e']);
        TAKES_NAMES.contains(&cmd)
            || (matches!(cmd, "printf" | "test" | "[") && args.iter().any(|a| a.starts_with("-v")))
            || (cmd == "wait" && args.iter().any(|a| a.starts_with("-p")))
            || (cmd == "printf" && args.iter().find(|a| !a.starts_with('-')).is_none_or(|f| !text_format(f)))
            || programs(words, k).any(|(_, p)| RESHELLS.contains(&p))
            || (!RUNS_NO_ARGUMENT.contains(&cmd) && (quoted || !cur.is_empty()) && (command_line(prev) || command_line(cur)))
            || code_place(words, k, cur)
    };
    // Where this simple command and its pipeline start in `at`, and the bytes given to a
    // variable before its command: refused when the command turns out to run code, when
    // `test` compares numbers, when a shell reads a here-string or a pipe feeds its code.
    let (mut start, mut pipe_start, mut piped, mut herestring) = (0, 0, false, false);
    let mut assigned: Vec<usize> = Vec::new();
    #[allow(clippy::too_many_arguments)]
    fn finish(at: &mut [Place], start: &mut usize, assigned: &mut Vec<usize>, pipe_start: usize, piped: bool, herestring: bool, words: &[String], command: Option<usize>) {
        if compares_numbers(words, command) || (herestring && reads_code_from_stdin(words, command)) {
            at[*start..].fill(Place::Refused);
        }
        if piped && reads_code_from_stdin(words, command) {
            at[pipe_start..].fill(Place::Refused);
        }
        let runs_code = command.is_none_or(|k| TAKES_NAMES.contains(&program(&words[k])) || programs(words, k).any(|(_, p)| SHELLS.contains(&p) || RUNS_CODE.contains(&p) || RESHELLS.contains(&p)));
        for b in assigned.drain(..) {
            if runs_code {
                at[b] = Place::Refused;
            }
        }
        *start = at.len();
    }
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let (n1, n2) = (chars.get(i + 1).copied(), chars.get(i + 2).copied());
        // The command word may be a path to run (`./%f`), not a name: a keyword or a program.
        let path_to_run = command.is_none() && w.text.contains('/') && !w.assign && !w.redirect;
        // A variable's value before the command (`FILE=%f`): judged when the command is known.
        let value = command.is_none() && w.assign && !declares && w.text.split_once('=').is_some_and(|(n, _)| data_variable(n));
        if case_at == Some(i) && !comment {
            lost = true;
        }
        let unread = lost || comment || escaped || (i > 0 && chars[i - 1] == '$');
        // A quoted text of several words is a command line some programs read again (`watch
        // "sh %f"`, `tmux new "vim %f"`): only a program that runs none of its arguments gets one.
        // The whole word counts: a blank from quotes or a `\` before it or after it.
        let text_of_words = command.is_some_and(|k| !RUNS_NO_ARGUMENT.contains(&program(&words[k])) && !commit_message(&words[k..], &w.text, line))
            && (w.text.contains(char::is_whitespace) || blank_ahead(&chars[i..], match q { Q::No => None, Q::Single => Some('\''), Q::Double => Some('"') }));
        let place = if unread || text_of_words || (!path_to_run && !value && refused(&words, command, &w.text, q != Q::No)) {
            Place::Refused
        } else {
            match q {
                Q::No => Place::Plain,
                Q::Single => Place::Single,
                Q::Double => Place::Double,
            }
        };
        if value && place != Place::Refused {
            assigned.extend(at.len()..at.len() + c.len_utf8());
        }
        at.extend(std::iter::repeat_n(place, c.len_utf8()));
        i += 1;
        if lost {
            continue;
        }
        if comment {
            if c == '\n' {
                comment = false;
                finish(&mut at, &mut start, &mut assigned, pipe_start, piped, herestring, &words, command);
                words.clear();
                command = None;
                (piped, herestring, pipe_start) = (false, false, at.len());
            }
            continue;
        }
        if escaped {
            escaped = false;
            w.text.push(c);
            continue;
        }
        // `$(…)`, `${…}`, `` `…` ``, `<(…)`, `$'…'`: skipped whole, refused inside, a part of
        // the word.
        // (`i` is already past `c`: the content starts at `i + 1`, after a backtick at `i`.)
        let opened = match (c, n1) {
            ('$', Some('(')) if q != Q::Single => Some((i + 1, '(', ')')),
            ('$', Some('{')) if q != Q::Single => Some((i + 1, '{', '}')),
            ('$', Some('\'')) if q == Q::No => Some((i + 1, '\'', '\'')),
            ('`', _) if q != Q::Single => Some((i, '`', '`')),
            ('<' | '>', Some('(')) if q == Q::No => Some((i + 1, '(', ')')),
            _ => None,
        };
        if let Some((from, open, close)) = opened {
            match skip(&chars, from, open, close) {
                // Only a plain one is followed (`$(date +%F)`): quotes, `\`, `#`, `;` or a
                // nested `${` inside it may end it elsewhere than this reader thinks.
                Some(end) if open != '\'' && chars[from..end.saturating_sub(1)].iter().all(|c| c.is_alphanumeric() || " _.,:+%/=-@$(){}".contains(*c)) => {
                    for ch in &chars[i..end] {
                        at.extend(std::iter::repeat_n(Place::Refused, ch.len_utf8()));
                    }
                    i = end;
                    w.text.push_str("$(…)");
                    w.open = true;
                    w.quoted = true;
                }
                _ => lost = true,
            }
            continue;
        }
        match q {
            Q::Single if c == '\'' => q = Q::No,
            Q::Single => w.text.push(c),
            Q::Double => match c {
                '"' => q = Q::No,
                // A line continuation: no character at all.
                '\\' if n1 == Some('\n') => {
                    at.push(Place::Refused);
                    i += 1;
                }
                '\\' => escaped = true,
                '$' if n1 == Some('[') => lost = true,
                _ => w.text.push(c),
            },
            Q::No => match c {
                ' ' | '\t' => w.end(&mut words, &mut command),
                '\\' if n1 == Some('\n') => {
                    at.push(Place::Refused);
                    i += 1;
                }
                // `|&` is a pipe too; a line break right after a pipe goes on with it.
                '&' if i >= 2 && chars[i - 2] == '|' => {}
                '\n' if piped && words.is_empty() && !w.open => {}
                '\n' | ';' | '&' | '|' => {
                    w.end(&mut words, &mut command);
                    finish(&mut at, &mut start, &mut assigned, pipe_start, piped, herestring, &words, command);
                    words.clear();
                    command = None;
                    w.redirect = false;
                    herestring = false;
                    // `a | b`: b's stdin is a's output (not `||`).
                    piped = c == '|' && n1 != Some('|') && (i < 2 || chars[i - 2] != '|');
                    // Inside a group whose stdin is a pipe every command may read it.
                    if let Some(&(_, from, _)) = groups.iter().find(|g| g.2).filter(|_| !piped) {
                        (piped, pipe_start) = (true, from);
                    } else if !piped {
                        pipe_start = at.len();
                    }
                }
                // A subshell or a group, where a command starts: read like the line.
                '(' if !w.open && command.is_none() && words.is_empty() && n1 != Some('(') => groups.push(('(', pipe_start, piped)),
                '{' if !w.open && command.is_none() && words.is_empty() && n1.is_some_and(char::is_whitespace) => groups.push(('{', pipe_start, piped)),
                // The group is one command of its pipeline: a pipe after it reaches back to it.
                ')' if groups.last().is_some_and(|g| g.0 == '(') => {
                    w.end(&mut words, &mut command);
                    let (_, from, _) = groups.pop().unwrap_or_default();
                    finish(&mut at, &mut start, &mut assigned, pipe_start, piped, herestring, &words, command);
                    let outer = groups.iter().any(|g| g.2);
                    (words, command, piped, herestring, pipe_start) = (vec![")".into()], Some(0), outer, false, from);
                }
                '}' if !w.open && command.is_none() && groups.last().is_some_and(|g| g.0 == '{') => {
                    let (_, from, _) = groups.pop().unwrap_or_default();
                    let outer = groups.iter().any(|g| g.2);
                    (words, command, piped, herestring, pipe_start) = (vec!["}".into()], Some(0), outer, false, from);
                }
                '<' | '>' => {
                    if c == '<' && n1 == Some('<') && n2 != Some('<') {
                        lost = true;
                        continue;
                    }
                    herestring |= c == '<' && n1 == Some('<') && n2 == Some('<');
                    // `2>`: the digits are the redirection's, not a word.
                    if w.open && !w.quoted && w.text.chars().all(|d| d.is_ascii_digit()) {
                        w = Word { redirect: w.redirect, ..Word::default() };
                    } else {
                        w.end(&mut words, &mut command);
                    }
                    while matches!(chars.get(i), Some('<' | '>' | '&' | '|')) {
                        at.push(Place::Refused);
                        i += 1;
                    }
                    w.redirect = true;
                }
                '\'' | '"' => {
                    q = if c == '"' { Q::Double } else { Q::Single };
                    w.open = true;
                    w.quoted = true;
                }
                '\\' => {
                    escaped = true;
                    w.open = true;
                    w.quoted = true;
                }
                '{' if n1 == Some('}') => {
                    w.text.push_str("{}");
                    w.open = true;
                    at.push(Place::Refused);
                    i += 1;
                }
                '(' | ')' | '{' | '}' => lost = true,
                '$' if matches!(n1, Some('[' | '"')) => lost = true,
                '[' if !w.open && n1 == Some('[') => lost = true,
                '#' if !w.open => comment = true,
                '=' if w.open && command.is_none() && !w.quoted && !w.text.starts_with(|d: char| d.is_ascii_digit()) && w.text.chars().all(|d| d.is_ascii_alphanumeric() || d == '_') => {
                    w.assign = true;
                    w.text.push(c);
                }
                _ => {
                    w.text.push(c);
                    w.open = true;
                }
            },
        }
    }
    w.end(&mut words, &mut command);
    finish(&mut at, &mut start, &mut assigned, pipe_start, piped, herestring, &words, command);
    // A pipe into what this reader lost (`| ${SHELL:-sh}`): the pipeline may feed a shell.
    if lost && piped {
        at[pipe_start..].fill(Place::Refused);
    }
    // Blunt checks on the raw line, failing closed where the reader above may be wrong.
    let tokens = |s: &str| s.split(|c: char| c.is_whitespace() || ";&|<>(){}`\"'\\".contains(c)).filter(|t| !t.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let feeds_code = |t: &String| {
        let p = program(t);
        SHELLS.contains(&p) || RUNS_CODE.contains(&p) || RESHELLS.contains(&p) || matches!(p, "xargs" | "at" | "batch")
    };
    let all = tokens(line);
    // An escaped `\|` or `\&` (read back as half of `||` or `|&`); a pipe on a line the reader
    // lost track of; `env -S` splitting a word into a command; a here-string on a line that
    // names a shell.
    let escaped_operator = chars.windows(2).any(|p| p[0] == '\\' && "|&".contains(p[1]));
    let env_split = all.iter().any(|t| program(t) == "env") && all.iter().any(|t| t.starts_with("-S") || t.starts_with("--split-string"));
    let herestring = line.contains("<<<") && all.iter().any(feeds_code);
    if escaped_operator || env_split || herestring || (lost && line.contains('|')) {
        at.fill(Place::Refused);
    }
    // Text written into a pipe that anything after it may run as code (`| sh`, `| if …; then
    // sh; fi`, `| xargs sh -c`, `| tee >(sh)`): everything before that pipe is refused.
    let bytes = line.as_bytes();
    for (b, _) in line.match_indices('|') {
        // `||` is no pipe (an escaped `\|` refused the whole line above).
        if bytes.get(b + 1) == Some(&b'|') || (b > 0 && bytes[b - 1] == b'|') {
            continue;
        }
        if tokens(&line[b + 1..]).iter().any(feeds_code) || line[b..].contains(">(") {
            at[..b].fill(Place::Refused);
        }
    }
    at
}

/// cmd.exe: for each byte of `line`, whether it stands inside `"…"` or right after a `^`.
pub fn cmd_quoted(line: &str) -> Vec<bool> {
    let (mut at, mut quoted, mut escaped) = (Vec::with_capacity(line.len()), false, false);
    for c in line.chars() {
        at.extend(std::iter::repeat_n(quoted || escaped, c.len_utf8()));
        if escaped {
            escaped = false;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == '^' && !quoted {
            escaped = true;
        }
    }
    at
}

/// `line` (read by sh) with each `placeholder` replaced by `word`, a word quoted by
/// `config::quote`: inside `"…"` the quotes are closed before it and opened again after, so
/// it stays the one word it is (inside `'…'` too). None when a placeholder stands where
/// `places` refuses it.
pub fn put(line: &str, placeholder: &str, word: &str) -> Option<String> {
    // Judged with the placeholder as a plain word (`{dir}`'s braces are not the line's).
    let places = places(&line.replace(placeholder, &"_".repeat(placeholder.len())));
    let (mut out, mut last) = (String::with_capacity(line.len()), 0);
    for (i, _) in line.match_indices(placeholder) {
        out += &line[last..i];
        match places[i] {
            Place::Plain => out += word,
            Place::Double => out += &format!("\"{word}\""),
            // `'` ends the template's quote, `word` is quoted on its own, `'` opens it again.
            Place::Single => out += &format!("'{word}'"),
            Place::Refused => return None,
        }
        last = i + placeholder.len();
    }
    Some(out + &line[last..])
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

    /// `s` as a word of a template the user wrote (F2's entries), at a place `places` allows:
    /// on Unix a variable the line sets before it (`COXSWAIN_n='…'`), read as
    /// `"${COXSWAIN_n}"` (`${COXSWAIN_n}` inside the template's own `"…"`), so sh only expands
    /// the value, never reads it as code. On Windows `word`.
    pub fn var(&mut self, s: &str, place: Place) -> String {
        if cfg!(windows) {
            return self.word(s);
        }
        // Always a variable: a bare name would join what stands before it (`$x%f`, `~%f`,
        // `2>` from a name `2`).
        let name = format!("COXSWAIN_{}", self.env.len());
        self.env.push((name.clone(), s.into()));
        match place {
            Place::Double => format!("${{{name}}}"),
            Place::Single => format!("'\"${{{name}}}\"'"),
            _ => format!("\"${{{name}}}\""),
        }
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
        std::thread::spawn(move || tx.send(image_size_within(&asked, "x", Duration::from_secs(3))).unwrap());
        // Only a guard against a hang: the answer itself proves it.
        assert_eq!(rx.recv_timeout(crate::test_limit(Duration::from_secs(10))).expect("image_size waited for ever"), None);
        assert!(started.exists(), "the runtime was asked");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cmd_quoted_knows_quotes_and_carets() {
        let q = cmd_quoted(r#"it's "a" ^"b"#);
        assert_eq!((q[3], q[6], q[9], q[10]), (false, true, false, true));
    }

    /// The allow-list: data places accepted, the rest refused (#1816).
    #[test]
    fn places_allows_only_data() {
        use Place::*;
        let at = |line: &str| places(line)[line.find('@').unwrap()];
        for (line, want) in [
            ("vim @", Plain),
            ("vim -- @", Plain),
            ("vim \"@\"", Double),
            ("git commit -m \"Update @\"", Double),
            ("git commit --message=\"Update @\"", Double),
            // Joined to `-m` it reads like an option cluster with `e`: refused.
            ("git commit -m\"Update @\"", Refused),
            ("git commit -a -m \"Update @\"", Double),
            ("git -c core.editor=x commit -m \"@ x\"", Refused),
            ("git commit -F x -m \"x @\"", Refused),
            ("git commit --template=x -m \"x @\"", Refused),
            ("git commit -m \"x @\" -F x", Refused),
            ("git commit -aF x -m \"x @\"", Refused),
            ("git log -m \"x @\"", Refused),
            ("git commit -m x \"y @\"", Refused),
            ("zip -r out.zip @ && echo done", Plain),
            ("convert --file=@.pdf", Plain),
            ("python3 tool.py --out=@", Plain),
            ("cat @ > out.txt", Plain),
            ("cat < @", Plain),
            ("make 2>&1 @", Plain),
            ("sh -c 'vim \"$1\"' _ @", Plain),
            ("fish -c 'for f in $argv; echo $f; end' -- @", Plain),
            ("find . -exec x {} + @", Plain),
            ("# a comment\nvim @", Plain),
            ("A=1 vim @", Plain),
            ("env A=1 vim @", Plain),
            ("sudo vim @", Plain),
            ("printf '%s\\n' @", Plain),
            ("[ -f @ ] && vim x", Plain),
            ("grep foo <<< @", Plain),
            ("@", Refused),
            ("@ x", Refused),
            ("x; @", Refused),
            ("x && @", Refused),
            ("x | @", Refused),
            ("if @; then x; fi", Refused),
            ("env A=1 @", Refused),
            ("command @", Refused),
            ("a=@", Refused),
            ("x=@ vim", Refused),
            ("vim '@'", Single),
            ("ls 'x @ y'", Single),
            ("vim \\@", Refused),
            ("if((@)); then x; fi", Refused),
            ("for((i=@;;)); do x; done", Refused),
            ("echo $(( @ ))", Refused),
            ("[[ @ ]]", Refused),
            ("[[ -f @ ]]", Refused),
            ("let x=@", Refused),
            ("declare -i n=@", Refused),
            ("command let x=@", Refused),
            ("printf -v @ x", Refused),
            ("test -v @", Refused),
            ("[ -v @ ]", Refused),
            ("read @", Refused),
            ("eval x @", Refused),
            (". @", Refused),
            ("python3 tool.py @", Plain),
            ("sed -n 1p @", Plain),
            ("sed -e 's/a/b/' @", Plain),
            ("awk '{print $1}' @", Plain),
            ("awk -F: '{print $1}' @", Plain),
            ("awk -f prog.awk @", Plain),
            ("env LANG=C sort @", Plain),
            ("perl script.pl @", Plain),
            ("node tool.js @", Plain),
            ("find @ -name x", Plain),
            ("find . -name @", Plain),
            ("sh script.sh @", Plain),
            ("printf '%s %s\\n' a @", Plain),
            ("[ -n @ ]", Plain),
            ("sh -c @", Refused),
            ("bash -c \"x @\"", Refused),
            ("bash -lc \"vim \"@", Refused),
            ("bash -c@", Refused),
            ("python3 -c @", Refused),
            ("python3.12 -c @", Refused),
            ("perl -e @", Refused),
            ("perl -ne @", Refused),
            ("node --eval=@", Refused),
            ("node --eval @", Refused),
            ("deno eval @", Refused),
            ("awk @ f", Refused),
            ("awk -F: @ f", Refused),
            ("sed @ f", Refused),
            ("sed -n @ f", Refused),
            ("sed -e @ f", Refused),
            ("find . -exec @ \\;", Refused),
            ("source @", Refused),
            ("env sh -c @", Refused),
            ("env -S @", Refused),
            ("xargs sh -c @", Refused),
            ("sudo bash -c @", Refused),
            ("nohup python3 -c @", Refused),
            ("printf @", Refused),
            ("printf '%d\\n' @", Refused),
            ("printf '%5.2x' @", Refused),
            ("[ @ -eq 1 ]", Refused),
            // A shell named by a variable, a line continuation, options between `-c` and its
            // code, code on stdin, joined `-e"…"`, digits in a cluster (#1816).
            ("$SHELL -ic \"myalias @\"", Refused),
            ("\"$SHELL\" -c \"vim @\"", Refused),
            ("$EDITOR @", Plain),
            ("bash -c \\\n  \"echo @\"", Refused),
            ("bash \\\n-c \"echo @\"", Refused),
            ("printf \\\n-v @ x", Refused),
            ("vim \\\n @", Plain),
            ("bash -c -- \"echo @\"", Refused),
            ("bash -c -l \"echo @\"", Refused),
            ("bash <<< \"echo @\"", Refused),
            ("echo \"echo @\" | bash", Refused),
            ("echo \"echo @\" | sudo python3", Refused),
            ("echo @ | sort", Plain),
            ("echo @ || bash x.sh", Plain),
            ("perl -e\"print q(@)\"", Refused),
            ("python3 -c\"print('@')\"", Refused),
            ("perl -0pe \"s/a/@/\"", Refused),
            ("su -c \"vim @\" bob", Refused),
            ("ruby -r find -e \"puts '@'\"", Refused),
            ("node -p \"'@'.length\"", Refused),
            ("flock /tmp -c \"echo @\"", Refused),
            ("php -r \"echo '@';\"", Refused),
            ("nix-shell --run \"x @\"", Refused),
            ("vim -c \"e @\"", Refused),
            ("xterm -e \"vim @\"", Refused),
            ("grep sed @", Plain),
            ("man awk @", Plain),
            ("[[ -n x && 1 -lt @ ]]", Refused),
            ("echo $@", Refused),
            ("shift @", Refused),
            ("./@", Plain),
            ("sudo ./@", Plain),
            ("[ -p @ ]", Plain),
            ("rsync -av -e ssh @ host:", Refused),
            ("perl -ne 'print' @", Refused),
            ("perl -pe 's/a/b/' @", Refused),
            ("cp -r \"@\" /backup/", Double),
            ("mkdir -p \"@/new\"", Double),
            ("gnuplot -e \"plot '@'\"", Refused),
            ("psql -c \"x '@'\"", Refused),
            ("TAR_OPTIONS=@ tar xf a.tar", Refused),
            ("file=@ ./x.sh", Plain),
            ("(echo \"x @\") | sh", Refused),
            ("{ echo \"x @\"; } | sh", Refused),
            ("( case $x in a) eval @;; esac )", Refused),
            ("echo \"echo @\" |\nbash", Refused),
            ("echo \"echo @\" |& bash", Refused),
            ("echo \"echo @\" | bash -s -- x", Refused),
            ("echo \"echo @\" | python3 - x", Refused),
            ("echo \"echo @\" | ssh host", Refused),
            ("echo \"echo @\" | ${SHELL:-sh}", Refused),
            ("echo \"x @\" | (cd y; sh)", Refused),
            ("echo \"x @\" | { cd y; sh; }", Refused),
            ("echo \"x @\" | (cd y; (sh))", Refused),
            ("echo \"x @\" | (cd y; cat) | sort", Double),
            ("/bin/$X -c @", Refused),
            ("python$V -c @", Refused),
            ("echo \"x @\" | /bin/$X", Refused),
            ("$HOME/bin/python3 -c @", Refused),
            ("$HOME/bin/python3 tool.py @", Plain),
            ("$HOME/bin/python3 @", Refused),
            ("$EDITOR @", Plain),
            ("$VISUAL @", Plain),
            ("\"/opt/a $X\" -c @", Refused),
            ("watch \"sh @\"", Refused),
            ("watch \"cat @\"", Refused),
            ("ssh host \"cat @\"", Refused),
            ("su -c \"cat @\" user", Refused),
            ("timeout 5 sh -c \"cat @\"", Refused),
            ("xargs -I{} sh -c \"cat @\"", Refused),
            ("env \"sh\" -c @", Refused),
            // No program is named `sh -c` with its blank: nothing runs the name.
            ("nohup \"sh -c\" @", Plain),
            ("timeout 5 \"/opt/a b/$X\" -c @", Refused),
            ("ssh host \"sh @\"", Refused),
            ("su -c \"x @\"", Refused),
            ("tmux new \"vim @\"", Refused),
            ("echo \"x @\"", Double),
            ("grep -e \"foo @\" file", Double),
            ("notify-send \"Done: @\"", Double),
            ("ls '@ x'", Single),
            ("cd \"@/My Files\"", Double),
            ("lp -d $PRINTER -n 2 @", Plain),
            ("python3 -m json.tool --indent 2 @", Refused),
            ("python3 -m json.tool @", Plain),
            ("gpg -c \"@\"", Refused),
            ("gpg -c @", Plain),
            ("gcc -c \"@\"", Refused),
            ("qemu-system-x86_64 -cdrom \"@\"", Refused),
            ("ls @ | grep sh", Refused),
            ("perl -lne 'print' @", Refused),
            ("perl -0777ne 'print' @", Refused),
            ("perl -e 'print <>' @", Refused),
            ("vim +10 @", Plain),
            ("vim +/x @", Refused),
            ("echo \"x @\" {a,b} | sh", Refused),
            ("echo \"x @\" | # c\nsh", Refused),
            ("echo \"x @\" | if true; then sh; fi", Refused),
            ("{ cd .; sh; } <<< @", Refused),
            ("echo \"x @\" | bash -o pipefail", Refused),
            ("echo \"x @\"\\|| sh", Refused),
            ("echo \"x @\" | tee >(sh)", Refused),
            ("echo @ | xargs -I{} sh -c \"echo {}\"", Refused),
            ("echo @ | at now", Refused),
            ("echo $(\")\") @", Refused),
            ("ls $(eval ${x#){} @)", Refused),
            ("echo $'\\'' ; eval @ #'", Refused),
            ("echo x\\|& sh -c @", Refused),
            ("env -S \"sh -c\" @", Refused),
            ("/bin/s[h] -c @", Refused),
            ("integer n=@", Refused),
            ("x=@ eval y", Refused),
            ("git commit -am \"Update @\"", Double),
            ("FILE=@ ~/.local/bin/tool", Plain),
            ("FILE=@ ./x; de\\clare y", Refused),
            ("ls @ | sort", Plain),
            ("echo \"x @\" | less", Double),
            ("tar czf b-$(date +%F).tgz @ && ls", Plain),
            ("watch \"sh \"@", Refused),
            ("watch 'sh '@", Refused),
            ("watch sh\\ @", Refused),
            ("timeout 5 @\" sh\"", Refused),
            ("timeout 5 @\\ sh", Refused),
            ("echo \"x \"@", Plain),
            ("echo x\\ @", Plain),
            ("sudo \"$X y\" -c @", Refused),
            ("cd watch && ls @", Plain),
            ("FILE=@ ./x.sh", Plain),
            ("WINEPREFIX=@ wine x", Plain),
            ("FILE=@ sh x.sh", Refused),
            ("FILE=@ ./x.sh; declare -i y", Refused),
            ("FILE=@ \\let x", Refused),
            ("EDITOR=@ git commit", Refused),
            ("GIT_SSH_COMMAND=@ git fetch", Refused),
            ("grep -e \"foo @\" x", Double),
            ("grep -e @ x", Plain),
            ("foo bash -c @", Refused),
            ("foo bash -lc x @", Plain),
            ("foo bash -lc @", Refused),
            ("perl -e 'x' -e @", Refused),
            ("perl -e 'x' @", Plain),
            ("perl -I @ x.pl", Refused),
            ("perl -Ilib x.pl @", Plain),
            ("sed -e x -e @ f", Refused),
            ("find . -exec ssh h @ \\;", Refused),
            ("find . -exec $X @ \\;", Plain),
            ("xterm -xe \"vim @\"", Refused),
            // A code-running program: refused among its options and as its program (#1816).
            ("python3 -xc @", Refused),
            ("python3 -X dev tool.py @", Plain),
            ("python3 -Z tool.py @", Refused),
            ("python3 @", Refused),
            ("pypy3 -c @", Refused),
            ("sh @", Refused),
            ("bash -x script.sh @", Plain),
            ("node -p @", Refused),
            ("bun -p @", Refused),
            ("deno run x.ts @", Plain),
            ("deno run @", Refused),
            ("php -r @", Refused),
            ("php -R @", Refused),
            ("php tool.php @", Plain),
            ("fish -C @", Refused),
            ("fish -C 'x' script.fish @", Plain),
            ("pwsh -Command @", Refused),
            ("pwsh -c x @", Refused),
            ("pwsh -enc @", Refused),
            ("pwsh -File x.ps1 @", Plain),
            ("gawk -i @", Refused),
            ("gawk -i inplace '{print}' @", Plain),
            ("sed -l @", Refused),
            ("julia -e @", Refused),
            ("julia tool.jl @", Plain),
            ("Rscript -e @", Refused),
            ("Rscript tool.R @", Plain),
            ("guile -c @", Refused),
            ("sbcl --script @", Refused),
            ("$SHELL -c x @", Refused),
            ("$EDITOR -O @", Refused),
            ("$SHELL @", Plain),
            ("vim @", Plain),
            ("vim \"@\"", Double),
            ("nvim -O @", Plain),
            ("emacs @", Plain),
            ("vim +@", Refused),
            ("vim -c @", Refused),
            ("emacs --eval @", Refused),
            ("emacs -l @", Refused),
            ("printf '%f' @", Refused),
            ("printf '%*s' 5 @", Refused),
            ("printf '%b %q %-10s' @", Plain),
            ("test 1 -lt @ && echo y", Refused),
            ("watch ls @", Refused),
            ("ssh host cat @", Refused),
            ("echo $(ls) @", Plain),
            ("tar czf b-$(date +%F).tgz @", Plain),
            ("echo $(echo @)", Refused),
            ("echo $(case x in a) echo;; esac) @", Refused),
            ("echo `ls` @", Plain),
            ("echo \"$(ls) @\"", Double),
            ("echo \"$(basename \"@\")\"", Refused),
            ("echo ${x:-@}", Refused),
            ("(cd x; vim @)", Plain),
            ("(cd x; sh @)", Refused),
            ("((x)); vim @", Refused),
            ("{ vim @; }", Plain),
            ("{ vim x; } | sort @", Plain),
            ("cat <<EOF\n@\nEOF", Refused),
            ("diff <(ls) @", Plain),
            ("diff <(sort @) x", Refused),
            ("vim x # @", Refused),
        ] {
            assert_eq!(at(line), want, "{line}");
        }
    }

    /// A placeholder inside the line's own `"…"` gets a word that sh reads as that word,
    /// never as code; one in `'…'` none (#1816).
    #[cfg(unix)]
    #[test]
    fn put_keeps_a_word_one_word_inside_quotes() {
        let evil = "$(echo INJECTED) x'y";
        let w = crate::config::quote(evil);
        for line in ["printf '%s\\n' @", "printf '%s\\n' \"@\"", "printf '%s\\n' \"[@]\""] {
            let out = std::process::Command::new("sh").arg("-c").arg(put(line, "@", &w).unwrap()).output().unwrap();
            let want = if line.contains('[') { format!("[{evil}]\n") } else { format!("{evil}\n") };
            assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{line}");
        }
        let out = std::process::Command::new("sh").arg("-c").arg(put("printf '%s\\n' 'a @ b'", "@", &w).unwrap()).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("a {evil} b\n"));
        // Two plain `{dir}` are fine; one built into a command line for another shell is not.
        assert_eq!(put("echo --a={dir} --b={dir}", "{dir}", "/w").as_deref(), Some("echo --a=/w --b=/w"));
        assert_eq!(put("xterm -e \"cd {dir} && pwd\"", "{dir}", "/w"), None);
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
