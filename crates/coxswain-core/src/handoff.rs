//! The handoff: what Coxswain does not do with a repository itself (commit, push, pull, fetch,
//! the upstream, the config) opens in the user's own tool. `[git] tool` names it; empty, the
//! first one installed of lazygit, gitui, tig and the desktop clients of the system, and with
//! none, a terminal in the repository. Looked up when the action is used or Settings lists the
//! tools, never at startup.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use crate::config::quote;
use crate::t;

/// A handoff found no tool: the notice that says what to install shows (`notices`), saying
/// what opened instead: `OPENED_SHELL`, `OPENED_TERMINAL` or `OPENED_NOTHING` (0: none missed).
pub static MISSING: AtomicU8 = AtomicU8::new(0);
/// A shell in the terminal app's own terminal.
pub const OPENED_SHELL: u8 = 1;
/// A terminal window.
pub const OPENED_TERMINAL: u8 = 2;
/// No terminal was found to open either.
pub const OPENED_NOTHING: u8 = 3;

/// What opens, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff {
    /// The repository's top folder: the tool runs there.
    pub root: PathBuf,
    /// The tool's name; none when a terminal opens because no tool was found.
    pub name: Option<String>,
    pub run: Run,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    /// A command line (`tools::Line::command`), run in the terminal the terminal app runs in,
    /// which waits for it.
    Here(String),
    /// A command line (`tools::Line::command`), started on its own in `root`.
    Line(String),
    /// A program and its arguments, started on its own in `root`.
    /// (Text: a repository whose path is no valid text is refused before it gets here.)
    Spawn(String, Vec<String>),
}

/// A tool Coxswain knows: its name (in Settings and `[git] tool`), whether it is a window of its
/// own (else it runs in a terminal), where it is (a program on PATH, or a path; `~` and
/// `%VAR%` are expanded), and its arguments (`{dir}` is the repository; none: it reads the
/// folder it runs in).
struct Known {
    name: &'static str,
    window: bool,
    at: &'static [&'static str],
    args: &'static [&'static str],
}

const fn k(
    name: &'static str,
    window: bool,
    at: &'static [&'static str],
    args: &'static [&'static str],
) -> Known {
    Known {
        name,
        window,
        at,
        args,
    }
}

const DIR: &[&str] = &["{dir}"];

/// The tools of `os` (`std::env::consts::OS`, or `android` in Termux), in the order they are
/// tried: the terminal ones first, then the desktop clients.
fn known(os: &str) -> Vec<Known> {
    let mut v = vec![
        k("lazygit", false, &["lazygit"], &[]),
        k("gitui", false, &["gitui"], &[]),
        k("tig", false, &["tig"], &[]),
    ];
    let git_gui: &[&str] = match os {
        "android" => return v,
        "windows" => &["git-gui"],
        "macos" => &[
            "git-gui",
            "/opt/homebrew/libexec/git-core/git-gui",
            "/usr/local/libexec/git-core/git-gui",
        ],
        _ => &[
            "git-gui",
            "/usr/lib/git-core/git-gui",
            "/usr/libexec/git-core/git-gui",
            "/usr/local/libexec/git-core/git-gui",
            "/usr/pkg/libexec/git-core/git-gui",
        ],
    };
    v.extend(match os {
        "macos" => vec![
            k(
                "GitHub Desktop",
                true,
                &[
                    "/Applications/GitHub Desktop.app",
                    "~/Applications/GitHub Desktop.app",
                ],
                DIR,
            ),
            k(
                "GitKraken",
                true,
                &[
                    "/Applications/GitKraken.app",
                    "~/Applications/GitKraken.app",
                ],
                &["-p", "{dir}"],
            ),
            k(
                "Sublime Merge",
                true,
                &[
                    "smerge",
                    "/Applications/Sublime Merge.app/Contents/SharedSupport/bin/smerge",
                ],
                DIR,
            ),
            k(
                "Fork",
                true,
                &["/Applications/Fork.app", "~/Applications/Fork.app"],
                DIR,
            ),
            k(
                "Sourcetree",
                true,
                &[
                    "/Applications/Sourcetree.app",
                    "~/Applications/Sourcetree.app",
                ],
                DIR,
            ),
        ],
        "windows" => vec![
            k(
                "GitHub Desktop",
                true,
                &[r"%LOCALAPPDATA%\GitHubDesktop\GitHubDesktop.exe"],
                &["--cli-open={dir}"],
            ),
            k(
                "GitKraken",
                true,
                &[r"%LOCALAPPDATA%\gitkraken\gitkraken.exe"],
                &["-p", "{dir}"],
            ),
            k(
                "Sublime Merge",
                true,
                &["smerge", r"C:\Program Files\Sublime Merge\smerge.exe"],
                DIR,
            ),
            k(
                "Fork",
                true,
                &[
                    r"%LOCALAPPDATA%\Fork\current\Fork.exe",
                    r"%LOCALAPPDATA%\Fork\Fork.exe",
                ],
                DIR,
            ),
            k(
                "Sourcetree",
                true,
                &[r"%LOCALAPPDATA%\SourceTree\SourceTree.exe"],
                &["-f", "{dir}"],
            ),
        ],
        // FreeBSD, the other BSDs, illumos, Linux.
        _ => vec![
            k(
                "GitHub Desktop",
                true,
                &["github-desktop"],
                &["--cli-open={dir}"],
            ),
            k("GitKraken", true, &["gitkraken"], &["-p", "{dir}"]),
            k(
                "Sublime Merge",
                true,
                &["smerge", "/opt/sublime_merge/sublime_merge"],
                DIR,
            ),
            k("gitg", true, &["gitg"], &[]),
            k("git-cola", true, &["git-cola"], &[]),
        ],
    });
    v.push(k("git gui", true, git_gui, &[]));
    v.push(k("gitk", true, &["gitk"], &[]));
    v
}

/// A tool found: its name, whether it is a window, and its program and arguments.
struct Found {
    name: &'static str,
    window: bool,
    program: String,
    args: Vec<String>,
    /// Whether the repository's path is among the arguments.
    names_dir: bool,
}

/// `t` where `look` finds it, with its arguments for the repository `root`. A Mac's app is
/// started with `open -a`.
fn find(t: &Known, root: &Path, look: &dyn Fn(&str) -> Option<PathBuf>) -> Option<Found> {
    let at = t.at.iter().find_map(|a| look(a))?;
    let dir = root.to_string_lossy();
    let mut args: Vec<String> = t.args.iter().map(|a| a.replace("{dir}", &dir)).collect();
    let mut program = at.to_string_lossy().into_owned();
    if program.ends_with(".app") {
        let mut open = vec!["-a".to_string(), program];
        if t.args != DIR {
            open.push("--args".into());
        }
        open.append(&mut args);
        (program, args) = ("open".into(), open);
    }
    Some(Found {
        name: t.name,
        window: t.window,
        program,
        args,
        names_dir: t.args.iter().any(|a| a.contains("{dir}")),
    })
}

/// The names of the tools installed here, in the order they are tried: for Settings.
pub fn installed() -> Vec<&'static str> {
    known(os())
        .into_iter()
        .filter(|t| display() || !t.window)
        .filter(|t| t.at.iter().any(|a| look(a).is_some()))
        .map(|t| t.name)
        .collect()
}

/// The handoff from `dir` with the tool `[git] tool` names, for the terminal app (`terminal`)
/// or the desktop app; a terminal window is the one config.toml's `terminal` (`term`) names.
/// Nothing is run; outside a repository, the reason it cannot be.
pub fn handoff(tool: &str, term: &str, dir: &Path, terminal: bool) -> Result<Handoff, String> {
    let r = crate::terminals::here(|s| plan(tool, term, dir, terminal, &look, s));
    let missed = match &r {
        Ok(Handoff { name: None, run: Run::Here(_), .. }) => OPENED_SHELL,
        Ok(Handoff { name: None, .. }) => OPENED_TERMINAL,
        Err(Missing::Nothing) => OPENED_NOTHING,
        _ => 0,
    };
    if missed != 0 {
        MISSING.store(missed, Ordering::Relaxed);
    }
    r.map_err(Missing::text)
}

/// Why there is no handoff.
#[derive(Debug, PartialEq, Eq)]
enum Missing {
    NoRepo,
    /// The tool `[git] tool` names is one Coxswain knows, and it is not installed.
    NotFound(String),
    /// No tool, and no terminal to open either.
    Nothing,
    /// The tool found runs in a terminal, and there is no terminal to open it in.
    NoTerminal(String),
    /// The tool or the terminal is told the repository's path, which is no valid text: as text
    /// it would be another folder's.
    OddPath(PathBuf),
}

impl Missing {
    fn text(self) -> String {
        match self {
            Missing::NoRepo => t!("gittool.no_repo"),
            Missing::NotFound(name) => t!("gittool.not_found", "name" => name),
            Missing::Nothing => t!("gittool.nothing"),
            Missing::NoTerminal(name) => t!("gittool.no_terminal", "name" => name),
            Missing::OddPath(dir) => crate::images::odd(&dir),
        }
    }
}

fn os() -> &'static str {
    if crate::termux::active() {
        "android"
    } else {
        std::env::consts::OS
    }
}

/// A desktop to open windows on: always on a Mac and Windows.
fn display() -> bool {
    cfg!(any(windows, target_os = "macos"))
        || ["WAYLAND_DISPLAY", "DISPLAY"]
            .iter()
            .any(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()))
}

/// Where `at` is: a program on PATH by its name (so a Flatpak runs it on the host), a path
/// as it is, with `~` and `%VAR%` expanded.
fn look(at: &str) -> Option<PathBuf> {
    if !at.contains(['/', '\\']) {
        return crate::tools::which(at).map(|_| PathBuf::from(at));
    }
    let mut s = at.to_string();
    if let Some(rest) = s.strip_prefix("~/") {
        s = crate::dirs::home_dir()?
            .join(rest)
            .to_str()?
            .to_string();
    }
    let p = PathBuf::from(vars(s, &|v| std::env::var(v).ok())?);
    p.exists().then_some(p)
}

/// `s` with each `%VAR%` replaced by what `var` says it is.
fn vars(mut s: String, var: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    // On after what went in: a value that names itself would go round for ever.
    let mut from = 0;
    while let Some(a) = s[from..].find('%').map(|i| from + i) {
        let b = a + 1 + s[a + 1..].find('%')?;
        let v = var(&s[a + 1..b])?;
        s.replace_range(a..=b, &v);
        from = a + v.len();
    }
    Some(s)
}

/// The handoff on the system `s` says (its programs on PATH, environment and terminals), with
/// tools found by `look` (a tool's places) and the terminal `term` names.
fn plan(
    tool: &str,
    term: &str,
    dir: &Path,
    terminal: bool,
    look: &dyn Fn(&str) -> Option<PathBuf>,
    s: &crate::terminals::Sys,
) -> Result<Handoff, Missing> {
    let (os, var) = (s.os, s.var);
    // Only inside a repository; asking git would run a program for that.
    let root = dir
        .ancestors()
        .find(|a| {
            a.join(".git").exists()
                || a.join(".jj").is_dir()
                || a.join(".hg").is_dir()
                || a.join(".svn/wc.db").is_file()
                || a.join("CVS/Entries").is_file()
        })
        .ok_or(Missing::NoRepo)?
        .to_path_buf();
    // A Subversion or CVS working copy: no git tool reads it, so a terminal there, for
    // `svn update` and the like (unless a command of the user's own is named).
    let no_git_tool = root.join(".svn").is_dir() || root.join("CVS").is_dir();
    let odd = root.to_str().is_none();
    // (A terminal that opens the same for another folder is not told the path: it starts in it.)
    let emulator = |inner: &[String], none: Missing| {
        let run = in_emulator(term, &root, inner, s);
        if odd && run != in_emulator(term, Path::new("/"), inner, s) { Err(Missing::OddPath(root.clone())) } else { run.ok_or(none) }
    };
    let desktop = matches!(os, "macos" | "windows")
        || os != "android" && var("WAYLAND_DISPLAY").or_else(|| var("DISPLAY")).is_some();
    let tools = known(os);
    let tool = tool.trim();
    let found = if no_git_tool && (tool.is_empty() || tools.iter().any(|t| t.name.eq_ignore_ascii_case(tool))) {
        None
    } else if tool.is_empty() {
        tools
            .iter()
            .filter(|t| desktop || !t.window)
            .find_map(|t| find(t, &root, look))
    } else if let Some(t) = tools.iter().find(|t| t.name.eq_ignore_ascii_case(tool)) {
        Some(find(t, &root, look).ok_or_else(|| Missing::NotFound(t.name.into()))?)
    } else {
        // A command of the user's own: `%d` is the repository. One that starts with a terminal
        // tool runs in a terminal; any other the desktop app starts on its own, and the
        // terminal app runs in its terminal (a window of its own then holds it until closed).
        // On Windows cmd.exe reads the line, and expands `%` even inside quotes, so the path never
        // goes into it: `%d` is `.`, the repository the command runs in.
        // In the command's own quotes (`"%d"`) sh would read the quoted path as code: there the
        // quotes are closed around it (`tools::put`).
        if odd && os != "windows" && tool.contains("%d") {
            return Err(Missing::OddPath(root));
        }
        let cmd = if os == "windows" { tool.replace("%d", ".") } else { crate::tools::put(tool, "%d", &quote(&root.to_string_lossy())) };
        let first = cmd
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        let stem = Path::new(&first).file_stem().unwrap_or_default();
        let in_terminal = tools
            .iter()
            .any(|t| !t.window && stem.eq_ignore_ascii_case(t.name));
        // `%d` is quoted for sh: the user's `$SHELL` (fish) may read quotes otherwise.
        let run = if terminal {
            Run::Here(cmd)
        } else if in_terminal {
            let (sh, flag) = if os == "windows" { ("cmd", "/C") } else { ("sh", "-c") };
            emulator(&[sh.into(), flag.into(), cmd], Missing::NoTerminal(first.clone()))?
        } else {
            Run::Line(cmd)
        };
        return Ok(Handoff {
            root,
            name: Some(first.clone()),
            run,
        });
    };
    // No tool: a shell in the repository, in this terminal or a new one.
    let Some(f) = found else {
        let run = if terminal {
            let sh = if os == "windows" { "cmd".into() } else { var("SHELL").unwrap_or_else(|| "sh".into()) };
            Run::Here(quote(&sh))
        } else {
            emulator(&[], Missing::Nothing)?
        };
        return Ok(Handoff {
            root,
            name: None,
            run,
        });
    };
    if odd && f.names_dir {
        return Err(Missing::OddPath(root));
    }
    let name = Some(f.name.to_string());
    let run = if f.window {
        Run::Spawn(f.program, f.args)
    } else if terminal {
        let words: Vec<String> = std::iter::once(&f.program)
            .chain(&f.args)
            .map(|a| quote(a))
            .collect();
        Run::Here(words.join(" "))
    } else {
        let inner: Vec<String> = std::iter::once(f.program).chain(f.args).collect();
        emulator(&inner, Missing::NoTerminal(f.name.to_string()))?
    };
    Ok(Handoff { root, name, run })
}

/// A new terminal window in `root` running `inner` (a program and its arguments), or the shell
/// when `inner` is empty: the terminal `term` names, as F2's *Open a terminal here* opens it.
fn in_emulator(term: &str, root: &Path, inner: &[String], s: &crate::terminals::Sys) -> Option<Run> {
    Some(match crate::terminals::open(term, &root.to_string_lossy(), inner, s)? {
        crate::terminals::How::Spawn(p, a) => Run::Spawn(p, a),
        crate::terminals::How::Line(l) => Run::Line(l),
    })
}

/// Start `h` (a `Run::Spawn` or `Run::Line`) in its repository, on its own: in a Flatpak, on
/// the host. A program that fails at once says why.
pub fn spawn(h: &Handoff) -> std::io::Result<()> {
    let mut c = match &h.run {
        Run::Spawn(program, args) => {
            let mut c = crate::tools::user_command(program);
            c.args(args);
            c
        }
        Run::Line(cmd) => crate::tools::Line::from(cmd.clone()).command(),
        Run::Here(_) => return Err(std::io::Error::other("not a program to start")),
    };
    c.current_dir(&h.root);
    crate::tools::spawn_watched(c, std::time::Duration::from_secs(1))
}

/// What the status line says once the tool has opened.
pub fn opened(h: &Handoff) -> String {
    match (&h.name, &h.run) {
        (Some(name), _) => t!("gittool.opened", "name" => name),
        (None, Run::Here(_)) => t!("gittool.shell"),
        (None, _) => t!("gittool.terminal"),
    }
}

/// The line that installs a git tool here, if Coxswain knows one: lazygit, else tig.
pub fn install() -> Option<String> {
    crate::tools::install("lazygit").or_else(|| crate::tools::install("tig"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake PATH: a temporary folder holding (empty) programs, and a repository.
    struct Fake {
        bin: PathBuf,
        repo: PathBuf,
        top: PathBuf,
    }

    impl Fake {
        fn new(name: &str, programs: &[&str]) -> Fake {
            let top = std::env::temp_dir()
                .join(format!("coxswain-handoff-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&top);
            let (bin, repo) = (top.join("bin"), top.join("repo"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            std::fs::create_dir_all(repo.join("src")).unwrap();
            for p in programs {
                std::fs::write(bin.join(p), "").unwrap();
            }
            Fake { bin, repo, top }
        }

        /// `plan` with this PATH: a program by its name in `bin`.
        fn plan(
            &self,
            os: &str,
            tool: &str,
            dir: &Path,
            terminal: bool,
            env: &[(&str, &str)],
        ) -> Result<Handoff, Missing> {
            // Only the fake PATH: the machine's own paths (git gui in git's folder) are not seen.
            let look = |a: &str| -> Option<PathBuf> {
                let bare = !a.contains(['/', '\\']);
                (bare && self.bin.join(a).is_file()).then(|| PathBuf::from(a))
            };
            let has = |p: &str| self.bin.join(p).is_file();
            let var = |v: &str| {
                env.iter()
                    .find(|(k, _)| *k == v)
                    .map(|(_, x)| x.to_string())
            };
            let app = |_: &str| false;
            let s = crate::terminals::Sys { os, has: &has, var: &var, app: &app, delegated: None };
            plan(tool, "", dir, terminal, &look, &s)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.top);
        }
    }

    const X: &[(&str, &str)] = &[("DISPLAY", ":0"), ("SHELL", "/bin/zsh")];

    fn spawn(p: &str, a: &[&str]) -> Run {
        Run::Spawn(p.into(), a.iter().map(|s| s.to_string()).collect())
    }

    /// A repository whose path is no valid text: a tool that runs in it opens, one that is told
    /// its path is refused, as the path would be another folder's (#2000).
    // (macOS refuses such a file name.)
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn handoff_never_names_a_look_alike_repository() {
        use std::os::unix::ffi::OsStrExt;
        let f = Fake::new("odd", &["lazygit", "foot", "smerge", "gitg"]);
        let repo = f.top.join(std::ffi::OsStr::from_bytes(b"r\xff"));
        for r in [&repo, &f.top.join("r\u{fffd}")] {
            std::fs::create_dir_all(r.join(".git")).unwrap();
        }
        let plan = |tool: &str, terminal| f.plan("linux", tool, &repo, terminal, X);
        let odd = || Err(Missing::OddPath(repo.clone()));
        for (tool, run) in [("lazygit", "lazygit"), ("mytool -x", "mytool -x")] {
            let h = plan(tool, true).unwrap();
            assert_eq!((&h.root, h.run), (&repo, Run::Here(run.into())), "{tool} runs in the repository itself");
        }
        assert_eq!(plan("gitg", false).unwrap().run, spawn("gitg", &[]));
        // The path is an argument: of the tool, of the user's own command, of the terminal.
        assert_eq!(plan("Sublime Merge", true), odd());
        assert_eq!(plan("mytool %d", true), odd());
        assert_eq!(plan("mytool \"%d\"", false), odd());
        assert_eq!(plan("lazygit", false), odd());
        assert_eq!(plan("lazygit -x", false), odd());
        assert!(Missing::OddPath(repo.clone()).text().ends_with(&t!("err.odd_path")));
        for t in ["lazygit", "smerge", "gitg"] {
            std::fs::remove_file(f.bin.join(t)).unwrap();
        }
        assert_eq!(plan("", false), odd(), "a terminal in the repository");
        // xterm is not told the folder: it starts in it.
        std::fs::rename(f.bin.join("foot"), f.bin.join("xterm")).unwrap();
        let h = plan("", false).unwrap();
        assert_eq!((h.root, h.run), (repo.clone(), spawn("xterm", &[])));
    }

    #[test]
    fn handoff_detection_order() {
        let f = Fake::new("order", &["gitk", "tig", "gitui", "smerge", "foot"]);
        let src = f.repo.join("src");
        let h = f.plan("linux", "", &src, true, X).unwrap();
        assert_eq!(h.root, f.repo, "the repository's top folder");
        assert_eq!(h.name.as_deref(), Some("gitui"), "gitui before tig");
        assert_eq!(h.run, Run::Here("gitui".into()), "in this terminal");
        std::fs::write(f.bin.join("lazygit"), "").unwrap();
        let h = f.plan("freebsd", "", &src, true, X).unwrap();
        assert_eq!(h.name.as_deref(), Some("lazygit"), "lazygit first");
        // The desktop app: a terminal tool in a new terminal.
        let h = f.plan("linux", "", &src, false, X).unwrap();
        let at = format!("--working-directory={}", f.repo.display());
        assert_eq!(h.run, spawn("foot", &[&at, "lazygit"]));
        // No terminal tools: the desktop clients, in order.
        for t in ["lazygit", "gitui", "tig"] {
            std::fs::remove_file(f.bin.join(t)).unwrap();
        }
        let repo = f.repo.to_string_lossy();
        let h = f.plan("openbsd", "", &src, true, X).unwrap();
        assert_eq!(h.name.as_deref(), Some("Sublime Merge"));
        assert_eq!(
            h.run,
            spawn("smerge", &[&repo]),
            "the repository as argument"
        );
        std::fs::remove_file(f.bin.join("smerge")).unwrap();
        let h = f.plan("linux", "", &src, false, X).unwrap();
        assert_eq!(
            (h.name.as_deref(), h.run),
            (Some("gitk"), spawn("gitk", &[]))
        );
        // Without a desktop (ssh), no window: the shell in this terminal.
        let h = f
            .plan("linux", "", &src, true, &[("SHELL", "/bin/zsh")])
            .unwrap();
        assert_eq!((h.name, h.run), (None, Run::Here("/bin/zsh".into())));
    }

    /// A Subversion or CVS working copy: no git tool, the shell in it (for `svn update`).
    #[test]
    fn handoff_svn_and_cvs_get_a_terminal() {
        let f = Fake::new("svn", &["lazygit"]);
        let wc = f.top.join("wc");
        std::fs::create_dir_all(wc.join(".svn")).unwrap();
        std::fs::write(wc.join(".svn/wc.db"), "").unwrap();
        let h = f.plan("linux", "", &wc, true, X).unwrap();
        assert_eq!((h.root, h.name, h.run), (wc.clone(), None, Run::Here("/bin/zsh".into())));
        let h = f.plan("linux", "lazygit", &wc, true, X).unwrap();
        assert_eq!(h.name, None);
        let co = f.top.join("co");
        std::fs::create_dir_all(co.join("CVS")).unwrap();
        std::fs::write(co.join("CVS/Entries"), "").unwrap();
        assert_eq!(f.plan("linux", "", &co, true, X).unwrap().name, None);
    }

    #[test]
    fn handoff_terminal_fallback() {
        let f = Fake::new("fallback", &["kitty"]);
        let repo = f.repo.to_string_lossy().into_owned();
        let h = f.plan("linux", "", &f.repo, false, X).unwrap();
        assert_eq!(
            (h.name, h.run),
            (None, spawn("kitty", &["--directory", &repo])),
            "a terminal in the repository"
        );
        let h = f.plan("windows", "", &f.repo, false, &[]).unwrap();
        assert_eq!(
            h.run,
            spawn("cmd", &["/C", "start", "", "powershell"])
        );
        let h = f.plan("macos", "", &f.repo, false, &[]).unwrap();
        assert_eq!(h.run, spawn("open", &["-a", "Terminal", &repo]));
        let h = f.plan("windows", "", &f.repo, true, &[]).unwrap();
        assert_eq!(h.run, Run::Here("cmd".into()));
        // Nothing at all: no tool, no terminal, no desktop.
        let none = Fake::new("none", &[]);
        assert_eq!(
            none.plan("linux", "", &none.repo, false, X),
            Err(Missing::Nothing)
        );
        // A terminal tool and no terminal: the tool is named, not said to be missing.
        let tig = Fake::new("tig-alone", &["tig"]);
        assert_eq!(
            tig.plan("linux", "", &tig.repo, false, X),
            Err(Missing::NoTerminal("tig".into()))
        );
        assert_eq!(
            tig.plan("linux", "tig -C %d", &tig.repo, false, X),
            Err(Missing::NoTerminal("tig".into()))
        );
    }

    #[test]
    fn handoff_commands_per_terminal_and_system() {
        let f = Fake::new("terms", &["tig", "gnome-terminal", "wt"]);
        let h = f.plan("linux", "", &f.repo, false, X).unwrap();
        let at = format!("--working-directory={}", f.repo.display());
        assert_eq!(h.run, spawn("gnome-terminal", &[&at, "--", "tig"]));
        let own = [("DISPLAY", ":0"), ("TERMINAL", "wezterm"), ("SHELL", "sh")];
        std::fs::write(f.bin.join("wezterm"), "").unwrap();
        let h = f.plan("netbsd", "", &f.repo, false, &own).unwrap();
        assert_eq!(
            h.run,
            spawn("wezterm", &["start", "--cwd", &f.repo.to_string_lossy(), "--", "tig"]),
            "$TERMINAL first"
        );
        let h = f.plan("windows", "", &f.repo, false, &[]).unwrap();
        assert_eq!(h.run, spawn("wt", &["-d", ".", "tig"]));
        // No folder name reaches cmd.exe: `a&calc` would run calc.
        let evil = Fake::new("x&calc", &["cmd"]);
        let h = evil.plan("windows", "mytool %d", &evil.repo, false, &[]).unwrap();
        assert!(!format!("{:?}", h.run).contains("calc"), "{:?}", h.run);
        let Run::Spawn(p, a) = f.plan("macos", "", &f.repo, false, &[]).unwrap().run else {
            panic!()
        };
        assert_eq!(p, "osascript");
        assert!(
            a[1].contains("do script") && a[1].ends_with("&& tig\""),
            "{}",
            a[1]
        );
    }

    #[test]
    fn handoff_setting_names_a_tool_or_a_command() {
        let f = Fake::new("setting", &["lazygit", "gitk", "xterm"]);
        let repo = f.repo.to_string_lossy().into_owned();
        let h = f.plan("linux", "GITK", &f.repo, true, X).unwrap();
        assert_eq!(
            (h.name.as_deref(), h.run),
            (Some("gitk"), spawn("gitk", &[])),
            "by name"
        );
        assert_eq!(
            f.plan("linux", "Sublime Merge", &f.repo, true, X),
            Err(Missing::NotFound("Sublime Merge".into())),
            "named but not installed"
        );
        // A command of one's own: %d is the repository.
        let h = f.plan("linux", "gitui -d %d", &f.repo, true, X).unwrap();
        assert_eq!(h.run, Run::Here(format!("gitui -d {}", quote(&repo))));
        // In the command's own quotes the path stays one word, never code (#1816).
        let h = f.plan("linux", "gitui -d \"%d\"", &f.repo, true, X).unwrap();
        assert_eq!(h.run, Run::Here(format!("gitui -d \"\"{}\"\"", quote(&repo))));
        let h = f.plan("linux", "gitui -d %d", &f.repo, false, X).unwrap();
        let line = format!("gitui -d {}", quote(&repo));
        assert_eq!(
            h.run,
            spawn("xterm", &["-e", "sh", "-c", &line]),
            "in a terminal"
        );
        let h = f.plan("linux", "my-client", &f.repo, false, X).unwrap();
        assert_eq!(h.run, Run::Line("my-client".into()), "on its own");
    }

    #[test]
    fn handoff_vars_expand_once() {
        let var = |v: &str| match v {
            "SELF" => Some("%SELF%".to_string()),
            "A" => Some(r"C:\a".to_string()),
            _ => None,
        };
        assert_eq!(vars(r"%A%\x\%SELF%".into(), &var).as_deref(), Some(r"C:\a\x\%SELF%"));
        assert_eq!(vars("%NONE%".into(), &var), None);
    }

    #[test]
    fn handoff_mac_apps_open_with_open() {
        let f = Fake::new("mac", &[]);
        let tools = known("macos");
        let fork = tools.iter().find(|t| t.name == "Fork").unwrap();
        let kraken = tools.iter().find(|t| t.name == "GitKraken").unwrap();
        let app = |_: &str| Some(PathBuf::from("/Applications/X.app"));
        let repo = f.repo.to_string_lossy().into_owned();
        let got = find(fork, &f.repo, &app).unwrap();
        assert_eq!(
            (got.program.as_str(), got.args),
            (
                "open",
                vec!["-a".into(), "/Applications/X.app".into(), repo.clone()]
            )
        );
        let got = find(kraken, &f.repo, &app).unwrap();
        assert_eq!(
            got.args,
            ["-a", "/Applications/X.app", "--args", "-p", &repo]
        );
    }

    #[test]
    fn handoff_nothing_outside_a_repository() {
        let f = Fake::new("norepo", &["lazygit", "xterm"]);
        let outside = f.top.join("bin");
        assert_eq!(f.plan("linux", "", &outside, true, X), Err(Missing::NoRepo));
        assert_eq!(
            f.plan("linux", "my-tool", &outside, false, X),
            Err(Missing::NoRepo)
        );
        MISSING.store(0, Ordering::Relaxed);
        assert!(handoff("", "", &outside, true).is_err());
        assert_eq!(MISSING.load(Ordering::Relaxed), 0, "not a missing tool");
    }

    #[test]
    fn handoff_tools_on_every_system() {
        for os in [
            "freebsd", "netbsd", "openbsd", "illumos", "linux", "android", "macos", "windows",
        ] {
            let names: Vec<&str> = known(os).iter().map(|t| t.name).collect();
            assert_eq!(names[..3], ["lazygit", "gitui", "tig"], "{os}");
            assert_eq!(
                os == "android",
                names.len() == 3,
                "{os}: no windows in Termux"
            );
            if os != "android" {
                assert_eq!(names.last(), Some(&"gitk"), "{os}");
            }
        }
    }
}
