//! F2's entries: the user's `[[user_menu]]`, or else built-in ones chosen for the system and
//! for what is installed (a terminal, a SHA-256 tool, git), each offered only where it fits.
//! "Add your own command" opens config.toml at `[[user_menu]]`, with an example written first.

use crate::config::{Config, UserCommand};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where an entry is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    /// The cursor is on a file (not a folder, not `..`).
    File,
    /// The panel's folder is in a git repository.
    Git,
}

/// What F2 offers in `dir` with `file` under the cursor.
pub fn entries(cfg: &Config, dir: &Path, file: Option<&Path>) -> Vec<UserCommand> {
    let list = cfg.user_menu.clone().unwrap_or_else(|| builtin(cfg.terminal.as_deref().unwrap_or_default()));
    list.into_iter()
        .filter(|u| fits(u.when, dir, file))
        .collect()
}

fn fits(when: Option<When>, dir: &Path, file: Option<&Path>) -> bool {
    match when {
        None => true,
        Some(When::File) => file.is_some_and(Path::is_file),
        Some(When::Git) => dir.ancestors().any(|a| a.join(".git").exists()),
    }
}

/// The built-in entries for this system with the terminal `terminal` names (config.toml's),
/// labels in the current language. What is installed is looked up once.
fn builtin(terminal: &str) -> Vec<UserCommand> {
    static FOUND: std::sync::OnceLock<Vec<UserCommand>> = std::sync::OnceLock::new();
    let found = FOUND.get_or_init(|| {
        let os = if crate::termux::active() {
            "android"
        } else {
            std::env::consts::OS
        };
        defaults(os, &installed)
    });
    // The terminal's line, again only when the setting changed.
    static LINE: std::sync::Mutex<Option<(String, Option<String>)>> = std::sync::Mutex::new(None);
    let mut line = LINE.lock().unwrap_or_else(|e| e.into_inner());
    if line.as_ref().is_none_or(|(t, _)| t != terminal) {
        *line = Some((terminal.to_string(), crate::terminals::here(|s| crate::terminals::line(terminal, s))));
    }
    let open = line.as_ref().and_then(|(_, l)| l.clone());
    open.map(terminal_entry)
        .into_iter()
        .chain(found.iter().cloned())
        .map(|u| UserCommand {
            label: crate::t!(&u.label),
            ..u
        })
        .collect()
}

/// F2's *Open a terminal here* with the shell line that opens it.
fn terminal_entry(command: String) -> UserCommand {
    UserCommand { key: "t".into(), label: "usermenu.terminal".into(), command, wait: false, when: None }
}

/// A program on PATH; on Windows also an app alias (Windows Terminal's `wt`), which is not a
/// regular file.
pub(crate) fn installed(program: &str) -> bool {
    crate::tools::which(program).is_some()
        || (cfg!(windows)
            && std::env::var_os("LOCALAPPDATA").is_some_and(|d| {
                Path::new(&d)
                    .join("Microsoft")
                    .join("WindowsApps")
                    .join(format!("{program}.exe"))
                    .symlink_metadata()
                    .is_ok()
            }))
}

/// The built-in entries on `os` (`std::env::consts::OS`, or `android` in Termux) after the
/// terminal's (`terminals::line`), with the programs `has` finds; labels are i18n keys.
fn defaults(os: &str, has: &dyn Fn(&str) -> bool) -> Vec<UserCommand> {
    let entry =
        |key: &str, label: &str, command: String, wait: bool, when: Option<When>| UserCommand {
            key: key.into(),
            label: label.into(),
            command,
            wait,
            when,
        };
    let mut out = vec![];
    if let Some(c) = sha256(os, has) {
        out.push(entry("h", "usermenu.sha256", c, true, Some(When::File)));
    }
    if has("git") {
        out.push(entry(
            "s",
            "usermenu.git_status",
            "git status".into(),
            true,
            Some(When::Git),
        ));
    }
    out
}

/// The file's SHA-256 with the tool the system has.
fn sha256(os: &str, has: &dyn Fn(&str) -> bool) -> Option<String> {
    let tools: &[(&str, &str)] = match os {
        // Get-FileHash would need PowerShell's quoting inside cmd's; certutil takes cmd's.
        "windows" => &[("certutil", "certutil -hashfile %f SHA256")],
        "macos" => &[("shasum", "shasum -a 256 -- %f")],
        "freebsd" | "openbsd" | "netbsd" => &[
            ("sha256", "sha256 -- %f"),
            ("sha256sum", "sha256sum -- %f"),
            ("cksum", "cksum -a sha256 -- %f"),
        ],
        "illumos" | "solaris" => &[
            ("digest", "digest -v -a sha256 -- %f"),
            ("sha256sum", "sha256sum -- %f"),
        ],
        _ => &[
            ("sha256sum", "sha256sum -- %f"),
            ("shasum", "shasum -a 256 -- %f"),
        ],
    };
    tools
        .iter()
        .find(|(p, _)| has(p))
        .map(|(_, c)| c.to_string())
}

/// Make config.toml ready for a new entry, writing the commented example at its end when it
/// has no `[[user_menu]]` yet, and say where: the file and the line.
pub fn prepare() -> Result<(PathBuf, usize), String> {
    crate::config::prepare_at(is_menu, &example())
}

/// A line that starts the user menu.
fn is_menu(l: &str) -> bool {
    l.starts_with("[[user_menu]]") || l.starts_with("user_menu ") || l.starts_with("user_menu=")
}

/// The built-in entries of this system as `[[user_menu]]` tables, and one more to start from,
/// all commented out.
fn example() -> String {
    #[derive(Serialize)]
    struct Menu {
        user_menu: Vec<UserCommand>,
    }
    let terminal = crate::config::Config::load().ok().and_then(|c| c.terminal).unwrap_or_default();
    let mut user_menu = builtin(&terminal);
    user_menu.push(UserCommand {
        key: "z".into(),
        label: "Zip the marked files".into(),
        command: "zip -r marked.zip %s".into(),
        wait: true,
        when: None,
    });
    let tables = toml::to_string(&Menu { user_menu }).unwrap_or_default();
    let mut out = String::from(
        "# F2, the user menu. Entries of your own replace the built-in ones, so these are them,
# ready to keep: take the # off the lines of an entry to use it, and add yours after them.
# %f is the file under the cursor, %d the folder, %s the marked files, each shell-quoted.
# wait = true shows the output; when = \"file\" or \"git\" offers an entry only on a file or
# in a git repository.\n#\n",
    );
    for l in tables.lines() {
        out += if l.is_empty() { "#" } else { "# " };
        out += l;
        out.push('\n');
    }
    out
}

/// F2's scripts folder: `scripts` next to config.toml.
pub fn scripts_dir() -> Option<PathBuf> {
    Config::path().and_then(|p| Some(p.parent()?.join("scripts")))
}

/// The scripts folder, made when it is not there yet, for F2 or Settings to open.
pub fn scripts_folder() -> Result<PathBuf, String> {
    let dir = scripts_dir().ok_or_else(|| crate::t!("err.no_config_folder"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// The scripts F2 lists after the user menu's entries, by file name.
pub fn scripts() -> Vec<PathBuf> {
    scripts_dir().map(|d| script_files(&d)).unwrap_or_default()
}

/// A script's label in F2: its file name without the extension.
pub fn script_label(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// The scripts in `dir`, by name: the files that can run (executable on Unix; any file on
/// Windows, which decides by the extension), and not hidden ones (`.DS_Store`).
fn script_files(dir: &Path) -> Vec<PathBuf> {
    let runs = |p: &Path| -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        true
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path())
        .filter(|p| {
            p.is_file()
                && !p.file_name().unwrap_or_default().to_string_lossy().starts_with('.')
                && runs(p)
        })
        .collect();
    files.sort();
    files
}

/// The line that runs `script` on the marked files (`selected`), or on `file` when none are
/// marked, each a full path: or why not. Only a file that really is inside the scripts folder
/// runs, so a path from elsewhere, a `..` or a link out of the folder is refused.
pub fn script_line(script: &Path, file: Option<&Path>, selected: &[PathBuf]) -> Result<crate::tools::Line, String> {
    let dir = scripts_dir().ok_or_else(|| crate::t!("err.not_coxswain_script"))?;
    script_line_in(&dir, script, file, selected)
}

fn script_line_in(dir: &Path, script: &Path, file: Option<&Path>, selected: &[PathBuf]) -> Result<crate::tools::Line, String> {
    let allowed = std::fs::canonicalize(dir).ok();
    let real = std::fs::canonicalize(script).map_err(|e| e.to_string())?;
    if !real.is_file() || !allowed.is_some_and(|d| real.starts_with(d)) {
        return Err(crate::t!("err.not_coxswain_script"));
    }
    let args: Vec<&Path> = if selected.is_empty() {
        file.into_iter().collect()
    } else {
        selected.iter().map(PathBuf::as_path).collect()
    };
    let mut line = crate::tools::Line::default();
    let mut words = vec![line.word(&real)];
    words.extend(args.iter().map(|a| line.word(a)));
    line.cmd = words.join(" ");
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every built-in entry, on every system, runs at once (#1816, #1871).
    #[test]
    fn the_built_in_entries_run() {
        for os in ["freebsd", "openbsd", "netbsd", "illumos", "linux", "android", "macos", "windows"] {
            for u in defaults(os, &|_: &str| true) {
                assert!(crate::menu_rule::at_once_on(&u.command, os == "windows"), "{os}: {}", u.command);
                assert!(u.expand(Path::new("/w/d"), Some(Path::new("/w/d/a b")), &[]).is_ok(), "{os}: {}", u.command);
            }
        }
    }

    /// An entry that may run a name stays in the menu, and is asked first, with the command
    /// as it runs (#1871).
    #[cfg(unix)]
    #[test]
    fn an_entry_that_may_run_a_name_is_listed_and_asks() {
        let cfg = Config::parse("[[user_menu]]\nkey = \"p\"\nlabel = \"Run it\"\ncommand = \"xargs vim %f\"\n").unwrap();
        let dir = std::env::temp_dir();
        let list = entries(&cfg, &dir, None);
        let entry = list.iter().find(|u| u.label == "Run it").expect("still listed");
        let line = entry.expand(&dir, Some(&dir.join("x.py")), &[]).unwrap();
        assert!(line.ask);
        assert_eq!(line.shown(), "xargs vim ./x.py");
    }

    #[cfg(unix)]
    #[test]
    fn only_scripts_from_the_folder_run() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = std::env::temp_dir().join(format!("coxswain-scripts-{}", std::process::id()));
        let dir = tmp.join("scripts");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = |p: &Path| {
            std::fs::write(p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let outside = tmp.join("evil");
        exe(&outside);
        exe(&dir.join("b resize"));
        exe(&dir.join("a.sh"));
        std::fs::write(dir.join("README"), "").unwrap();
        exe(&dir.join(".hidden"));
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();

        let names: Vec<String> = script_files(&dir).iter().map(|p| script_label(p)).collect();
        assert_eq!(names, ["a", "b resize", "link"], "executables only, by name; no README or dot-file");

        let marked = [PathBuf::from("/x/it's.txt")];
        let line = script_line_in(&dir, &dir.join("b resize"), Some(Path::new("/x/cursor")), &marked).unwrap();
        let real = std::fs::canonicalize(dir.join("b resize")).unwrap();
        let q = crate::config::quote;
        assert_eq!(line.cmd, format!("{} {}", q(&real.to_string_lossy()), q("/x/it's.txt")), "the marked files, quoted");
        let line = script_line_in(&dir, &dir.join("a.sh"), Some(Path::new("/x/cursor")), &[]).unwrap();
        assert!(line.cmd.ends_with(" /x/cursor"), "nothing marked: the file under the cursor");

        let refused = crate::t!("err.not_coxswain_script");
        assert_eq!(script_line_in(&dir, &outside, None, &[]), Err(refused.clone()), "a file elsewhere");
        assert_eq!(script_line_in(&dir, &dir.join("link"), None, &[]), Err(refused.clone()), "a link out of the folder");
        assert_eq!(script_line_in(&dir, &dir.join("../evil"), None, &[]), Err(refused.clone()), "..");
        assert_eq!(script_line_in(&dir, &dir, None, &[]), Err(refused), "the folder itself");
        assert!(script_line_in(&dir, &dir.join("gone"), None, &[]).is_err());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// A script gets its files byte for byte, and is itself the one picked (#2000).
    // (macOS refuses such a file name.)
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_script_gets_the_very_file() {
        use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
        let tmp = std::env::temp_dir().join(format!("coxswain-script-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dir = tmp.join("scripts");
        std::fs::create_dir_all(&dir).unwrap();
        let bad = std::ffi::OsStr::from_bytes(b"a\xffb");
        let script = |name: &Path, text: &str| {
            std::fs::write(dir.join(name), text).unwrap();
            std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script(bad.as_ref(), "#!/bin/sh\nrm \"$@\"\n");
        script("a\u{fffd}b".as_ref(), "#!/bin/sh\ntouch wrong\n");
        for marked in [vec![], vec![tmp.join(bad)]] {
            std::fs::write(tmp.join(bad), "").unwrap();
            std::fs::write(tmp.join("a\u{fffd}b"), "").unwrap();
            let line = script_line_in(&dir, &dir.join(bad), Some(&tmp.join(bad)), &marked).unwrap();
            assert!(line.command().current_dir(&tmp).status().unwrap().success());
            assert!(!tmp.join(bad).exists() && tmp.join("a\u{fffd}b").exists() && !tmp.join("wrong").exists());
        }
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    fn menu(os: &str, programs: &[&str], _env: &[(&str, &str)]) -> Vec<(String, String)> {
        let has = |p: &str| programs.contains(&p);
        defaults(os, &has)
            .into_iter()
            .map(|u| (u.key, u.command))
            .collect()
    }

    fn command(os: &str, programs: &[&str], env: &[(&str, &str)], key: &str) -> Option<String> {
        menu(os, programs, env)
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, c)| c)
    }

    const X: &[(&str, &str)] = &[("DISPLAY", ":0")];

    #[test]
    fn user_menu_sha256_per_os() {
        assert_eq!(
            command("freebsd", &["sha256", "sha256sum"], &[], "h").as_deref(),
            Some("sha256 -- %f")
        );
        assert_eq!(
            command("linux", &["sha256sum", "shasum"], &[], "h").as_deref(),
            Some("sha256sum -- %f")
        );
        assert_eq!(
            command("linux", &["shasum"], &[], "h").as_deref(),
            Some("shasum -a 256 -- %f")
        );
        assert_eq!(
            command("netbsd", &["cksum"], &[], "h").as_deref(),
            Some("cksum -a sha256 -- %f")
        );
        assert_eq!(
            command("openbsd", &["sha256", "cksum"], &[], "h").as_deref(),
            Some("sha256 -- %f")
        );
        assert_eq!(
            command("macos", &["shasum"], &[], "h").as_deref(),
            Some("shasum -a 256 -- %f")
        );
        assert_eq!(
            command("windows", &["certutil"], &[], "h").as_deref(),
            Some("certutil -hashfile %f SHA256")
        );
        assert_eq!(
            command("illumos", &["digest"], &[], "h").as_deref(),
            Some("digest -v -a sha256 -- %f")
        );
        assert_eq!(command("linux", &[], &[], "h"), None, "no tool: hidden");
    }

    #[test]
    fn user_menu_git_status_needs_git() {
        assert_eq!(
            command("linux", &["git"], &[], "s").as_deref(),
            Some("git status")
        );
        assert_eq!(command("linux", &[], &[], "s"), None);
        let keys: Vec<String> = menu("linux", &["git", "sha256sum", "xterm"], X)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert_eq!(keys, ["h", "s"], "the terminal's comes first, from terminals::line");
    }

    /// The defaults of the system the tests run on (CI runs them on each one), where its tool
    /// is on PATH: a build sandbox (Nix) may have none.
    #[test]
    fn user_menu_defaults_here() {
        let here: Vec<(String, String)> =
            builtin("").into_iter().map(|u| (u.key, u.command)).collect();
        let h = here.iter().find(|(k, _)| k == "h").map(|(_, c)| c.as_str());
        let want = match std::env::consts::OS {
            "windows" => Some(("certutil", "certutil -hashfile %f SHA256")),
            "macos" => Some(("shasum", "shasum -a 256 -- %f")),
            "freebsd" | "openbsd" => Some(("sha256", "sha256 -- %f")),
            "linux" if !crate::termux::active() => Some(("sha256sum", "sha256sum -- %f")),
            _ => None,
        };
        if let Some((tool, command)) = want.filter(|(tool, _)| installed(tool)) {
            assert_eq!(h, Some(command), "{tool}");
        }
        if cfg!(target_os = "macos") {
            assert!(here.iter().any(|(_, c)| c == "open -a Terminal %d"));
        }
    }

    #[test]
    fn user_menu_fits_where_it_is_offered() {
        let root = std::env::temp_dir().join(format!("coxswain-user-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = &root;
        let file = dir.join("a.txt");
        std::fs::write(&file, "a").unwrap();
        assert!(fits(Some(When::File), dir, Some(&file)));
        assert!(
            !fits(Some(When::File), dir, Some(dir)),
            "a folder is not a file"
        );
        assert!(!fits(Some(When::File), dir, None));
        let sub = dir.join("src");
        std::fs::create_dir(&sub).unwrap();
        assert!(!fits(Some(When::Git), &sub, None));
        std::fs::create_dir(dir.join(".git")).unwrap();
        assert!(
            fits(Some(When::Git), &sub, None),
            "anywhere inside the repository"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn user_menu_own_entries_replace_the_builtin_ones() {
        let cfg =
            Config::parse("[[user_menu]]\nkey = \"x\"\nlabel = \"X\"\ncommand = \"x\"\n").unwrap();
        let got = entries(&cfg, Path::new("/"), None);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].key, "x");
        let none = Config::parse("user_menu = []\n").unwrap();
        assert!(
            entries(&none, Path::new("/"), None).is_empty(),
            "an empty list of one's own stays empty"
        );
        assert!(Config::parse("").unwrap().user_menu.is_none());
        let on_file = Config::parse(
            "[[user_menu]]\nkey = \"x\"\nlabel = \"X\"\ncommand = \"x\"\nwhen = \"file\"\n",
        )
        .unwrap();
        assert!(entries(&on_file, Path::new("/"), None).is_empty());
    }

    #[test]
    fn user_menu_example_is_added_once_and_keeps_the_rest() {
        let ex = "# [[user_menu]]\n# key = \"z\"\n";
        let text = "# my comment\ntheme = \"nc\" # mine\n";
        let (line, new) = crate::config::at_line(text, is_menu, ex);
        let new = new.unwrap();
        assert!(new.starts_with(text), "the user's text is kept as it is");
        assert_eq!(new.lines().nth(line - 1), Some("# [[user_menu]]"));
        assert_eq!(
            crate::config::at_line(&new, is_menu, ex),
            (line, None),
            "not added twice"
        );
        assert_eq!(
            crate::config::at_line("", is_menu, ex),
            (1, Some(ex.to_string()))
        );
        assert_eq!(crate::config::at_line("a = 1", is_menu, ex).0, 3);
        assert_eq!(
            crate::config::at_line("x = 1\n[[user_menu]]\nkey = \"y\"\n", is_menu, ex),
            (2, None)
        );
        assert_eq!(
            crate::config::at_line("user_menu = []\n", is_menu, ex),
            (1, None)
        );
    }

    #[test]
    fn user_menu_example_parses_once_uncommented() {
        let ex = example();
        assert!(ex.lines().all(|l| l.starts_with('#')));
        let body = &ex[ex.find("# [[user_menu]]").unwrap()..];
        let open: String = body
            .lines()
            .map(|l| l.trim_start_matches('#').trim_start())
            .collect::<Vec<_>>()
            .join("\n");
        let cfg = Config::parse(&open).unwrap();
        assert_eq!(cfg.user_menu.unwrap().last().unwrap().key, "z");
    }
}
