//! Git status via `git status --porcelain=v2`, the stable machine format.

use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::config::Glyphs;

/// git in `dir`, kept from running what a repository's own config names, since a folder may be
/// a repository someone else made (a download, an unpacked archive): no file system monitor, no
/// signature checker, no fetch of missing objects (and so no ssh command), and none of its
/// filter drivers, which `status` and `diff` would run on every file they look at, and no hooks
/// (a switch of branches would run its post-checkout). No locks taken. Config from the system
/// and the user (git-lfs, say) still holds.
pub fn command(dir: &Path) -> Command {
    let keys = repo_filters(dir);
    let mut c = command_with(dir, keys.as_deref().unwrap_or_default());
    if keys.is_none() {
        no_repository(&mut c);
    }
    c
}

/// `c` given no repository at all, so it fails at once: for a repository git cannot be run in
/// safely (`readable`), or whose own filters could not be found out (`repo_filters`).
pub(crate) fn no_repository(c: &mut Command) {
    c.env("GIT_DIR", if cfg!(windows) { "NUL" } else { "/dev/null" });
}

/// The longest a git Coxswain starts on its own (the status, the filter check, the config view,
/// the preview's diff) may run before it is ended: a repository from elsewhere can name more
/// files than `readable` looks at (a FIFO as a ref or a pack index), and no thread may wait on
/// one for ever. A huge repository's status takes seconds, not minutes.
pub const LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// What `c` printed, ended past `LIMIT` (and then `None`, as when git could not start).
pub fn output(c: Command) -> Option<std::process::Output> {
    output_within(c, LIMIT).ok()
}

/// What `c` printed, ended past `limit` (a `TimedOut` error then), with no input.
pub(crate) fn output_within(c: Command, limit: std::time::Duration) -> std::io::Result<std::process::Output> {
    // A git ended here is not the file this thread reads taking too long (`took_too_long`).
    let before = crate::tools::took_too_long();
    let out = crate::tools::capture(c, limit, u64::MAX);
    // What this git noted is cleared; what was noted before it stays.
    let _ = crate::tools::took_too_long();
    if before {
        crate::tools::note_too_long();
    }
    out
}

/// `command` with `keys` (`repo_filters`) for the repository's filter drivers, worked out once
/// for several commands, or none for one that runs no filter (`rev-parse`, `ls-tree`).
pub(crate) fn command_with(dir: &Path, keys: &[(String, &str)]) -> Command {
    let mut c = crate::tools::command("git");
    if !readable(dir) {
        // git fails at once instead of waiting on what it would open.
        no_repository(&mut c);
    }
    let no_hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    c.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "log.showSignature=false",
        "-c",
        "protocol.allow=never",
        "-c",
        no_hooks,
        "-C",
    ])
    .arg(dir)
    .env("GIT_OPTIONAL_LOCKS", "0")
    .env("GIT_NO_LAZY_FETCH", "1")
    // No transport at all, whatever the repository's own `protocol.*` says: these commands
    // only read here (Fetch and Pull, `remote`, allow the named ones).
    .env("GIT_ALLOW_PROTOCOL", "")
    .stdin(Stdio::null());
    // As environment, not `-c`: a driver's name may hold `=`, which `-c` would split at.
    c.env("GIT_CONFIG_COUNT", keys.len().to_string());
    for (i, (key, value)) in keys.iter().enumerate() {
        c.env(format!("GIT_CONFIG_KEY_{i}"), key)
            .env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    c
}

/// Settings that turn off every filter driver the repository at `dir` defines itself; `None`
/// when they cannot be found out (git ended past its limit, or the repository is not
/// `readable`), and then no git may run there, since one could run the repository's filters.
pub(crate) fn repo_filters(dir: &Path) -> Option<Vec<(String, &'static str)>> {
    repo_filters_in(dir, None)
}

/// `repo_filters` for a command that runs with `store` as its `GIT_DIR` and `GIT_WORK_TREE`
/// (`vcs::store_env`, a Jujutsu repository's git store): its filters are asked for the same
/// way. `None` when the store is not `readable` either.
pub(crate) fn repo_filters_in(dir: &Path, store: Option<&(PathBuf, PathBuf)>) -> Option<Vec<(String, &'static str)>> {
    if !readable(dir) || store.is_some_and(|(git_dir, _)| !readable(git_dir)) {
        return None;
    }
    let mut c = crate::tools::command("git");
    c.arg("-C")
        .arg(dir)
        .args([
            "config",
            "--show-scope",
            "--name-only",
            "--get-regexp",
            r"^filter\.",
        ])
        .env("GIT_CONFIG_COUNT", "0");
    if let Some((git_dir, work_tree)) = store {
        c.env("GIT_DIR", git_dir).env("GIT_WORK_TREE", work_tree);
    }
    let out = output(c)?;
    let mut drivers: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (scope, key) = l.split_once('\t')?;
            let driver = key.strip_prefix("filter.")?.rsplit_once('.')?.0;
            (!matches!(scope, "system" | "global" | "command")).then(|| driver.to_string())
        })
        .collect();
    drivers.sort();
    drivers.dedup();
    Some(
        drivers
            .iter()
            .flat_map(|d| {
                [
                    ("clean", ""),
                    ("smudge", ""),
                    ("process", ""),
                    ("required", "false"),
                ]
                .map(|(k, v)| (format!("filter.{d}.{k}"), v))
            })
            .collect(),
    )
}

/// Whether git can work in the repository `dir` is in without waiting forever. git opens what
/// the repository names, its config and every `[include]` in it, `HEAD`, the index, the
/// excludes, and a FIFO or a terminal (`/dev/tty`) there holds it until someone writes: a
/// folder unpacked from an archive can hold one. Each is looked at with a `stat`, which never
/// waits, and opened here only when it is a plain file. True outside a repository.
pub(crate) fn readable(dir: &Path) -> bool {
    for a in dir.ancestors() {
        let dot = a.join(".git");
        let (top, git_dir) = match std::fs::metadata(&dot) {
            Ok(m) if m.is_dir() => (Some(a), dot),
            Ok(m) if m.is_file() => match read_plain(&dot) {
                Ok(t) => match t.trim().strip_prefix("gitdir:") {
                    Some(g) => (Some(a), a.join(g.trim())),
                    None => return true,
                },
                Err(e) => return !too_large(&e),
            },
            Ok(_) => return false,
            // A bare repository, as git finds one.
            Err(_) if has_head(a) && a.join("objects").is_dir() && a.join("refs").is_dir() => {
                (None, a.to_path_buf())
            }
            Err(_) => continue,
        };
        if waits(&git_dir.join("commondir")) {
            return false;
        }
        let common = match read_plain(&git_dir.join("commondir")) {
            Ok(c) => git_dir.join(c.trim()),
            Err(e) if too_large(&e) => return false,
            Err(_) => git_dir.clone(),
        };
        let base = top.unwrap_or(&git_dir);
        return ![
            git_dir.join("HEAD"),
            git_dir.join("index"),
            common.join("info/exclude"),
            base.join(".gitignore"),
        ]
        .iter()
        .any(|f| waits(f))
            && config_readable(&common.join("config"), base, 0)
            && config_readable(&git_dir.join("config.worktree"), base, 0);
    }
    true
}

/// A bare repository's `HEAD`: a file, or, as jj makes it, a symlink to `refs/…` (git takes one
/// by its target alone, so it dangles while the branch has no commit). A link to anywhere else
/// that does not exist is no `HEAD`. A link that reaches something (`refs/../../x` too) is
/// only ever looked at with a `stat` (`waits`), never opened.
fn has_head(dir: &Path) -> bool {
    let head = dir.join("HEAD");
    head.exists() || std::fs::read_link(&head).is_ok_and(|t| t.as_os_str().as_encoded_bytes().starts_with(b"refs/"))
}

/// There, and neither a file nor a folder (which git refuses at once): a FIFO, a device. On
/// Windows also a path whose last part names a device (`CON`, `com1.txt`), which opens the
/// device wherever it stands.
fn waits(p: &Path) -> bool {
    (cfg!(windows) && names_device(p)) || std::fs::metadata(p).is_ok_and(|m| !m.is_file() && !m.is_dir())
}

/// Whether Windows takes `p`'s last part for a device: `CON`, `PRN`, `AUX`, `NUL`, `COM0`-`COM9`,
/// `LPT0`-`LPT9` (also with ¹ ² ³), `CONIN$`, `CONOUT$`, in any case, whatever follows a dot or a
/// colon, and with trailing spaces or dots.
fn names_device(p: &Path) -> bool {
    let Some(name) = p.file_name() else { return false };
    let name = name.to_string_lossy();
    let name = name.trim_end_matches([' ', '.']);
    let stem = name.split(['.', ':']).next().unwrap_or("").trim_end_matches(' ').to_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        s => {
            let mut c = s.chars();
            let head: String = c.by_ref().take(3).collect();
            let rest: Vec<char> = c.collect();
            (head == "COM" || head == "LPT")
                && rest.len() == 1
                && (rest[0].is_ascii_digit() || matches!(rest[0], '¹' | '²' | '³'))
        }
    }
}

/// The most a small file of the repository (`.git`, `commondir`, a config) is read to.
const MOST_PLAIN: u64 = 1 << 20;

/// A small file of the repository, read only when it is a plain file of at most `MOST_PLAIN`.
/// One larger is `InvalidData` (`too_large`): what it names is not known, so git is not run.
fn read_plain(p: &Path) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&crate::fs::read_small_bytes(p, MOST_PLAIN)?).into_owned())
}

/// `read_plain` refused the file for its size (`fs::read_capped`).
fn too_large(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::InvalidData
}

/// A config file of the repository and every file it includes (as deep as git goes) or names
/// as its excludes or attributes: none waits. `top`: where git works, which a relative
/// excludes file is from.
fn config_readable(file: &Path, top: &Path, depth: u32) -> bool {
    if waits(file) {
        return false;
    }
    let text = match read_plain(file) {
        Ok(text) => text,
        // Too large to look through for an include: it may name a FIFO.
        Err(e) => return !too_large(&e),
    };
    // Section and key names are plain words in the file (no escapes, no line joins there), so
    // a file without these words names none: git is asked only about the others.
    let low = text.to_ascii_lowercase();
    if depth > 10 || !["include", "excludesfile", "attributesfile"].iter().any(|w| low.contains(w)) {
        return true;
    }
    // git reads the file itself (its quoting and `~`), without its includes. Started where no
    // repository is, so git opens nothing else on the way.
    let tmp = std::env::temp_dir();
    let mut c = crate::tools::command("git");
    c.args(["config", "--no-includes", "--null", "--type=path", "--file"])
        .arg(file)
        .args([
            "--get-regexp",
            r"^(include|includeif\..*)\.path$|^core\.(excludesfile|attributesfile)$",
        ])
        .current_dir(&tmp)
        .env("GIT_CEILING_DIRECTORIES", &tmp)
        .env("GIT_CONFIG_COUNT", "0");
    let Some(out) = output(c) else { return false };
    // 1 is no match. Anything else (a bad line, a `~user` that is no one) printed nothing, while
    // git itself still reads the includes above that line.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return false;
    }
    String::from_utf8_lossy(&out.stdout).split('\0').all(|kv| {
        let Some((key, value)) = kv.split_once('\n') else {
            return true;
        };
        let include = key.starts_with("include");
        let from = if include { file.parent().unwrap_or(top) } else { top };
        let p = from.join(value);
        !waits(&p) && (!include || config_readable(&p, top, depth + 1))
    })
}

/// Ordered by how loudly it should show; a directory takes the loudest of its contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Ignored,
    Untracked,
    Added,
    Renamed,
    Deleted,
    Modified,
    Conflict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FileStatus {
    pub kind: Kind,
    /// The change is in the index (at least partly).
    pub staged: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Summary {
    pub branch: String,
    /// Short commit id when HEAD is detached.
    pub detached: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub staged: u32,
    pub modified: u32,
    pub deleted: u32,
    pub untracked: u32,
    pub conflicts: u32,
    pub stash: u32,
    /// The folder name of a linked worktree (none in the main one).
    pub worktree: Option<String>,
    /// What is under way, from git's state files: `merge`, `rebase`, `cherry_pick`, `revert`
    /// or `bisect`; in Jujutsu, `conflict` when the working-copy commit has conflicts.
    pub operation: Option<&'static str>,
    /// What keeps the repository (`vcs::Vcs::name`): `git`, `jj`.
    pub system: &'static str,
    /// Jujutsu's change id of the working-copy commit.
    pub change: Option<String>,
}

/// What `git_dir` says is under way, by the files git keeps while it is.
pub fn operation(git_dir: &Path) -> Option<&'static str> {
    let has = |f: &str| git_dir.join(f).exists();
    // `git am` keeps its state where a rebase does: not a rebase.
    if has("rebase-merge") || (has("rebase-apply") && !has("rebase-apply/applying")) {
        return Some("rebase");
    }
    [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry_pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ]
    .into_iter()
    .find(|(f, _)| has(f))
    .map(|(_, op)| op)
}

/// `git status` runs by repository root.
static STATUS: Shared<Option<std::sync::Arc<Vec<u8>>>> = Shared::new();

/// One run at a time per key, shared: a caller that comes while one runs waits, then takes the
/// next run, which every caller that came in the meantime shares. Never the run that was under
/// way when it came, as that may have started before the change it asks about.
pub(crate) struct Shared<T> {
    runs: std::sync::Mutex<std::collections::BTreeMap<PathBuf, Flight<T>>>,
    done: std::sync::Condvar,
}

struct Flight<T> {
    started: u64,
    finished: u64,
    out: Option<T>,
}

impl<T: Clone> Shared<T> {
    pub(crate) const fn new() -> Self {
        Shared {
            runs: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            done: std::sync::Condvar::new(),
        }
    }

    pub(crate) fn run(&self, key: &Path, f: impl FnOnce() -> T) -> T {
        let lock = || self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let mut runs = lock();
        let flight = runs.entry(key.to_path_buf()).or_insert(Flight {
            started: 0,
            finished: 0,
            out: None,
        });
        let want = flight.started + 1;
        loop {
            let flight = runs.get_mut(key).expect("kept");
            if flight.finished >= want {
                return flight.out.clone().expect("a finished run has its result");
            }
            // None running: the one before has finished, and this caller runs the next.
            if flight.started == flight.finished {
                flight.started = want;
                break;
            }
            runs = self.done.wait(runs).unwrap_or_else(|e| e.into_inner());
        }
        drop(runs);
        let out = f();
        let mut runs = lock();
        let flight = runs.get_mut(key).expect("kept");
        flight.finished = want;
        flight.out = Some(out.clone());
        drop(runs);
        self.done.notify_all();
        out
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub root: PathBuf,
    /// The repository's git folder (a linked worktree's own) and the common one, where git
    /// keeps `FETCH_HEAD`.
    #[serde(skip)]
    pub git_dirs: [PathBuf; 2],
    pub summary: Summary,
    /// Absolute path -> status, for files and (aggregated) their parent directories.
    pub files: HashMap<PathBuf, FileStatus>,
}

impl Status {
    /// The status of the repository `dir` is in, from what keeps it (`vcs::of`). `None` when
    /// `dir` is in none, its program is missing, or in a repository only in the cloud, which
    /// git would download.
    pub fn read(dir: &Path) -> Option<Status> {
        if crate::cloud::git_kept_out(dir) {
            return None;
        }
        crate::vcs::of(dir).status(dir)
    }

    /// Run git in `dir`. `None` when `dir` is not inside a work tree or git is missing.
    pub(crate) fn read_git(dir: &Path) -> Option<Status> {
        let git = |mut c: Command, args: &[&str]| {
            c.args(args);
            output(c).filter(|o| o.status.success()).map(|o| o.stdout)
        };
        // rev-parse runs no filter driver: a folder outside a repository costs one git.
        let dirs = git(
            command_with(dir, &[]),
            &[
                "rev-parse",
                "--show-toplevel",
                "--absolute-git-dir",
                "--git-common-dir",
            ],
        )?;
        let dirs = String::from_utf8_lossy(&dirs);
        let mut dirs = dirs.lines().map(PathBuf::from);
        let (root, git_dir, common) = (dirs.next()?, dirs.next()?, dir.join(dirs.next()?));
        // The whole work tree: panes and tabs in one repository that ask at once share a run.
        let out = STATUS.run(&root, || {
            git(
                command(dir),
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--show-stash",
                    "-z",
                    "-unormal",
                    "--ignored=matching",
                    "--ignore-submodules=dirty",
                ],
            )
            .map(std::sync::Arc::new)
        })?;
        let mut st = Status::parse(&root, &String::from_utf8_lossy(&out));
        // A linked worktree's git folder is its own, under the common one's `worktrees`.
        let same = |a: &Path, b: &Path| a.canonicalize().ok() == b.canonicalize().ok();
        if !same(&git_dir, &common) {
            st.summary.worktree = root.file_name().map(|n| n.to_string_lossy().into_owned());
        }
        st.summary.operation = operation(&git_dir);
        st.summary.system = "git";
        st.git_dirs = [git_dir, common];
        Some(st)
    }

    pub fn parse(root: &Path, out: &str) -> Status {
        let mut st = Status {
            root: root.to_path_buf(),
            ..Default::default()
        };
        let s = &mut st.summary;
        let mut records = out.split('\0');
        while let Some(rec) = records.next() {
            let mut f = rec.splitn(2, ' ');
            let (tag, rest) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
            let (xy, path) = match tag {
                "#" => {
                    let (k, v) = rest.split_once(' ').unwrap_or((rest, ""));
                    match k {
                        "branch.head" => s.branch = v.into(),
                        "branch.oid" => s.detached = Some(v.chars().take(7).collect()),
                        "branch.upstream" => s.upstream = Some(v.into()),
                        "branch.ab" => {
                            let mut ab = v.split(' ').map(|n| n[1..].parse().unwrap_or(0));
                            (s.ahead, s.behind) = (ab.next().unwrap_or(0), ab.next().unwrap_or(0));
                        }
                        "stash" => s.stash = v.parse().unwrap_or(0),
                        _ => {}
                    }
                    continue;
                }
                // Ordinary: XY sub mH mI mW hH hI path
                "1" => (&rest[..2], rest.splitn(8, ' ').nth(7)),
                // Renamed: ... Xscore path, then the original path as its own record.
                "2" => {
                    records.next();
                    (&rest[..2], rest.splitn(9, ' ').nth(8))
                }
                // Unmerged: XY sub m1 m2 m3 mW h1 h2 h3 path
                "u" => ("UU", rest.splitn(10, ' ').nth(9)),
                "?" => ("??", Some(rest)),
                "!" => ("!!", Some(rest)),
                _ => continue,
            };
            let Some(path) = path else { continue };
            let (x, y) = (xy.as_bytes()[0], xy.as_bytes()[1]);
            let kind = match (tag, x, y) {
                ("u", ..) => Kind::Conflict,
                ("?", ..) => Kind::Untracked,
                ("!", ..) => Kind::Ignored,
                (_, _, b'D') | (_, b'D', b'.') => Kind::Deleted,
                (_, _, b'M' | b'T') => Kind::Modified,
                // `.A`: added with `git add -N` (as Jujutsu's new files are, next to git).
                (_, b'A', _) | (_, _, b'A') => Kind::Added,
                (_, b'R' | b'C', _) => Kind::Renamed,
                _ => Kind::Modified,
            };
            let staged = matches!(tag, "1" | "2") && x != b'.';
            match kind {
                Kind::Conflict => s.conflicts += 1,
                Kind::Untracked => s.untracked += 1,
                Kind::Ignored => {}
                _ => {
                    s.staged += (staged || y == b'A') as u32;
                    s.modified += (y == b'M' || y == b'T') as u32;
                    s.deleted += (y == b'D') as u32;
                }
            }
            // Untracked/ignored directories are reported as "dir/".
            let abs = root.join(path.trim_end_matches('/'));
            st.files.insert(abs.clone(), FileStatus { kind, staged });
            if kind != Kind::Ignored {
                for dir in abs
                    .ancestors()
                    .skip(1)
                    .take_while(|d| d.starts_with(root) && *d != root)
                {
                    let e = st
                        .files
                        .entry(dir.to_path_buf())
                        .or_insert(FileStatus { kind, staged });
                    e.kind = e.kind.max(kind);
                    e.staged |= staged;
                }
            }
        }
        st
    }

    /// Status of a path, inheriting from an untracked or ignored ancestor directory.
    pub fn get(&self, path: &Path) -> Option<FileStatus> {
        if let Some(s) = self.files.get(path) {
            return Some(*s);
        }
        path.ancestors()
            .skip(1)
            .take_while(|d| d.starts_with(&self.root))
            .find_map(|d| {
                self.files
                    .get(d)
                    .filter(|s| matches!(s.kind, Kind::Untracked | Kind::Ignored))
            })
            .copied()
    }

    /// One-line, oh-my-posh style: ` main ↑1 ↓2  3  1 ?4`.
    pub fn prompt(&self, g: &Glyphs) -> String {
        let s = &self.summary;
        let head = match (&s.detached, s.branch.as_str(), &s.change) {
            (Some(oid), "(detached)", _) => crate::t!("git.detached", "commit" => oid),
            (_, "", Some(change)) => change.clone(),
            (_, b, Some(change)) => format!("{change} {b}"),
            _ => s.branch.clone(),
        };
        // Another system than git: its name, in place of `git` in the glyph, or after it.
        let glyph = match s.system {
            "" | "git" => g.branch.clone(),
            sys if g.branch.contains("git") => g.branch.replace("git", sys),
            sys => format!("{} {sys}", g.branch),
        };
        let mut out = format!("{glyph} {head}");
        for (n, glyph) in [
            (s.ahead, &g.ahead),
            (s.behind, &g.behind),
            (s.staged, &g.staged),
            (s.modified, &g.modified),
            (s.deleted, &g.deleted),
            (s.untracked, &g.untracked),
            (s.conflicts, &g.conflict),
            (s.stash, &g.stash),
        ] {
            if n > 0 {
                out += &format!(" {glyph}{n}");
            }
        }
        if s.staged + s.modified + s.deleted + s.untracked + s.conflicts == 0 {
            out += &format!(" {}", g.clean);
        }
        if let Some(w) = &s.worktree {
            out += &format!(" · {}", crate::t!("git.worktree", "name" => w));
        }
        if let Some(op) = s.operation {
            out += &format!(" · {}", crate::t!(&format!("git.op_{op}")));
        }
        out
    }
}

/// What the git line's tooltip tells beyond the line, read only when asked (a hover, the
/// cursor on it): never per listing, and never fetched.
#[derive(Clone, Debug)]
pub struct Facts {
    pub prompt: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The URL of the branch's remote (or `origin`), without credentials.
    pub remote: Option<String>,
    /// When the repository was last fetched: `FETCH_HEAD`'s time.
    pub fetched: Option<u64>,
    /// Whether the system keeps an upstream and fetches (git, Jujutsu): else only the line.
    pub tracks: bool,
}

impl Status {
    /// The facts of this repository: one `git ls-remote --get-url` (which only reads the config,
    /// never the network) and a look at `FETCH_HEAD`.
    pub fn facts(&self, g: &Glyphs) -> Facts {
        let mut c = command_with(&self.root, &[]);
        crate::vcs::use_store(&mut c, &self.root);
        c.args(["ls-remote", "--get-url"]);
        let remote = output(c)
            .filter(|o| o.status.success())
            .map(|o| without_credentials(String::from_utf8_lossy(&o.stdout).trim()))
            .filter(|u| !u.is_empty());
        let fetched = self
            .git_dirs
            .iter()
            .filter_map(|d| {
                crate::fs::secs(d.join("FETCH_HEAD").metadata().and_then(|m| m.modified()))
            })
            .max();
        let s = &self.summary;
        Facts {
            prompt: self.prompt(g),
            upstream: s.upstream.clone(),
            ahead: s.ahead,
            behind: s.behind,
            remote,
            fetched,
            tracks: matches!(s.system, "" | "git" | "jj"),
        }
    }
}

/// The facts of the repository whose own folder `dir` is (one look for `.git` before any git
/// runs, as most folders are none).
pub fn facts(dir: &Path, g: &Glyphs) -> Option<Facts> {
    if !dir.join(".git").exists() && !dir.join(".jj").is_dir() {
        return None;
    }
    Some(Status::read(dir)?.facts(g))
}

impl Facts {
    /// One fact a line: the git line, the upstream with ahead and behind, the last fetch, the
    /// remote (the longest, so last). The terminal app joins them with ` · `.
    pub fn lines(&self) -> Vec<String> {
        if !self.tracks {
            return vec![self.prompt.clone()];
        }
        let upstream = match &self.upstream {
            Some(u) => crate::t!(
                "git.facts_upstream",
                "upstream" => u,
                "ahead" => crate::i18n::digits(self.ahead.to_string()),
                "behind" => crate::i18n::digits(self.behind.to_string())
            ),
            None => crate::t!("git.facts_no_upstream"),
        };
        let fetched = match self.fetched {
            Some(t) => crate::t!("git.facts_fetched", "time" => crate::i18n::date_time(t)),
            None => crate::t!("git.facts_never_fetched"),
        };
        let mut v = vec![self.prompt.clone(), upstream, fetched];
        if let Some(r) = &self.remote {
            v.push(crate::t!("git.facts_remote", "url" => r));
        }
        v
    }
}

/// `url` without the user and password a remote's URL may carry (`https://token@host/…`). The
/// user of an scp-like address (`git@host:repo`) is no secret and stays.
pub fn without_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    // The user and password go first (a password may hold `#` or `?`), then the query and
    // fragment, which may carry a token (`?access_token=…`).
    let host_end = rest.find('/').unwrap_or(rest.len());
    let rest = &rest[rest[..host_end].rfind('@').map_or(0, |at| at + 1)..];
    format!(
        "{scheme}://{}",
        &rest[..rest.find(['?', '#']).unwrap_or(rest.len())]
    )
}

impl Kind {
    pub fn glyph(self, g: &Glyphs) -> &str {
        match self {
            Kind::Ignored => &g.ignored,
            Kind::Untracked => &g.untracked,
            Kind::Added => &g.staged,
            Kind::Renamed => &g.renamed,
            Kind::Deleted => &g.deleted,
            Kind::Modified => &g.modified,
            Kind::Conflict => &g.conflict,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Callers that come while a run is under way share the one run after it; none takes the
    /// run that had started before it came.
    #[test]
    fn git_runs_at_once_are_shared() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        use std::time::Duration;
        static RUNS: Shared<u32> = Shared::new();
        static COUNT: AtomicU32 = AtomicU32::new(0);
        static STARTED: AtomicU32 = AtomicU32::new(0);
        static ARRIVED: AtomicU32 = AtomicU32::new(0);
        // The first run waits until it is let go, so a slow machine cannot end it before the
        // three later callers have come.
        static GO: AtomicBool = AtomicBool::new(false);
        let key = Path::new("/repo");
        let slow = || {
            STARTED.fetch_add(1, Ordering::SeqCst);
            while !GO.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            COUNT.fetch_add(1, Ordering::SeqCst) + 1
        };
        let until = |n: &AtomicU32, want: u32| {
            while n.load(Ordering::SeqCst) < want {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        std::thread::scope(|s| {
            let first = s.spawn(|| RUNS.run(key, slow));
            until(&STARTED, 1);
            let later: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| {
                        ARRIVED.fetch_add(1, Ordering::SeqCst);
                        RUNS.run(key, slow)
                    })
                })
                .collect();
            until(&ARRIVED, 3);
            // From counting in to waiting in `run` is a few instructions.
            std::thread::sleep(Duration::from_millis(300));
            GO.store(true, Ordering::SeqCst);
            assert_eq!(first.join().unwrap(), 1);
            for l in later {
                assert_eq!(l.join().unwrap(), 2);
            }
        });
        assert_eq!(COUNT.load(Ordering::SeqCst), 2);
        // Another key runs on its own.
        assert_eq!(RUNS.run(Path::new("/other"), || 7), 7);
    }

    /// A repository someone else made names a filter to run on every file `status` looks at:
    /// it never runs, and the status is still read.
    #[cfg(unix)]
    #[test]
    fn git_status_never_runs_the_repository_filters() {
        let Some(d) = crate::history::tests::repo("filter") else {
            return;
        };
        std::fs::write(d.join("a.txt"), "a\n").unwrap();
        std::fs::write(d.join(".gitattributes"), "* filter=ev\n").unwrap();
        crate::history::tests::add(&d);
        crate::history::tests::commit_as(&d, "Ada", 1_700_000_000, "one");
        let mark = d.join("ran");
        let run = format!("sh -c 'touch {}; cat'", mark.display());
        std::fs::write(d.join(".git/config"), format!("[filter \"ev\"]\n\tclean = {run}\n\tsmudge = {run}\n\trequired = true\n[core]\n\tfsmonitor = {run}\n")).unwrap();
        // Touched after the index was written: status must look at the file again.
        std::fs::write(d.join("a.txt"), "b\n").unwrap();
        let st = Status::read(&d).expect("status");
        assert!(!mark.exists(), "the repository's filter ran");
        assert_eq!(
            st.files.get(&st.root.join("a.txt")).map(|f| f.kind),
            Some(Kind::Modified)
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn windows_device_names_are_known() {
        for d in ["CON", "con", "Nul.txt", "aux.tar.gz", "COM1", "lpt9", "COM\u{b9}", "conin$", "PRN ", "NUL.", "CON:x", "a/b/LPT3.log"] {
            assert!(names_device(Path::new(d)), "{d}");
        }
        for d in ["CONS", "COM", "COM10", "lpt", "xcon", "con_x", "a/CON/b", ".gitconfig", ""] {
            assert!(!names_device(Path::new(d)), "{d}");
        }
    }

    /// A config past `MOST_PLAIN` cannot be looked through for an include that waits: git is
    /// not run there. One of `MOST_PLAIN` bytes is read.
    #[test]
    fn a_config_too_large_to_look_through_is_refused() {
        let Some(d) = crate::history::tests::repo("large-config") else {
            return;
        };
        let config = d.join(".git/config");
        let plain = std::fs::read_to_string(&config).unwrap();
        let padded = |len: u64| {
            let mut t = format!("{plain}#");
            t.push_str(&"x".repeat(len as usize - t.len() - 1));
            t.push('\n');
            std::fs::write(&config, t).unwrap();
        };
        padded(MOST_PLAIN + 1);
        assert!(!readable(&d), "a config of MOST_PLAIN + 1 bytes");
        padded(MOST_PLAIN);
        assert!(readable(&d), "a config of MOST_PLAIN bytes");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// On Windows a config that includes `CON` (the console) would wait for typing: refused.
    #[cfg(windows)]
    #[test]
    fn an_include_of_a_device_is_refused() {
        let Some(d) = crate::history::tests::repo("device") else {
            return;
        };
        let config = d.join(".git/config");
        let plain = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{plain}[include]\n\tpath = ../CON\n")).unwrap();
        assert!(!readable(&d), "an include of CON");
        std::fs::write(&config, format!("{plain}[core]\n\texcludesFile = com1.txt\n")).unwrap();
        assert!(!readable(&d), "excludes that are COM1");
        std::fs::write(&config, &plain).unwrap();
        assert!(readable(&d));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A repository whose config includes a FIFO (here through a plain included file), or whose
    /// excludes are one, would hold git until someone writes to it: git is never run there, and
    /// the status of a repository with a plain include is still read.
    #[cfg(unix)]
    #[test]
    fn a_fifo_the_repository_names_is_never_opened() {
        let Some(d) = crate::history::tests::repo("fifo") else {
            return;
        };
        let fifo = |p: &Path| {
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: a NUL-terminated path.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        };
        let config = d.join(".git/config");
        let plain = std::fs::read_to_string(&config).unwrap();
        // In a thread: were the FIFO opened, the test would wait for ever, not fail.
        let status = |d: &Path| {
            let d = d.to_path_buf();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || tx.send(Status::read(&d).is_some()).unwrap());
            rx.recv_timeout(crate::test_limit(std::time::Duration::from_secs(20)))
                .expect("git waited on the FIFO")
        };
        std::fs::write(d.join("inc"), "[user]\n\tname = x\n").unwrap();
        std::fs::write(&config, format!("{plain}[include]\n\tpath = ../inc\n")).unwrap();
        assert!(readable(&d) && status(&d), "a plain include");

        fifo(&d.join(".git/pipe"));
        std::fs::write(d.join("inc"), "[INCLUDE]\n\tpath = \".git/pipe\"\n").unwrap();
        assert!(!readable(&d.join("sub")) && !status(&d), "an included include of a FIFO");
        assert!(repo_filters(&d).is_none());
        assert!(crate::git_config::read(&d).is_err());
        // A bad line after the include: git has read the include before it gets there.
        std::fs::write(d.join("inc"), "[include]\n\tpath = .git/pipe\n[bad").unwrap();
        assert!(!readable(&d), "an include before a bad line");

        std::fs::write(&config, format!("{plain}[core]\n\texcludesFile = .git/pipe\n")).unwrap();
        assert!(!readable(&d) && !status(&d), "excludes that are a FIFO");

        std::fs::write(&config, &plain).unwrap();
        fifo(&d.join(".gitignore"));
        assert!(!readable(&d) && !status(&d), "a .gitignore that is a FIFO");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A bare store whose `HEAD` is a symlink into `refs/` (a jj store; dangling while the
    /// branch has no commit) is a repository, so a FIFO its config includes is found. A link
    /// to anywhere else makes no repository.
    #[cfg(unix)]
    #[test]
    fn a_bare_store_with_a_symlinked_head_is_checked() {
        let d = std::env::temp_dir().join(format!("cox-symhead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let store = d.join("store");
        std::fs::create_dir_all(store.join("objects")).unwrap();
        std::fs::create_dir_all(store.join("refs/heads")).unwrap();
        std::os::unix::fs::symlink("refs/heads/main", store.join("HEAD")).unwrap();
        assert!(readable(&store), "a plain store");
        let c = std::ffi::CString::new(d.join("pipe").as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        std::fs::write(store.join("config"), format!("[include]\n\tpath = {}\n", d.join("pipe").display())).unwrap();
        assert!(!readable(&store), "a FIFO included by a store with a symlinked HEAD");
        // A link out of the store is not a HEAD: no repository, nothing there is looked at.
        std::fs::remove_file(store.join("HEAD")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), store.join("HEAD")).unwrap();
        assert!(readable(&store), "a link outside the store is no repository");
        // A link that climbs out of refs/ to a FIFO is looked at with a stat only: refused, no hang.
        std::fs::remove_file(store.join("HEAD")).unwrap();
        std::os::unix::fs::symlink("refs/../../pipe", store.join("HEAD")).unwrap();
        assert!(!readable(&store), "a link out of refs/ to a FIFO");
        std::fs::remove_dir_all(d).unwrap();
    }

    const OUT: &str = concat!(
        "# branch.oid 0123456789abcdef\0",
        "# branch.head main\0",
        "# branch.upstream origin/main\0",
        "# branch.ab +2 -1\0",
        "# stash 3\0",
        "1 .M N... 100644 100644 100644 aaa bbb src/lib.rs\0",
        "1 A. N... 000000 100644 100644 aaa bbb src/new file.rs\0",
        "2 R. N... 100644 100644 100644 aaa bbb R100 docs/b.md\0docs/a.md\0",
        "u UU N... 100644 100644 100644 100644 aaa bbb ccc x.txt\0",
        "? notes/\0",
        "! target/\0",
    );

    #[test]
    fn git_parse_porcelain_v2() {
        let root = Path::new("/r");
        let st = Status::parse(root, OUT);
        let s = &st.summary;
        assert_eq!(
            (s.branch.as_str(), s.ahead, s.behind, s.stash),
            ("main", 2, 1, 3)
        );
        assert_eq!(
            (s.staged, s.modified, s.untracked, s.conflicts),
            (2, 1, 1, 1)
        );
        let k = |p: &str| st.get(&root.join(p)).map(|f| f.kind);
        assert_eq!(k("src/lib.rs"), Some(Kind::Modified));
        assert_eq!(k("src/new file.rs"), Some(Kind::Added));
        assert_eq!(k("src"), Some(Kind::Modified));
        assert_eq!(k("docs/b.md"), Some(Kind::Renamed));
        assert_eq!(k("docs/a.md"), None);
        assert_eq!(k("x.txt"), Some(Kind::Conflict));
        assert_eq!(k("notes/deep/f"), Some(Kind::Untracked));
        assert_eq!(k("target/debug/x"), Some(Kind::Ignored));
        assert_eq!(k("README.md"), None);
        assert!(st.get(&root.join("src/new file.rs")).unwrap().staged);
        assert_eq!(
            st.prompt(&Glyphs::ascii()),
            "git: main ^2 v1 +2 ~1 ?1 !1 $3"
        );
    }

    #[test]
    fn git_remote_url_loses_its_credentials() {
        for (url, shown) in [
            (
                "https://user:secret@github.com/a/b.git",
                "https://github.com/a/b.git",
            ),
            ("https://ghp_token@github.com/a/b", "https://github.com/a/b"),
            ("ssh://git@host:22/a@b", "ssh://host:22/a@b"),
            ("git@github.com:a/b.git", "git@github.com:a/b.git"),
            ("https://github.com/a/b", "https://github.com/a/b"),
            ("https://h/a.git?access_token=t#x", "https://h/a.git"),
            ("https://u:p@h?private_token=t", "https://h"),
            ("https://u:p#s@h/a", "https://h/a"),
            ("https://u:p?s@h/a", "https://h/a"),
            ("/srv/git/a.git", "/srv/git/a.git"),
        ] {
            assert_eq!(without_credentials(url), shown);
        }
    }

    /// The remote's URL, without its password, and the last fetch; a folder that is no
    /// repository's own has none.
    #[cfg(unix)]
    #[test]
    fn git_facts_of_a_repository() {
        let Some(d) = crate::history::tests::repo("facts") else {
            return;
        };
        std::fs::write(d.join("a.txt"), "a\n").unwrap();
        crate::history::tests::add(&d);
        crate::history::tests::commit_as(&d, "Ada", 1_700_000_000, "one");
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .arg("-C")
                .arg(&d)
                .args(args)
                .status()
                .unwrap();
            assert!(ok.success());
        };
        git(&[
            "remote",
            "add",
            "origin",
            "https://ada:secret@example.org/r.git",
        ]);
        let g = Glyphs::ascii();
        let f = facts(&d, &g).expect("facts");
        assert_eq!(f.remote.as_deref(), Some("https://example.org/r.git"));
        assert_eq!((f.upstream.as_deref(), f.fetched), (None, None));
        assert!(!f.lines().join("\n").contains("secret"));
        std::fs::write(d.join(".git/FETCH_HEAD"), "").unwrap();
        assert!(facts(&d, &g).unwrap().fetched.is_some());
        std::fs::create_dir(d.join("sub")).unwrap();
        assert!(facts(&d.join("sub"), &g).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn git_read_this_repo() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        if let Some(st) = Status::read(here) {
            assert!(here.starts_with(&st.root));
        }
        assert!(Status::read(Path::new("/")).is_none());
    }
}
