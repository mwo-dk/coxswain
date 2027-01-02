//! Git history as folders, the way archives are: `<file or folder>/@history` lists the commits
//! that touched it, newest first, and `<file or folder>/@history/<commit>/…` is the folder it
//! is in as that commit had it, read-only. Also the last commit of each entry in a folder.
//! Everything through the git CLI, as `git` does for the status.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::fs::Entry;

/// The path segment after a file or folder that leads into its history.
pub const MARKER: &str = "@history";
/// The path segment after a repository's folder that leads to its branches (`branches`).
pub const BRANCHES: &str = "@branches";
/// The path segment after a repository's folder that leads to its worktrees (`branches`).
pub const WORKTREES: &str = "@worktrees";

/// What a marker leads to: a history's commits, the branches, or the worktrees. Below a
/// commit or a branch, it is all the same: the folder at that commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    History,
    Branches,
    Worktrees,
}

fn view_of(name: &std::ffi::OsStr) -> Option<View> {
    [
        (MARKER, View::History),
        (BRANCHES, View::Branches),
        (WORKTREES, View::Worktrees),
    ]
    .into_iter()
    .find(|(m, _)| name == *m)
    .map(|(_, v)| v)
}
/// Commits a history lists at most.
pub const MAX_COMMITS: usize = 2000;
/// Commits the last-change walk reads at most: an entry not changed in them is "older".
pub const LAST_WALK: usize = 5000;
/// How long one git run may take before it is stopped, so a huge repository stays usable.
const BUDGET: Duration = Duration::from_secs(4);
/// Characters of a commit id in paths: unique in any repository there is.
pub(crate) const ID: usize = 12;
/// The path segment after `@history` that lists the commits of every branch, not HEAD's alone.
pub const ALL: &str = "@all";
/// The path segment after `@history` that lists the commits not pushed and not merged.
pub const UPSTREAM: &str = "@upstream";

/// Which commits a history lists: those HEAD reaches, those of every branch (local and remote)
/// and HEAD, or those on one side of HEAD and its upstream only (as of the last fetch).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Branch,
    All,
    Upstream,
}

impl Scope {
    /// What git is given to start from.
    fn revs(self) -> &'static [&'static str] {
        match self {
            Scope::Branch => &["HEAD"],
            Scope::All => &["HEAD", "--branches", "--remotes"],
            Scope::Upstream => &["--left-right", "HEAD...@{upstream}"],
        }
    }

    /// Its path segment after `@history`, if it has one.
    fn segment(self) -> Option<&'static str> {
        match self {
            Scope::Branch => None,
            Scope::All => Some(ALL),
            Scope::Upstream => Some(UPSTREAM),
        }
    }
}

pub(crate) fn git(dir: &Path) -> Command {
    // A Jujutsu repository with no git of its own: the store is worked out once, and its
    // filters are asked for with the same `GIT_DIR` the command runs with.
    let store = crate::vcs::store_env(dir);
    let keys = crate::git::repo_filters_in(dir, store.as_ref());
    let mut c = crate::git::command_with(dir, keys.as_deref().unwrap_or_default());
    if let Some(env) = &store {
        crate::vcs::set_store(&mut c, env);
    }
    if keys.is_none() {
        // After the store: its filters are not known either.
        crate::git::no_repository(&mut c);
    }
    c.env("GIT_LITERAL_PATHSPECS", "1");
    c
}

/// `git` with the filter settings given (`git::command_with`): none for a command that runs no
/// filter, which then costs no `git config` first.
fn git_with(dir: &Path, keys: &[(String, &str)]) -> Command {
    let mut c = crate::git::command_with(dir, keys);
    // A Jujutsu repository with no git of its own: its commits are in its store.
    crate::vcs::use_store(&mut c, dir);
    // Paths are names, never patterns.
    c.env("GIT_LITERAL_PATHSPECS", "1");
    c
}

/// What `c` prints, or its complaint as the error; ended past `git::LIMIT`.
pub(crate) fn run(c: Command) -> io::Result<Vec<u8>> {
    let o = crate::git::output_within(c, crate::git::LIMIT)?;
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr).trim().to_string();
        return Err(io::Error::other(if why.is_empty() {
            "git failed".into()
        } else {
            why
        }));
    }
    Ok(o.stdout)
}

/// Run `c` and give `f` what it prints, record by record (split at `sep`), until `f` says
/// enough, the output ends, or `BUDGET` passes. `true` when it was cut short.
pub(crate) fn records(c: Command, sep: u8, f: impl FnMut(&[u8]) -> bool) -> io::Result<bool> {
    // A test proves what git lists, not how fast: a busy machine waits longer, never lists nothing.
    #[cfg(test)]
    let budget = crate::test_limit(BUDGET);
    #[cfg(not(test))]
    let budget = BUDGET;
    records_within(c, sep, budget, f)
}

/// `records`, git given `budget`.
pub(crate) fn records_within(mut c: Command, sep: u8, budget: Duration, mut f: impl FnMut(&[u8]) -> bool) -> io::Result<bool> {
    let mut child = crate::tools::own_group(&mut c).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let runs = crate::gentle::program_runs(child.id());
    let out = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("no output"))?;
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let watch = std::thread::spawn(move || {
        let told = wait.recv_timeout(budget);
        // Cut short, what it started too; at its output's end it is ending by itself.
        crate::tools::end(&mut child, told != Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
        let late = told == Err(std::sync::mpsc::RecvTimeoutError::Timeout);
        // While its handle is open, by which Windows tells what it used.
        drop(runs);
        late
    });
    let (mut r, mut buf, mut cut) = (BufReader::new(out), vec![], false);
    loop {
        buf.clear();
        if record(&mut r, sep, &mut buf)? == 0 {
            break;
        }
        if buf.last() == Some(&sep) {
            buf.pop();
        }
        if !f(&buf) {
            cut = true;
            break;
        }
    }
    if cut {
        let _ = done.send(());
    }
    drop(done);
    Ok(watch.join().unwrap_or(false) || cut)
}

/// Ends `child` (and what it started) when the `Ticking` reader of its output has waited for
/// `limit` without getting anything, or once the sender is dropped; the thread says whether it
/// was the limit. Time spent elsewhere (writing what was read to a slow disk) is not silence.
fn quiet_watch(
    mut child: std::process::Child,
    start: std::time::Instant,
    last: Arc<std::sync::atomic::AtomicU64>,
    limit: Duration,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<bool>) {
    let (done, told) = std::sync::mpsc::channel::<()>();
    let watch = std::thread::spawn(move || {
        loop {
            if told.recv_timeout(Duration::from_secs(1).min(limit)) != Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                // Still running (a copy stopped by an error): with what it started.
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    crate::tools::kill_tree(&mut child);
                }
                return false;
            }
            if quiet(start.elapsed(), last.load(std::sync::atomic::Ordering::Relaxed)) > limit {
                crate::tools::kill_tree(&mut child);
                return true;
            }
        }
    });
    (done, watch)
}

/// `Ticking::last` while no read is under way.
const NOT_WAITING: u64 = u64::MAX;

/// How long the reader has been waiting for the program at `now`, from its `last` note.
fn quiet(now: Duration, last: u64) -> Duration {
    if last == NOT_WAITING {
        Duration::ZERO
    } else {
        now.saturating_sub(Duration::from_millis(last))
    }
}

/// A reader that notes when its read under way began, in milliseconds from `start`, or
/// `NOT_WAITING` between reads, so only the program's silence counts, never our own work.
struct Ticking<R> {
    r: R,
    start: std::time::Instant,
    last: Arc<std::sync::atomic::AtomicU64>,
}

impl<R: Read> Read for Ticking<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.last.store(self.start.elapsed().as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
        let n = self.r.read(buf);
        self.last.store(NOT_WAITING, std::sync::atomic::Ordering::Relaxed);
        n
    }
}

/// The most of one record (a line of a diff) that is kept: a line of a 400 MB file with no
/// line breaks is passed over, not held.
const RECORD_MOST: usize = 1 << 20;

/// `read_until`, keeping the first `RECORD_MOST` bytes of the record in `buf` and passing the
/// rest over; how many bytes were read, 0 at the end.
fn record(r: &mut impl BufRead, sep: u8, buf: &mut Vec<u8>) -> io::Result<usize> {
    let mut read = 0;
    loop {
        let got = r.fill_buf()?;
        if got.is_empty() {
            return Ok(read);
        }
        let (used, done) = got.iter().position(|&b| b == sep).map_or((got.len(), false), |i| (i + 1, true));
        buf.extend_from_slice(&got[..used.min(RECORD_MOST.saturating_sub(buf.len()))]);
        r.consume(used);
        read += used;
        if done {
            return Ok(read);
        }
    }
}

/// Where a path goes through a history: `target` is the file or folder on disk, `base` the
/// folder git runs in (`target`, or the folder holding it), `commit` the commit looked into
/// (none: the list of commits), `inner` the path below `base` at that commit, `/`-separated.
#[derive(Clone, Debug, PartialEq)]
pub struct At {
    pub target: PathBuf,
    pub base: PathBuf,
    pub commit: Option<String>,
    pub inner: String,
    pub view: View,
    pub scope: Scope,
}

/// Whether `path` has a history's (or the branches', or the worktrees') marker in it, without
/// looking at the disk.
pub fn is_history(path: &Path) -> bool {
    path.components().any(|c| view_of(c.as_os_str()).is_some())
}

/// The path of `target`'s history, or of the folder it is in at `commit`.
pub fn path(target: &Path, commit: Option<&str>) -> PathBuf {
    path_in(target, Scope::Branch, commit)
}

/// `path`, in a history of `scope`.
pub fn path_in(target: &Path, scope: Scope, commit: Option<&str>) -> PathBuf {
    let mut p = target.join(MARKER);
    p.extend(scope.segment());
    match commit {
        Some(c) => p.join(&c[..c.len().min(ID)]),
        None => p,
    }
}

/// Whether a history in `dir` has scopes (this branch, every branch, against the upstream):
/// git's only. Mercurial, Jujutsu, Subversion and CVS list the one history they have.
pub fn scoped(dir: &Path) -> bool {
    crate::vcs::of(dir).name() == "git"
}

/// Where *History of all branches* (`scope` all) or *Against upstream* (`scope` upstream)
/// leads from `dir`, with `target` under the cursor (`dir` itself on `..`): from a history's
/// list, or a commit in it, to its list of `scope`, or back to HEAD's when it is that already;
/// from a folder on disk into `target`'s history of `scope`. None in the branches or the
/// worktrees.
pub fn switch_scope(dir: &Path, target: &Path, scope: Scope) -> Option<PathBuf> {
    match split(dir) {
        Some(at) if at.view == View::History => {
            let to = if at.scope == scope { Scope::Branch } else { scope };
            Some(path_in(&at.target, to, None))
        }
        Some(_) => None,
        None => Some(path_in(target, scope, None)),
    }
}

/// What an *Against upstream* list is against, from what the repository at `base` knows: the
/// upstream with the commits ahead and behind, and the last fetch (`git::Facts`). Read from
/// git's records: nothing is fetched. None without an upstream.
pub fn upstream_line(base: &Path) -> Option<String> {
    let facts = crate::git::Status::read(base)?.facts(&crate::config::Glyphs::default());
    facts.upstream.as_ref()?;
    Some(facts.lines()[1..3].join(" · "))
}

/// Where `path` goes through a history, if it does: the marker after a file or folder that is
/// on disk (and is not itself a real entry named so).
pub fn split(path: &Path) -> Option<At> {
    let comps: Vec<Component> = path.components().collect();
    let (i, view) = comps
        .iter()
        .enumerate()
        .find_map(|(i, c)| Some((i, view_of(c.as_os_str())?)))?;
    let target: PathBuf = comps[..i].iter().collect();
    let meta = std::fs::metadata(&target).ok()?;
    if std::fs::symlink_metadata(path_of(&target, view)).is_ok()
        || (view != View::History && !meta.is_dir())
    {
        return None;
    }
    let base = if meta.is_dir() {
        target.clone()
    } else {
        target.parent()?.to_path_buf()
    };
    let mut rest = vec![];
    for c in &comps[i + 1..] {
        let Component::Normal(s) = c else { return None };
        rest.push(s.to_str()?.to_string());
    }
    let scope = match rest.first().map(String::as_str) {
        Some(ALL) if view == View::History => Scope::All,
        Some(UPSTREAM) if view == View::History => Scope::Upstream,
        _ => Scope::Branch,
    };
    if scope != Scope::Branch {
        rest.remove(0);
    }
    let commit = match rest.first() {
        // The worktrees are folders on disk: nothing below the list.
        Some(_) if view == View::Worktrees => return None,
        Some(c) if (4..=40).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Some(c.clone())
        }
        // Subversion's `r12`, CVS's commit ids.
        Some(c)
            if c.len() <= 40
                && c.bytes().all(|b| b.is_ascii_alphanumeric())
                && matches!(crate::vcs::of(&base).name(), "svn" | "cvs") =>
        {
            Some(c.clone())
        }
        Some(_) => return None,
        None => None,
    };
    let inner = rest.get(1..).unwrap_or_default().join("/");
    // A file's history at a commit starts in its folder.
    Some(At {
        target,
        base,
        commit,
        inner,
        view,
        scope,
    })
}

/// The path of a folder's list of branches or worktrees, or of its history.
pub fn path_of(dir: &Path, view: View) -> PathBuf {
    dir.join(match view {
        View::History => MARKER,
        View::Branches => BRANCHES,
        View::Worktrees => WORKTREES,
    })
}

/// A commit: its id, time (seconds), author and subject; in a history's list also its parents
/// (as the list has them) and what points at it, for the graph.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Commit {
    pub hash: String,
    pub time: u64,
    pub author: String,
    pub subject: String,
    #[serde(skip)]
    pub parents: Vec<String>,
    #[serde(skip)]
    pub refs: Vec<String>,
    /// Against the upstream: on HEAD's side (not pushed) or the upstream's (not merged).
    #[serde(skip)]
    pub side: Option<crate::graph::Side>,
}

impl Commit {
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

/// `%H %at %an %s`, separated by unit separators.
const FORMAT: &str = "--format=%H%x1f%at%x1f%an%x1f%s";

fn commit(rec: &[u8]) -> Option<Commit> {
    let s = String::from_utf8_lossy(rec);
    let mut f = s.splitn(4, '\x1f');
    let hash = f.next()?.trim_start_matches(['\n', '\x1e']).to_string();
    let time = f.next()?.parse().ok()?;
    Some(Commit {
        hash,
        time,
        author: f.next()?.to_string(),
        subject: f.next().unwrap_or("").to_string(),
        ..Commit::default()
    })
}

/// `FORMAT` with the parents and what points at the commit before the subject.
const GRAPH_FORMAT: &str = "--format=%H%x1f%at%x1f%an%x1f%P%x1f%D%x1f%m%x1f%s";

fn graph_commit(rec: &[u8]) -> Option<Commit> {
    let s = String::from_utf8_lossy(rec);
    let mut f = s.splitn(7, '\x1f');
    let hash = f.next()?.trim_start_matches('\n').to_string();
    let time = f.next()?.parse().ok()?;
    let author = f.next()?.to_string();
    let parents = f.next()?.split_whitespace().map(String::from).collect();
    let refs = f
        .next()?
        .split(", ")
        .filter(|r| !r.is_empty())
        .map(String::from)
        .collect();
    let side = match f.next()? {
        "<" => Some(crate::graph::Side::Ahead),
        ">" => Some(crate::graph::Side::Behind),
        _ => None,
    };
    Some(Commit {
        hash,
        time,
        author,
        subject: f.next().unwrap_or("").to_string(),
        parents,
        refs,
        side,
    })
}

/// The commits of a history's list, children before parents (`--date-order`), with their
/// parents as the list has them: at most `max`, and whether there were more.
pub(crate) fn graph_log(at: &At, max: usize) -> io::Result<(Vec<Commit>, bool)> {
    let spec = spec(at);
    // A file's history on its branch goes on past its renames, as `log` does; git rewrites no
    // parents then, so its commits are one line, as they are on that branch.
    let follow = at.target != at.base && at.scope == Scope::Branch;
    if at.scope == Scope::Upstream && rev_oid(&at.base, "@{upstream}").is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            crate::t!("history.no_upstream"),
        ));
    }
    let mut c = git(&at.base);
    c.args(["log", "-z", GRAPH_FORMAT, "--date-order", "-n", &(max + 1).to_string()]);
    c.arg(if follow { "--follow" } else { "--parents" });
    c.args(at.scope.revs()).arg("--").arg(spec);
    let mut out = vec![];
    let cut = records(c, 0, |rec| {
        out.extend(graph_commit(rec));
        true
    })?;
    if out.is_empty() && cut {
        // git gave nothing in time (a huge history, a slow disk): say so, not "no commits".
        return Err(io::Error::new(io::ErrorKind::TimedOut, crate::t!("oserr.timed_out")));
    }
    if out.is_empty() && !cut {
        run({
            let mut c = git(&at.base);
            c.args(["rev-parse", "--verify", "-q", "HEAD"]);
            c
        })?;
    }
    let more = cut || out.len() > max;
    out.truncate(max);
    // `%m` marks a side only in a list against the upstream.
    if at.scope != Scope::Upstream {
        out.iter_mut().for_each(|c| c.side = None);
    }
    if follow {
        let next: Vec<String> = out.iter().skip(1).map(|c| c.hash.clone()).collect();
        for (c, n) in out.iter_mut().zip(next.into_iter().map(Some).chain([None])) {
            c.parents = n.into_iter().collect();
        }
    }
    Ok((out, more))
}

/// What git calls `target` from `base`: its name as it is on the disk, or `.` for the folder
/// itself.
fn spec(at: &At) -> &Path {
    Path::new(at.target.file_name().filter(|_| at.target != at.base).unwrap_or(".".as_ref()))
}

/// One commit, by its id or name.
pub fn show(base: &Path, rev: &str) -> io::Result<Commit> {
    crate::vcs::of(base).show(base, rev)
}

pub(crate) fn git_show(base: &Path, rev: &str) -> io::Result<Commit> {
    let mut c = git(base);
    c.args(["log", "-1", "-z", FORMAT, rev, "--"]);
    commit(&run(c)?)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no commit {rev}")))
}

/// `s` as part of a name in a listing: path separators and control characters as `∕`.
pub(crate) fn safe_name(s: &str) -> String {
    s.chars()
        .map(|ch| {
            if matches!(ch, '/' | '\\') || ch.is_control() {
                '∕'
            } else {
                ch
            }
        })
        .collect()
}

/// A name for a commit in a listing: short id and subject, without path separators.
fn entry_name(c: &Commit) -> String {
    format!("{} {}", c.short(), safe_name(&c.subject))
}

/// One line of `git ls-tree -l -z`: mode, kind, id, size, path.
fn tree_line(rec: &[u8]) -> Option<(&[u8], &'static str, u64, String)> {
    let tab = rec.iter().position(|&b| b == b'\t')?;
    let (meta, path) = (std::str::from_utf8(&rec[..tab]).ok()?, &rec[tab + 1..]);
    let mut f = meta.split_whitespace();
    let (mode, kind, oid, size) = (f.next()?, f.next()?, f.next()?, f.next()?);
    let kind = match kind {
        "tree" => "tree",
        "blob" if mode == "120000" => "link",
        "blob" if mode == "100755" => "exec",
        "blob" => "blob",
        _ => "commit",
    };
    Some((
        path,
        kind,
        size.parse().unwrap_or(0),
        oid.to_string(),
    ))
}

/// What git calls `inner` below the base: `.` for the base itself.
fn inner_spec(inner: &str) -> String {
    if inner.is_empty() {
        ".".into()
    } else {
        format!("{inner}/")
    }
}

/// A folder of the listing, as `fs::list` gives it: the commits of a history, or the folder at
/// a commit. `..` leads up: from the commits, back to the folder on disk.
pub fn list(dir: &Path, at: &At) -> io::Result<Vec<Entry>> {
    let up = |path: PathBuf| Entry {
        name: "..".into(),
        path,
        is_dir: true,
        ..Entry::default()
    };
    let Some(rev) = &at.commit else {
        match at.view {
            View::Branches => {
                return Ok(std::iter::once(up(at.base.clone()))
                    .chain(crate::branches::entries(&at.base)?)
                    .collect());
            }
            View::Worktrees => {
                return Ok(std::iter::once(up(at.base.clone()))
                    .chain(crate::branches::worktree_entries(&at.base)?)
                    .collect());
            }
            View::History => {}
        }
        let commits = commits_of(at)?;
        keep_graph(dir, &commits);
        let mut out = vec![up(at.base.clone())];
        out.extend(commits.iter().map(|c| Entry {
            name: entry_name(c),
            path: path_in(&at.target, at.scope, Some(&c.hash)),
            is_dir: true,
            modified: c.time,
            created: c.time,
            ..Entry::default()
        }));
        return Ok(out);
    };
    // Its folder at the commit leaves names that are no text out: the one like it would show.
    crate::images::text(spec(at)).map_err(io::Error::other)?;
    let vcs = crate::vcs::of(&at.base);
    let when = vcs.show(&at.base, rev)?.time;
    let mut out = vec![up(dir.parent().unwrap_or(dir).to_path_buf())];
    for (name, kind, size) in vcs.tree(&at.base, rev, &at.inner)? {
        let name = name.as_str();
        out.push(Entry {
            hidden: name.starts_with('.'),
            path: dir.join(name),
            name: name.to_string(),
            is_dir: kind == "tree",
            is_symlink: kind == "link",
            is_exec: kind == "exec",
            size,
            modified: when,
            created: when,
            ..Entry::default()
        });
    }
    if out.len() == 1 && !at.inner.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            crate::t!("history.not_in_commit", "path" => at.inner, "rev" => rev),
        ));
    }
    Ok(out)
}

/// The first `max` bytes of a file at a commit, and whether there was more.
pub fn read(at: &At, max: usize) -> io::Result<(Vec<u8>, bool)> {
    let rev = at.commit.as_deref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("history.pick_commit"),
        )
    })?;
    crate::vcs::of(&at.base).read(&at.base, rev, &at.inner, max)
}

/// The first `max` bytes of `c`'s output, and whether there was more; ended past `git::LIMIT`.
pub(crate) fn read_out(c: Command, max: usize) -> io::Result<(Vec<u8>, bool)> {
    use crate::tools::End;
    let f = crate::tools::Run::new(c).keep_until(max as u64).keep_err(64 << 10).within(crate::git::LIMIT).run()?;
    match f.end {
        End::Exited(s) if !s.success() => {
            let why = String::from_utf8_lossy(&f.err);
            let why = why.trim();
            Err(io::Error::other(if why.is_empty() { "git failed" } else { why }.to_string()))
        }
        End::Exited(_) | End::Cut => Ok((f.out, f.more)),
        End::TimedOut | End::Stopped => Err(io::Error::new(io::ErrorKind::TimedOut, "took too long")),
    }
}

/// A copy of a file as it was at a commit, to look at (the preview pane, F3), as
/// `archive::peek` makes one of a file in an archive: it keeps the file's name.
pub fn peek(path: &Path) -> io::Result<PathBuf> {
    let at = split(path)
        .filter(|at| at.commit.is_some() && !at.inner.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file in a history"))?;
    let (bytes, more) = read(&at, 64 << 20)?;
    if more {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!(
                "{} is too large to look at here; copy it out with F5",
                at.inner
            ),
        ));
    }
    // The path names the commit: each commit's file has a folder of its own.
    crate::archive::peek_write(path, at.inner.rsplit('/').next().unwrap_or("file"), &bytes)
}

/// What the commit changed in the file (or folder): its diff against the commit before.
pub fn diff(at: &At) -> io::Result<String> {
    let rev = at.commit.as_deref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("history.pick_commit"),
        )
    })?;
    let out = crate::vcs::of(&at.base).diff(&at.base, rev, &at.inner)?;
    Ok(String::from_utf8_lossy(&out).chars().take(512 * 1024).collect())
}

pub(crate) fn git_diff(base: &Path, rev: &str, inner: &str) -> io::Result<Vec<u8>> {
    let mut c = git(base);
    c.args([
        "show",
        "--format=",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        rev,
        "--",
        inner_spec(inner).trim_end_matches('/'),
    ]);
    run(c)
}

pub(crate) fn git_read(base: &Path, rev: &str, inner: impl AsRef<Path>, max: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut c = git(base);
    c.args(["cat-file", "blob"]).arg(crate::tools::with_path(&format!("{rev}:./"), inner.as_ref()));
    read_out(c, max)
}

/// The entries of the folder `inner` (below `base`) at `rev`: name, kind (`tree`, `blob`,
/// `exec`, `link`, `commit`) and size.
pub(crate) fn git_tree(base: &Path, rev: &str, inner: &str) -> io::Result<Vec<(String, &'static str, u64)>> {
    let mut c = git(base);
    c.args(["ls-tree", "-z", "-l", rev, "--", &inner_spec(inner)]);
    let prefix = if inner.is_empty() {
        String::new()
    } else {
        format!("{inner}/")
    };
    Ok(run(c)?
        .split(|&b| b == 0)
        .filter_map(|rec| {
            let (p, kind, size, _) = tree_line(rec)?;
            // One that is no text is left out: it would show as another file.
            let name = std::str::from_utf8(p).ok()?.strip_prefix(&prefix).filter(|n| !n.is_empty() && !n.contains('/'))?;
            Some((name.to_string(), kind, size))
        })
        .collect())
}

/// What `copy_out` of `at` takes: its bytes and files.
pub fn measure(at: &At) -> io::Result<(u64, usize)> {
    let rev = at.commit.as_deref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("history.pick_commit"),
        )
    })?;
    if matches!(crate::vcs::of(&at.base).name(), "svn" | "cvs") {
        return crate::wc::measure(at, rev);
    }
    let mut c = git(&at.base);
    let spec = if at.inner.is_empty() { "." } else { &at.inner };
    c.args(["ls-tree", "-r", "-z", "-l", rev, "--", spec]);
    Ok(run(c)?
        .split(|&b| b == 0)
        .filter_map(tree_line)
        .fold((0, 0), |(b, n), (_, _, size, _)| (b + size, n + 1)))
}

/// Copy a file or folder as it was at a commit (the whole folder for a commit itself) out to
/// `dest`, as `fs::copy` would: into it when it is a folder. Returns where it landed; whatever
/// was written is removed when it fails.
pub fn copy_out(at: &At, dest: &Path) -> io::Result<PathBuf> {
    copy_out_within(at, dest, u64::MAX)
}

/// `copy_out`, refused (and removed) once it has written `max` bytes: a drag's limit, for a
/// history whose sizes are not known before (CVS).
pub fn copy_out_within(at: &At, dest: &Path, max: u64) -> io::Result<PathBuf> {
    let rev = at.commit.as_deref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("history.pick_commit"),
        )
    })?;
    let name = match at.inner.rsplit('/').next().filter(|n| !n.is_empty()) {
        Some(n) => n.to_string(),
        None => format!(
            "{}-{}",
            at.base
                .file_name()
                .map_or("commit".into(), |n| n.to_string_lossy()),
            &rev[..rev.len().min(7)]
        ),
    };
    let to = if dest.is_dir() {
        dest.join(&name)
    } else {
        dest.to_path_buf()
    };
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            crate::t!("err.exists", "path" => to.display()),
        ));
    }
    // Under a passing name (noted, so a kill leaves nothing that looks whole), its own once whole.
    let dir = crate::fs::passing_dir(&to, true)?;
    let tmp = dir.path.join(to.file_name().unwrap_or_default());
    let r = crate::vcs::of(&at.base).export(at, rev, &tmp, max).and_then(|()| dir.put_out(&tmp, &to));
    dir.end(r).map(|()| to)
}

pub(crate) fn git_write_tree(at: &At, rev: &str, to: &Path) -> io::Result<()> {
    let mut c = git(&at.base);
    let spec = if at.inner.is_empty() {
        ".".to_string()
    } else {
        at.inner.clone()
    };
    c.args(["ls-tree", "-r", "-z", "-l", rev, "--", &spec]);
    let listed = run(c)?;
    let mut files = vec![];
    for rec in listed.split(|&b| b == 0) {
        let Some((p, kind, _, oid)) = tree_line(rec) else {
            continue;
        };
        let rel = if at.inner.is_empty() {
            p
        } else if p == at.inner.as_bytes() {
            b""
        } else {
            match p.strip_prefix(format!("{}/", at.inner).as_bytes()) {
                Some(r) => r,
                None => continue,
            }
        };
        // By its very bytes; where a name must be text, one that is none is refused, not left out.
        #[cfg(unix)]
        let rel = Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(rel));
        #[cfg(not(unix))]
        let rel = Path::new(std::str::from_utf8(rel).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, crate::images::odd(Path::new(&*String::from_utf8_lossy(rel))))
        })?);
        // git never stores `..` or `.git`; refuse them anyway (and a `\\` or `C:` that Windows
        // reads as a path), so nothing lands outside `to` or makes a repository there. Also
        // what Windows reads as `.git`: `.GIT.` (trailing dots and spaces dropped), `GIT~1`.
        let normal = rel
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
        let dot_git = |s: &str| {
            s.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git")
                || s.eq_ignore_ascii_case("git~1")
        };
        if !normal
            || rel
                .to_string_lossy()
                .split('/')
                .any(|s| matches!(s, "." | "..") || dot_git(s))
        {
            continue;
        }
        let dst = if rel.as_os_str().is_empty() {
            to.to_path_buf()
        } else {
            to.join(rel)
        };
        if kind == "commit" {
            std::fs::create_dir_all(&dst)?;
        } else {
            files.push((oid, kind, dst));
        }
    }
    if files.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            crate::t!("history.not_in_commit", "path" => if at.inner.is_empty() { "." } else { &at.inner }, "rev" => rev),
        ));
    }
    // The files and folders get the commit's time, as they were then; not the time they were
    // copied out.
    let when = crate::fs::epoch(show(&at.base, rev)?.time);
    // One git for every file: the ids in, the contents out.
    let mut c = git(&at.base);
    c.args(["cat-file", "--batch"]);
    crate::tools::own_group(&mut c);
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("no input"))?;
    let ids: String = files.iter().map(|(oid, ..)| format!("{oid}\n")).collect();
    let feed = std::thread::spawn(move || input.write_all(ids.as_bytes()));
    let start = std::time::Instant::now();
    let last = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut out = BufReader::new(Ticking {
        r: child.stdout.take().ok_or_else(|| io::Error::other("no output"))?,
        start,
        last: last.clone(),
    });
    // A big copy may take long, so the limit is on silence, as a git waiting on a FIFO is.
    let (done, watch) = quiet_watch(child, start, last, crate::git::LIMIT);
    // Links are made last: a file listed after a link must not be written through it.
    let mut links = vec![];
    let r = (|| -> io::Result<()> {
        for (_, kind, dst) in &files {
            let mut head = String::new();
            out.read_line(&mut head)?;
            let size: u64 = head
                .split_whitespace()
                .nth(2)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| io::Error::other(format!("git: {}", head.trim())))?;
            let mut body = (&mut out).take(size);
            if let Some(dir) = dst.parent() {
                std::fs::create_dir_all(dir)?;
            }
            if *kind == "link" {
                let mut target = String::new();
                body.read_to_string(&mut target)?;
                links.push((target, dst));
            } else {
                let mut f = std::fs::File::create_new(dst)?;
                io::copy(&mut body, &mut f)?;
                let _ = f.set_modified(when); // a file system without times still gets the file
                #[cfg(unix)]
                if *kind == "exec" {
                    crate::fs::set_mode(&f, 0o755)?;
                }
            }
            out.read_exact(&mut [0u8; 1])?;
        }
        for (target, dst) in links {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, dst)?;
            #[cfg(not(unix))]
            std::fs::write(dst, &target)?;
        }
        // Folders last: writing into one sets its time to now.
        let dirs: HashSet<&Path> = files
            .iter()
            .flat_map(|(_, _, dst)| dst.ancestors().skip(1).take_while(|d| d.starts_with(to)))
            .collect();
        for dir in dirs {
            let mut o = std::fs::OpenOptions::new();
            o.read(true);
            #[cfg(windows)]
            std::os::windows::fs::OpenOptionsExt::custom_flags(o.write(true), 0x0200_0000); // FILE_FLAG_BACKUP_SEMANTICS: a folder
            let _ = o.open(dir).and_then(|f| f.set_modified(when));
        }
        Ok(())
    })();
    drop(done);
    let late = watch.join().unwrap_or(false);
    let _ = feed.join();
    // A copy that got everything is whole, even when the watch ended git just after.
    if late && r.is_err() {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "took too long"));
    }
    r
}

// ---------------------------------------------------------------- last commit per entry

/// The last commit that changed an entry: when, by whom, its short id and subject.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Last {
    pub time: u64,
    pub author: String,
    pub hash: String,
    pub subject: String,
}

impl From<&Commit> for Last {
    fn from(c: &Commit) -> Last {
        Last {
            time: c.time,
            author: c.author.clone(),
            hash: c.short().to_string(),
            subject: c.subject.clone(),
        }
    }
}

/// Entry name -> its last commit; `None`: not within the last `LAST_WALK` commits ("older").
/// Names git does not track are not in it.
pub type Lasts = HashMap<String, Option<Last>>;

/// Walks done, by (folder git ran in, commit id, path below it): a commit never changes, so
/// they hold until HEAD moves.
type Cache = HashMap<(PathBuf, String, String), Arc<Lasts>>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// The last commit of each entry in `dir`: a folder of a work tree (up to HEAD), a folder at a
/// commit in a history, or a history's list of commits (each its own). One `git log` for the
/// whole folder, cached by commit. `None` outside a repository, and in one only in the cloud.
pub fn last_changes(dir: &Path) -> Option<Arc<Lasts>> {
    last_changes_since(dir, None, false)?.1
}

/// `last_changes` as it is already known: from the cache, without git's walk (a listing sorted
/// by commit shows at once, and is sorted again when the walk is done).
pub fn last_changes_cached(dir: &Path) -> Option<Arc<Lasts>> {
    last_changes_since(dir, None, true)?.1
}

/// `last_changes`, with the commit it is for (HEAD, or the commit looked into): the map is
/// `None` when that is `have` again, as the asker has it already. With `cached`, no walk is
/// done: `None` for the map when none is kept.
pub fn last_changes_since(
    dir: &Path,
    have: Option<&str>,
    cached: bool,
) -> Option<(String, Option<Arc<Lasts>>)> {
    let (base, rev, inner) = match split(dir) {
        Some(at) if at.commit.is_none() && at.view == View::Worktrees => return None,
        Some(at) if at.commit.is_none() && at.view == View::Branches => {
            let lasts = crate::branches::lasts(&at.base).ok()?;
            // Branches move without HEAD moving: what the map holds says whether it is new.
            let key = format!("{:x}", {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                let mut all: Vec<_> = lasts
                    .iter()
                    .map(|(k, v)| (k, v.as_ref().map(|l| &l.hash)))
                    .collect();
                all.sort();
                all.hash(&mut h);
                h.finish()
            });
            return Some((
                key.clone(),
                (have != Some(key.as_str())).then(|| Arc::new(lasts)),
            ));
        }
        Some(at) if at.commit.is_none() => {
            let oid = list_key(&at)?;
            if have == Some(oid.as_str()) {
                return Some((oid, None));
            }
            let commits = commits_of(&at).ok()?;
            return Some((
                oid,
                Some(Arc::new(
                    commits
                        .iter()
                        .map(|c| (entry_name(c), Some(Last::from(c))))
                        .collect(),
                )),
            ));
        }
        Some(at) => (at.base, at.commit.unwrap_or_default(), at.inner),
        // A repository only in the cloud: git would download it.
        None if crate::cloud::git_kept_out(dir) => return None,
        None => (dir.to_path_buf(), "HEAD".to_string(), String::new()),
    };
    // git, or the system keeping the folder: Mercurial, Jujutsu with no `.git` of its own.
    let vcs = crate::vcs::of(&base);
    let oid = vcs.commit_id(&base, &rev)?;
    if have == Some(oid.as_str()) {
        return Some((oid, None));
    }
    let key = (base.clone(), oid.clone(), inner.clone());
    if let Some(hit) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&key)) {
        return Some((oid, Some(hit.clone())));
    }
    if cached {
        return Some((oid, None));
    }
    let (lasts, whole) = vcs.lasts(&base, &oid, &inner).ok()?;
    let lasts = Arc::new(lasts);
    // A walk git was stopped in (it took too long) is not kept: the next look goes further.
    if whole {
        remember(&CACHE, key, lasts.clone());
    }
    Some((oid, Some(lasts)))
}

/// The commit `rev` names.
pub(crate) fn rev_oid(base: &Path, rev: &str) -> Option<String> {
    let out = run({
        let mut c = git_with(base, &[]);
        c.args(["rev-parse", "--verify", "-q", &format!("{rev}^{{commit}}")]);
        c
    })
    .ok()?;
    Some(String::from_utf8(out).ok()?.trim().to_string())
}

/// What a history's list is as of now: HEAD's commit, and for every branch's history the
/// commit of each branch too (hashed), as any of them moving changes it.
fn list_key(at: &At) -> Option<String> {
    if at.scope == Scope::Branch {
        return crate::vcs::of(&at.base).commit_id(&at.base, "HEAD");
    }
    let mut c = git_with(&at.base, &[]);
    c.args(["rev-parse"]).args(match at.scope {
        Scope::Upstream => &["HEAD", "@{upstream}"][..],
        s => s.revs(),
    });
    let out = run(c).ok()?;
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    out.hash(&mut h);
    Some(format!("{:x}", h.finish()))
}

/// The graph of the history lists shown lately, by their path: the list made it, the graph
/// column asks for its rows.
static GRAPHS: Mutex<Vec<(PathBuf, crate::graph::Layout)>> = Mutex::new(Vec::new());

/// The graph rows of a history's list at `dir`, for its commits `from..to` (the first commit is
/// 0; `..` is not one), as far as the list was read: none when it was not.
pub fn graph(dir: &Path, from: usize, to: usize) -> Vec<crate::graph::Row> {
    let mut all = GRAPHS.lock().unwrap();
    all.iter_mut()
        .find(|(d, _)| d == dir)
        .map(|(_, l)| l.rows(from, to).to_vec())
        .unwrap_or_default()
}

/// Keep the graph of the list just read, unless the same commits have one already.
fn keep_graph(dir: &Path, commits: &Arc<Vec<Commit>>) {
    let mut all = GRAPHS.lock().unwrap();
    if let Some(i) = all.iter().position(|(d, _)| d == dir) {
        if Arc::ptr_eq(all[i].1.commits(), commits) {
            return;
        }
        all.remove(i);
    }
    // A pane or two, a tab or two, each with its list.
    if all.len() >= 8 {
        all.remove(0);
    }
    all.push((dir.to_path_buf(), crate::graph::Layout::new(commits.clone())));
}

/// A cache by (folder, commit, path below it).
type Keyed<T> = Mutex<Option<HashMap<(PathBuf, String, String), T>>>;

fn remember<T>(cache: &Keyed<T>, key: (PathBuf, String, String), v: T) {
    let mut cache = cache.lock().unwrap();
    let cache = cache.get_or_insert_with(HashMap::new);
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, v);
}

static COMMITS: Keyed<Arc<Vec<Commit>>> = Mutex::new(None);

/// The commits of a history (its list), cached by HEAD: the list and its *Last commit*
/// column ask for the same, and for a file seldom changed git walks the whole history.
fn commits_of(at: &At) -> io::Result<Arc<Vec<Commit>>> {
    let vcs = crate::vcs::of(&at.base);
    // (`{:?}`: two names that read the same as text are two.)
    let key_spec = format!("{:?} {:?}", at.scope, spec(at));
    // Jujutsu's working-copy commit moves without HEAD moving: its list is not kept.
    let key = list_key(at)
        .filter(|_| vcs.name() == "git")
        .map(|oid| (at.base.clone(), oid, key_spec));
    if let Some(hit) = key
        .as_ref()
        .and_then(|k| COMMITS.lock().unwrap().as_ref()?.get(k).cloned())
    {
        return Ok(hit);
    }
    // git draws its graph; another system lists its commits, one line.
    let (commits, more) = if vcs.name() == "git" {
        graph_log(at, MAX_COMMITS)?
    } else {
        // The others are asked by a path below their root, as text.
        vcs.log(&at.base, crate::images::text(spec(at)).map_err(io::Error::other)?, MAX_COMMITS)?
    };
    let commits = Arc::new(commits);
    // `more` is also a walk stopped for time; a list cut at MAX_COMMITS stays cut, so it is kept.
    if let Some(k) = key.filter(|_| !more || commits.len() >= MAX_COMMITS) {
        remember(&COMMITS, k, commits.clone());
    }
    Ok(commits)
}

/// The walk: the names `rev` has in the folder, then the commits from `rev` back, each name
/// taking the first that changed something at or below it, until every name has one.
pub(crate) fn walk(base: &Path, rev: &str, inner: &str) -> io::Result<(Lasts, bool)> {
    let spec = inner_spec(inner);
    let prefix = if inner.is_empty() {
        String::new()
    } else {
        format!("{inner}/")
    };
    let mut c = git_with(base, &[]);
    c.args(["ls-tree", "-z", rev, "--", &spec]);
    let wanted: HashSet<String> = run(c)?
        .split(|&b| b == 0)
        .filter_map(|rec| {
            Some(
                // (A name that is no text has no last commit: read as text it would be another's.)
                std::str::from_utf8(rec)
                    .ok()?
                    .split_once('\t')?
                    .1
                    .strip_prefix(&prefix)?
                    .to_string(),
            )
        })
        .filter(|n| !n.is_empty())
        .collect();
    let mut found: Lasts = wanted.iter().map(|n| (n.clone(), None)).collect();
    let mut left = wanted.len();
    if left == 0 {
        return Ok((found, true));
    }
    let mut c = git(base);
    c.args([
        "log",
        "-z",
        "--name-only",
        "--relative",
        "--no-renames",
        "--format=%x1e%H%x1f%at%x1f%an%x1f%s",
        "-n",
        &LAST_WALK.to_string(),
        rev,
        "--",
        &spec,
    ]);
    let mut now: Option<Last> = None;
    let cut = records(c, 0, |rec| {
        if rec.first() == Some(&0x1e) {
            now = commit(rec).as_ref().map(Last::from);
            return true;
        }
        let Ok(name) = std::str::from_utf8(rec) else { return true };
        let name = name.trim_start_matches('\n');
        let Some(first) = name.strip_prefix(&prefix).and_then(|r| r.split('/').next()) else {
            return true;
        };
        if let (Some(slot @ None), Some(c)) = (found.get_mut(first), &now) {
            *slot = Some(c.clone());
            left -= 1;
        }
        left > 0
    })?;
    // Cut short with names still to find: git ran out of time, not of history.
    Ok((found, !(cut && left > 0)))
}

/// What `lasts` says of `e`: nothing of one whose name is no valid text, as the name it is shown
/// as is another's.
pub fn last_of<'a>(lasts: &'a Lasts, e: &Entry) -> Option<&'a Option<Last>> {
    // (Its own name alone: a folder above it, or the file whose history this lists, may be none.)
    if e.path.file_name().is_some_and(|n| n.to_str().is_none()) { None } else { lasts.get(&e.name) }
}

/// Sort entries by their last commit, newest first (`..` first, folders before files, as
/// `fs::sort` does); entries without one last.
pub fn sort_by_last(entries: &mut [Entry], lasts: &Lasts, reverse: bool) {
    let when = |e: &Entry| {
        last_of(lasts, e).and_then(|l| l.as_ref()).map_or(0, |l| l.time)
    };
    crate::fs::sort_keyed(entries, false, &[], |a, ka, b, kb| {
        let group = |e: &Entry| (!e.is_parent(), !e.is_dir);
        group(a).cmp(&group(b)).then_with(|| {
            let ord = when(b).cmp(&when(a)).then_with(|| ka.name.cmp(kb.name)).then_with(|| a.name.cmp(&b.name));
            if reverse { ord.reverse() } else { ord }
        })
    });
}

// ---------------------------------------------------------------- for the search store

/// Commits of the repository at `root` for the search store, newest first: those after `since`
/// (all when `None`), at most `max`. Each is (id, time, text): a first line that says which
/// commit it is ("commit a1b2c3d · author · 2026-09-30"), the whole message, and the paths it
/// changed (at most 200).
pub fn for_search(
    root: &Path,
    head: &str,
    since: Option<&str>,
    max: usize,
) -> io::Result<Vec<(String, u64, String)>> {
    let mut commits = crate::vcs::of(root).for_search(root, head, since, max)?;
    // The names of the functions each changed, from its diff's hunk headers and the items it
    // added or took out: "who last changed parse_config?" is then answered from the store.
    let names = changed_names(root, head, since, max);
    for (hash, _, text) in &mut commits {
        if let Some(n) = names.get(hash).filter(|n| !n.is_empty()) {
            text.push_str("\nChanged functions: ");
            text.push_str(&n.join(", "));
        }
    }
    Ok(commits)
}

/// Whether the repository at `root` is asked through Mercurial.
fn is_hg(root: &Path) -> bool {
    crate::vcs::of(root).name() == "hg"
}

/// The log of the commits from `head` back (to `since`, at most `max`) with each one's changes
/// after its line: `\x1e` and `template` (git's `--format`, hg's `-T`, the same fields), then
/// the diff, `unified` lines of context.
fn changes_log(root: &Path, head: &str, since: Option<&str>, max: usize, git_format: &str, hg_template: &str, unified: Option<u32>) -> io::Result<Command> {
    if is_hg(root) {
        let mut c = crate::vcs::hg_log(root, head, since, max)?;
        // `showfunc`: the function's line in each hunk's header, as git has by itself.
        c.args(["-p", "--config", "diff.showfunc=1", "--config", "diff.nobinary=1", "-T", hg_template]);
        if let Some(u) = unified {
            c.args(["--config", &format!("diff.unified={u}")]);
        }
        return Ok(c);
    }
    let mut c = git(root);
    c.args(["log", "-p", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", "--date=short", git_format, "-n", &max.to_string(), head]);
    if let Some(u) = unified {
        c.arg(format!("-U{u}"));
    }
    if let Some(s) = since {
        c.arg(format!("^{s}"));
    }
    c.arg("--");
    Ok(c)
}

/// `for_search` from git.
pub(crate) fn git_for_search(
    root: &Path,
    head: &str,
    since: Option<&str>,
    max: usize,
) -> io::Result<Vec<(String, u64, String)>> {
    let mut c = git(root);
    c.args([
        "log",
        "-z",
        "--name-only",
        "--no-renames",
        "--date=short",
        "--format=%x1e%H%x1f%at%x1f%an%x1f%ad%x1f%B",
        "-n",
        &max.to_string(),
        head,
    ]);
    if let Some(s) = since {
        c.arg(format!("^{s}"));
    }
    c.arg("--");
    search_records(c)
}

/// Names a commit keeps for search at most.
const NAMES: usize = 40;
/// How long git may take to show the changes of the commits read for search.
const NAMES_BUDGET: Duration = Duration::from_secs(30);

/// The functions (and other named items) each commit after `since` changed, by commit id: the
/// name in each hunk's header (`@@ -1,2 +1,3 @@ fn parse_config(…)`), and each item a line it
/// added or took out starts. At most `NAMES` a commit; what git shows in `NAMES_BUDGET`.
fn changed_names(root: &Path, head: &str, since: Option<&str>, max: usize) -> HashMap<String, Vec<String>> {
    let Ok(c) = changes_log(root, head, since, max, "--format=%x1e%H", r"\x1e{node}\n", Some(0)) else { return HashMap::new() };
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut cur: Option<String> = None;
    let _ = records_within(c, b'\n', NAMES_BUDGET, |line| {
        if let Some(id) = line.strip_prefix(b"\x1e") {
            cur = Some(String::from_utf8_lossy(id).into_owned());
            return true;
        }
        let Some(names) = cur.as_ref().map(|c| out.entry(c.clone()).or_default()) else { return true };
        if names.len() >= NAMES {
            return true;
        }
        let name = if line.starts_with(b"@@ ") {
            // `@@ -a,b +c,d @@ context`: the context after the second `@@`.
            let s = String::from_utf8_lossy(line);
            s.splitn(3, "@@").nth(2).map(str::trim).filter(|t| !t.is_empty()).and_then(crate::code::item_name)
        } else if (line.starts_with(b"+") || line.starts_with(b"-")) && !line.starts_with(b"+++") && !line.starts_with(b"---") {
            crate::code::keyword_item(&String::from_utf8_lossy(&line[1..]))
        } else {
            None
        };
        if let Some(n) = name.filter(|n| !names.contains(n)) {
            names.push(n);
        }
        true
    });
    out
}

/// What a log for the search store prints, NUL-separated: a record per commit (`\x1e`, then id,
/// time (seconds, maybe followed by a space and more), author, date and message, `\x1f`
/// between), then the paths it changed, one record each.
pub(crate) fn search_records(c: Command) -> io::Result<Vec<(String, u64, String)>> {
    let mut out: Vec<(String, u64, String, usize)> = vec![];
    records(c, 0, |rec| {
        if rec.first() == Some(&0x1e) {
            let s = String::from_utf8_lossy(&rec[1..]);
            let f: Vec<&str> = s.splitn(5, '\x1f').collect();
            if let [hash, time, author, date, body] = f[..] {
                let text = format!(
                    "commit {} · {author} · {date}\n{}",
                    &hash[..hash.len().min(7)],
                    body.trim_end()
                );
                let time = time.split(' ').next().unwrap_or_default();
                out.push((hash.to_string(), time.parse().unwrap_or(0), text, 0));
            }
            return true;
        }
        if let Some(last) = out.last_mut().filter(|l| l.3 < 200) {
            let name = String::from_utf8_lossy(rec);
            let name = name.trim_start_matches('\n');
            if !name.is_empty() {
                last.2.push('\n');
                last.2.push_str(name);
                last.3 += 1;
            }
        }
        true
    })?;
    Ok(out
        .into_iter()
        .map(|(h, t, text, _)| (h, t, text))
        .collect())
}

/// HEAD's commit id at `root`, and whether `old` is an ancestor of it (history only grew).
pub fn head(root: &Path, old: Option<&str>) -> Option<(String, bool)> {
    let vcs = crate::vcs::of(root);
    let now = vcs.commit_id(root, "HEAD")?;
    let grew = old.is_some_and(|old| vcs.grew(root, old, &now));
    Some((now, grew))
}

/// Whether git has `old` as an ancestor of `now`.
pub(crate) fn git_grew(root: &Path, old: &str, now: &str) -> bool {
    let mut c = git(root);
    c.args(["merge-base", "--is-ancestor", old, now])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::git::output(c).is_some_and(|o| o.status.success())
}

/// The store's key of a commit of the repository at `root`: not a path on disk, so no folder
/// counts it as a file. `None` back from `from_key` for any other key.
pub fn key(root: &Path, hash: &str) -> String {
    format!("git:{}", path(root, Some(hash)).display())
}

/// The last segment of the store's key of a commit's changes, after the commit's own.
pub const CHANGES: &str = "@changes";

/// The store's key of the text of what a commit changed: below the commit's, so whatever
/// takes the commit away takes it too.
pub fn changes_key(root: &Path, hash: &str) -> String {
    format!("{}{}{CHANGES}", key(root, hash), std::path::MAIN_SEPARATOR)
}

/// The history path a store key names: a commit's changes go to the commit.
pub fn from_key(key: &str) -> Option<PathBuf> {
    let k = key.strip_prefix("git:")?;
    let k = k.strip_suffix(CHANGES).map_or(k, |k| k.trim_end_matches(['/', '\\']));
    Some(PathBuf::from(k))
}

/// Bytes of one commit's changes kept for search at most; the rest of it is left out.
pub const CHANGE_MOST: usize = 64 << 10;
/// Bytes of a repository's changes kept for search at most.
pub const CHANGES_MOST: usize = 64 << 20;

/// What the commits of `root` after `since` (all when `None`, at most `max`) changed, for the
/// store: (id, time, text), the text starting with which commit it is, then its diff, at most
/// `CHANGE_MOST` of each and `CHANGES_MOST` in all. git (Jujutsu through its git) and Mercurial.
pub fn changes_for_search(root: &Path, head: &str, since: Option<&str>, max: usize) -> io::Result<Vec<(String, u64, String)>> {
    let c = changes_log(
        root,
        head,
        since,
        max,
        "--format=%x1e%H%x1f%at%x1f%an%x1f%ad",
        r"\x1e{node}\x1f{word(0, date|hgdate)}\x1f{author|person}\x1f{date|shortdate}\n",
        None,
    )?;
    let (mut out, mut total): (Vec<(String, u64, String)>, usize) = (vec![], 0);
    records_within(c, b'\n', NAMES_BUDGET * 4, |line| {
        if let Some(head) = line.strip_prefix(b"\x1e") {
            let s = String::from_utf8_lossy(head);
            let f: Vec<&str> = s.splitn(4, '\x1f').collect();
            if let [hash, time, author, date] = f[..] {
                let text = format!("commit {} · {author} · {date} · changes\n", &hash[..hash.len().min(7)]);
                total += text.len();
                out.push((hash.to_string(), time.parse().unwrap_or(0), text));
            }
            return total < CHANGES_MOST;
        }
        if let Some(last) = out.last_mut().filter(|l| l.2.len() < CHANGE_MOST) {
            let room = CHANGE_MOST - last.2.len();
            let s = String::from_utf8_lossy(&line[..line.len().min(room)]);
            total += s.len() + 1;
            last.2.push_str(&s);
            last.2.push('\n');
        }
        total < CHANGES_MOST
    })?;
    Ok(out)
}

/// What `changes_for_search` would keep of the commits of `root`, said before it is turned on:
/// (commits, bytes), from git's (or hg's) count of the lines each changed.
pub fn changes_cost(root: &Path, max: usize) -> (usize, u64) {
    let c = if is_hg(root) {
        // `{diffstat}`: `3: +10/-2`, read below as git's line is.
        let Ok(mut c) = crate::vcs::hg_log(root, ".", None, max) else { return (0, 0) };
        c.args(["-T", r"\x1e\n{diffstat}\n"]);
        c
    } else {
        let mut c = git(root);
        c.args(["log", "--shortstat", "--no-renames", "--format=%x1e", "-n", &max.to_string(), "HEAD", "--"]);
        c
    };
    let (mut commits, mut bytes, mut this) = (0usize, 0u64, 0u64);
    let _ = records_within(c, b'\n', NAMES_BUDGET, |line| {
        if line.starts_with(b"\x1e") {
            bytes += this.min(CHANGE_MOST as u64);
            this = 200;
            commits += 1;
            return true;
        }
        // ` 3 files changed, 10 insertions(+), 2 deletions(-)`: some 80 bytes a line with its
        // context and headers (57 to 124 measured in real repositories).
        let s = String::from_utf8_lossy(line);
        let lines: u64 = match s.split_once(": ") {
            Some((_, hg)) => hg.split('/').filter_map(|p| p.trim_start_matches(['+', '-']).trim().parse::<u64>().ok()).sum(),
            None => s.split(',').skip(1).filter_map(|p| p.split_whitespace().next()?.parse::<u64>().ok()).sum(),
        };
        this += lines * 80;
        true
    });
    bytes += this.min(CHANGE_MOST as u64);
    (commits, bytes.min(CHANGES_MOST as u64))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A program that prints a line and then nothing is ended once it has been quiet for the
    /// limit; one that is told to stop is not counted as late.
    #[cfg(unix)]
    #[test]
    fn a_quiet_program_is_ended() {
        let run = |limit| {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", "echo one; sleep 600"]);
            crate::tools::own_group(&mut c);
            let mut child = c.stdout(Stdio::piped()).spawn().unwrap();
            let start = std::time::Instant::now();
            let last = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let mut out = BufReader::new(Ticking { r: child.stdout.take().unwrap(), start, last: last.clone() });
            // Read before the watch starts, so a slow machine cannot make it quiet too soon.
            let mut line = String::new();
            out.read_line(&mut line).unwrap();
            assert_eq!(line, "one\n");
            let (done, watch) = quiet_watch(child, start, last, limit);
            (out, done, watch)
        };
        let (mut out, _done, watch) = run(Duration::from_secs(1));
        // Ended, so its output ends (the sleep in its group too, or this would wait 600 s).
        let mut rest = vec![];
        out.read_to_end(&mut rest).unwrap();
        assert!(watch.join().unwrap(), "ended by the limit");
        let (_out, done, watch) = run(crate::test_limit(Duration::from_secs(60)));
        drop(done);
        assert!(!watch.join().unwrap(), "told to stop");
    }

    /// Only a read under way counts as the program's silence: between reads (while what was
    /// read is written to a slow disk) the watch sees no silence, however long that takes.
    #[test]
    fn our_own_writing_is_not_silence() {
        let last = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let load = |l: &Arc<std::sync::atomic::AtomicU64>| l.load(std::sync::atomic::Ordering::Relaxed);
        let hour = Duration::from_secs(3600);
        assert_eq!(quiet(hour, load(&last)), hour, "waiting from the start");
        // The inner read sees the wait noted while it is under way.
        struct Peek(Arc<std::sync::atomic::AtomicU64>);
        impl Read for Peek {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert_ne!(self.0.load(std::sync::atomic::Ordering::Relaxed), NOT_WAITING, "a read under way is waiting");
                buf[0] = b'x';
                Ok(1)
            }
        }
        let mut t = Ticking { r: Peek(last.clone()), start: std::time::Instant::now(), last: last.clone() };
        assert_eq!(t.read(&mut [0u8; 4]).unwrap(), 1);
        assert_eq!(quiet(hour, load(&last)), Duration::ZERO, "an hour after the read, nothing is waiting");
    }

    /// A record longer than any line worth keeping (a diff line of a file without line
    /// breaks) is cut at `RECORD_MOST`, the rest passed over, and the records after it read.
    #[cfg(unix)]
    #[test]
    fn a_giant_record_is_cut_not_held() {
        // A file read by `cat`, not a shell pipeline: OpenBSD's tools made it differently.
        let f = std::env::temp_dir().join(format!("coxswain-giant-record-{}", std::process::id()));
        let mut data = vec![b'a'; 3_000_000];
        data.extend_from_slice(b"\nb\n");
        std::fs::write(&f, data).unwrap();
        let mut c = Command::new("cat");
        c.arg(&f);
        let mut got = vec![];
        let cut = records_within(c, b'\n', Duration::from_secs(30), |r| {
            got.push(r.to_vec());
            true
        })
        .unwrap();
        let _ = std::fs::remove_file(&f);
        assert!(!cut);
        assert_eq!(got.len(), 2);
        assert!(got[0].len() == RECORD_MOST && got[0].iter().all(|&b| b == b'a'));
        assert_eq!(got[1], b"b");
    }

    /// What is copied out of a commit keeps the ACL entries its folder hands down (ZFS, #2100).
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn what_comes_out_of_a_commit_keeps_what_its_folder_hands_down() {
        let Some((_kept, into)) = crate::fs::hands_down("out-of-history") else { return };
        let Some(d) = repo("copy-acl") else { return };
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/plain"), "a").unwrap();
        std::fs::write(d.join("sub/run.sh"), "a").unwrap();
        std::fs::set_permissions(d.join("sub/run.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert!(crate::tools::command("git").arg("-C").arg(&d).args(["add", "-A"]).status().unwrap().success());
        commit_as(&d, "me", 1_700_000_000, "one");
        let rev = rev_oid(&d, "HEAD").unwrap();
        copy_out(&split(&path(&d.join("sub"), Some(&rev))).unwrap(), &into).unwrap();
        let (all, lost) = crate::fs::lost_entries(&into);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!((all, lost), (3, vec![]));
    }

    /// A folder copied out of a commit has the files whose names are no text too, each with its
    /// own contents.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_folder_copied_out_keeps_names_that_are_no_text() {
        use std::os::unix::ffi::OsStrExt;
        let Some(d) = repo("copy-odd") else { return };
        let names = [std::ffi::OsStr::from_bytes(b"a\xffb"), std::ffi::OsStr::new("a\u{FFFD}b")];
        std::fs::create_dir_all(d.join("sub").join(names[0])).unwrap();
        std::fs::write(d.join("sub").join(names[0]).join("in"), "in").unwrap();
        std::fs::write(d.join("sub").join(names[1]), "like").unwrap();
        std::fs::write(d.join("sub/c").with_file_name(std::ffi::OsStr::from_bytes(b"c\xff")), "odd").unwrap();
        assert!(crate::tools::command("git").arg("-C").arg(&d).args(["add", "-A"]).status().unwrap().success());
        commit_as(&d, "me", 1_700_000_000, "one");
        let rev = rev_oid(&d, "HEAD").unwrap();
        for target in [d.clone(), d.join("sub")] {
            let at = split(&path(&target, Some(&rev))).unwrap();
            assert_eq!(measure(&at).unwrap(), (9, 3));
            let out = d.join("out");
            std::fs::create_dir_all(&out).unwrap();
            let to = copy_out(&at, &out).unwrap();
            let to = if target == d { to.join("sub") } else { to };
            assert_eq!(std::fs::read(to.join(names[0]).join("in")).unwrap(), b"in");
            assert_eq!(std::fs::read(to.join(names[1])).unwrap(), b"like");
            assert_eq!(std::fs::read(to.join(std::ffi::OsStr::from_bytes(b"c\xff"))).unwrap(), b"odd");
            std::fs::remove_dir_all(&out).unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A read cut short, by its budget or its reader, ends what the program started too.
    #[cfg(unix)]
    #[test]
    fn a_read_cut_short_ends_the_programs_own_children() {
        for (budget, enough) in [(crate::test_limit(Duration::from_secs(2)), false), (crate::test_limit(Duration::from_secs(60)), true)] {
            let mut c = Command::new("sh");
            // The child holds no pipe of ours: only the group's end reaches it.
            c.args(["-c", "sleep 600 > /dev/null 2>&1 & echo $!; wait"]);
            let mut child = 0;
            let cut = records_within(c, b'\n', budget, |r| {
                child = String::from_utf8_lossy(r).trim().parse().unwrap();
                !enough
            })
            .unwrap();
            assert!(cut && child > 0);
            let gone = std::time::Instant::now();
            while unsafe { libc::kill(child, 0) } == 0 {
                assert!(gone.elapsed() < crate::test_limit(Duration::from_secs(10)), "still there");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// A repository made with the git CLI, or `None` when there is no git.
    pub(crate) fn repo(name: &str) -> Option<PathBuf> {
        let d =
            std::env::temp_dir().join(format!("coxswain-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).ok()?;
        crate::tools::command("git")
            .arg("-C")
            .arg(&d)
            .args(["init", "-q", "-b", "main"])
            .status()
            .ok()
            .filter(|s| s.success())?;
        Some(d)
    }

    pub(crate) fn commit_as(d: &Path, who: &str, when: u64, msg: &str) {
        let date = format!("{when} +0000");
        let ok = crate::tools::command("git")
            .arg("-C")
            .arg(d)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                &format!("user.name={who}"),
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-a",
                "-m",
                msg,
            ])
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .status()
            .unwrap();
        assert!(ok.success());
    }

    pub(crate) fn add(d: &Path) {
        assert!(
            crate::tools::command("git")
                .arg("-C")
                .arg(d)
                .args(["add", "-A"])
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn history_paths_split_and_build() {
        let d = std::env::temp_dir().join(format!("coxswain-history-split-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/main.rs"), "").unwrap();
        let p = path(&d.join("src/main.rs"), Some("0123456789abcdef0123"));
        assert_eq!(p, d.join("src/main.rs/@history/0123456789ab"));
        let at = split(&p.join("deep/x.rs")).unwrap();
        assert_eq!(
            (at.target, at.base, at.commit.as_deref(), at.inner.as_str()),
            (
                d.join("src/main.rs"),
                d.join("src"),
                Some("0123456789ab"),
                "deep/x.rs"
            )
        );
        let at = split(&path(&d.join("src"), None)).unwrap();
        assert_eq!((at.base, at.commit), (d.join("src"), None));
        assert!(split(&d.join("src/@history/not-a-commit")).is_none());
        assert!(split(&d.join("src/@history/0123456789ab/../../x")).is_none());
        assert!(
            split(&d.join("gone/@history")).is_none(),
            "the target must be there"
        );
        assert!(split(&d.join("src")).is_none());
        // A real folder of that name is just a folder.
        std::fs::create_dir_all(d.join("src/@history")).unwrap();
        assert!(split(&d.join("src/@history")).is_none());
        assert!(is_history(&p) && !is_history(&d));
        assert_eq!(
            from_key(&key(&d, "abcdef0123456789")),
            Some(d.join("@history/abcdef012345"))
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn history_lists_commits_trees_files_and_copies_out() {
        let Some(d) = repo("tree") else { return };
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("src/main.rs"), "one\n").unwrap();
        std::fs::write(d.join("src/deep/a b.txt"), "deep\n").unwrap();
        std::fs::write(d.join("README"), "hi\n").unwrap();
        add(&d);
        commit_as(&d, "Ada", 1_700_000_000, "First: the start");
        std::fs::write(d.join("src/main.rs"), "two\n").unwrap();
        commit_as(&d, "Bob", 1_700_100_000, "Second/with a slash\n\nThe body.");
        std::fs::write(d.join("README"), "hello\n").unwrap();
        commit_as(&d, "Cy", 1_700_200_000, "Third");

        // The commits of a file, newest first, and `..` back to its folder.
        let file = d.join("src/main.rs");
        let list = crate::fs::list(&path(&file, None), true).unwrap();
        let names: Vec<_> = list
            .iter()
            .map(|e| e.name.split_once(' ').map_or(e.name.as_str(), |n| n.1))
            .collect();
        assert_eq!(names, ["..", "Second∕with a slash", "First: the start"]);
        assert_eq!(list[0].path, d.join("src"));
        assert_eq!(list[2].modified, 1_700_000_000);
        // The folder at the first commit: the file's folder as it was then.
        let at_first = list[2].path.clone();
        let tree = crate::fs::list(&at_first, true).unwrap();
        let names: Vec<_> = tree
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir, e.size))
            .collect();
        assert_eq!(
            names,
            [("..", true, 0), ("deep", true, 0), ("main.rs", false, 4)]
        );
        assert_eq!(tree[0].path, path(&file, None));
        let deep = crate::fs::list(&at_first.join("deep"), true).unwrap();
        assert_eq!(deep[1].name, "a b.txt");
        assert!(crate::fs::list(&at_first.join("nothing"), true).is_err());

        // The file then, and what that commit changed in it.
        let at = split(&at_first.join("main.rs")).unwrap();
        assert_eq!(read(&at, 100).unwrap(), (b"one\n".to_vec(), false));
        assert_eq!(read(&at, 2).unwrap(), (b"on".to_vec(), true));
        let copy = peek(&at_first.join("main.rs")).unwrap();
        assert_eq!(
            (
                copy.file_name().unwrap().to_str(),
                std::fs::read_to_string(&copy).unwrap().as_str()
            ),
            (Some("main.rs"), "one\n")
        );
        assert!(peek(&at_first).is_err(), "a folder has no copy to look at");
        let second = split(&list[1].path.join("main.rs")).unwrap();
        assert!(diff(&second).unwrap().contains("-one\n+two"));

        // Copied out: a file, a folder, and the whole folder of a commit; never over a file.
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        assert_eq!(
            crate::fs::copy(&at_first.join("main.rs"), &out).unwrap(),
            out.join("main.rs")
        );
        assert_eq!(
            std::fs::read_to_string(out.join("main.rs")).unwrap(),
            "one\n"
        );
        let mtime = std::fs::metadata(out.join("main.rs"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            mtime,
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
            "the commit's time, not now"
        );
        assert!(
            crate::fs::copy(&at_first.join("main.rs"), &out).is_err(),
            "it is there now"
        );
        crate::fs::copy(&at_first.join("deep"), &out).unwrap();
        assert_eq!(
            std::fs::read_to_string(out.join("deep/a b.txt")).unwrap(),
            "deep\n"
        );
        let whole = crate::fs::copy(&at_first, &out).unwrap();
        assert!(whole.join("deep/a b.txt").is_file() && whole.join("main.rs").is_file());
        let when = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(
            (when(&whole), when(&whole.join("deep"))),
            (mtime, mtime),
            "folders have the commit's time too"
        );

        // Read-only: nothing goes in, nothing is made or taken out there.
        assert!(crate::fs::copy(&d.join("README"), &at_first).is_err());
        assert!(crate::fs::mkdir(&at_first.join("new")).is_err());
        assert!(crate::fs::delete(&at_first.join("main.rs")).is_err());
        assert!(crate::fs::rename(&at_first.join("main.rs"), &out.join("x")).is_err());
        assert!(!d.join("src/main.rs/@history").exists() && !d.join("src/@history").exists());

        // Renamed: the file's history goes on past the rename.
        std::fs::rename(d.join("src/main.rs"), d.join("src/app.rs")).unwrap();
        add(&d);
        commit_as(&d, "Dee", 1_700_300_000, "Renamed");
        let list = crate::fs::list(&path(&d.join("src/app.rs"), None), true).unwrap();
        let names: Vec<_> = list
            .iter()
            .map(|e| e.name.split_once(' ').map_or(e.name.as_str(), |n| n.1))
            .collect();
        assert_eq!(
            names,
            ["..", "Renamed", "Second∕with a slash", "First: the start"]
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn history_last_commit_per_entry_one_walk_cached() {
        let Some(d) = repo("last") else { return };
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/a.rs"), "a").unwrap();
        std::fs::write(d.join("README"), "r").unwrap();
        add(&d);
        commit_as(&d, "Ada", 1_700_000_000, "start");
        std::fs::write(d.join("src/a.rs"), "aa").unwrap();
        commit_as(&d, "Bob", 1_700_100_000, "change a");
        std::fs::write(d.join("untracked"), "u").unwrap();

        let l = last_changes(&d).unwrap();
        assert_eq!(
            l["src"].as_ref().map(|c| (c.author.as_str(), c.time)),
            Some(("Bob", 1_700_100_000)),
            "a folder takes its newest"
        );
        assert_eq!(
            l["README"].as_ref().map(|c| c.subject.as_str()),
            Some("start")
        );
        assert!(!l.contains_key("untracked"), "git does not track it");
        assert!(
            Arc::ptr_eq(&l, &last_changes(&d).unwrap()),
            "the same HEAD: from the cache"
        );
        let src = last_changes(&d.join("src")).unwrap();
        assert_eq!(src["a.rs"].as_ref().unwrap().author, "Bob");

        // At a commit: as of then.
        let commits = crate::fs::list(&path(&d, None), true).unwrap();
        let first = &commits[2].path;
        let then = last_changes(&first.join("src")).unwrap();
        assert_eq!(then["a.rs"].as_ref().unwrap().author, "Ada");
        // The list of commits: each its own.
        let own = last_changes(&path(&d, None)).unwrap();
        assert_eq!(own[&commits[1].name].as_ref().unwrap().author, "Bob");

        // HEAD moves: walked again. The asker that has the map for a commit is not sent it again.
        let (head, _) = last_changes_since(&d, None, false).unwrap();
        assert_eq!(
            last_changes_since(&d, Some(&head), false).unwrap(),
            (head.clone(), None)
        );
        assert!(last_changes_cached(&d).is_some(), "walked before: kept");
        std::fs::write(d.join("README"), "rr").unwrap();
        commit_as(&d, "Cy", 1_700_200_000, "readme");
        assert!(
            last_changes_cached(&d).is_none(),
            "a new HEAD: not walked yet"
        );
        let (moved, l) = last_changes_since(&d, Some(&head), false).unwrap();
        assert!(moved != head && l.is_some());
        assert_eq!(
            last_changes(&d).unwrap()["README"].as_ref().unwrap().author,
            "Cy"
        );

        let mut entries = crate::fs::list(&d, true).unwrap();
        sort_by_last(&mut entries, &last_changes(&d).unwrap(), false);
        let names: Vec<_> = entries
            .iter()
            .map(|e| e.name.as_str())
            .filter(|n| *n != ".git")
            .collect();
        assert_eq!(names[..4], ["..", "src", "README", "untracked"]);
        assert!(last_changes(&std::env::temp_dir()).is_none_or(|l| l.is_empty()));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn history_for_the_search_store() {
        let Some(d) = repo("search") else { return };
        std::fs::write(d.join("engine.rs"), "x").unwrap();
        add(&d);
        commit_as(
            &d,
            "Ada",
            1_700_000_000,
            "Tune the rocket engine\n\nThrust was low.",
        );
        let (one, _) = head(&d, None).unwrap();
        std::fs::write(d.join("engine.rs"), "y").unwrap();
        commit_as(&d, "Bob", 1_700_100_000, "Fix the fuel valve");
        let (two, grew) = head(&d, Some(&one)).unwrap();
        assert!(grew);
        let all = for_search(&d, "HEAD", None, 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(
            all[1].2,
            format!(
                "commit {} · Ada · 2023-11-14\nTune the rocket engine\n\nThrust was low.\nengine.rs",
                &one[..7]
            )
        );
        let new = for_search(&d, "HEAD", Some(&one), 10).unwrap();
        assert_eq!((new.len(), new[0].0.as_str()), (1, two.as_str()));
        assert!(for_search(&d, "HEAD", Some(&two), 10).unwrap().is_empty());
        // A change to a function names it.
        std::fs::write(d.join("engine.rs"), "fn ignite() {\n    spark();\n}\n\nfn parse_config() {\n    a();\n}\n").unwrap();
        commit_as(&d, "Cy", 1_700_200_000, "Add the parser");
        std::fs::write(d.join("engine.rs"), "fn ignite() {\n    spark();\n}\n\nfn parse_config() {\n    b();\n}\n").unwrap();
        commit_as(&d, "Di", 1_700_300_000, "Read the new key");
        let all = for_search(&d, "HEAD", None, 10).unwrap();
        assert!(all[0].2.ends_with("\nChanged functions: fn parse_config"), "{}", all[0].2);
        assert!(all[1].2.contains("Changed functions: fn ignite, fn parse_config"), "{}", all[1].2);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A repository's config names a "gpg" to run on every commit shown: it never runs.
    #[cfg(unix)]
    #[test]
    fn history_never_runs_programs_from_the_repository_config() {
        let Some(d) = repo("config") else { return };
        std::fs::write(d.join("a.txt"), "a\n").unwrap();
        add(&d);
        commit_as(&d, "Ada", 1_700_000_000, "one");
        let (fake, mark) = (d.join("fake-gpg"), d.join("ran"));
        crate::test_script(&fake, format!("#!/bin/sh\ntouch '{}'\nexit 0\n", mark.display()));
        std::fs::write(
            d.join(".git/config"),
            format!(
                "[log]\n\tshowSignature = true\n[gpg]\n\tprogram = {}\n[core]\n\tfsmonitor = {}\n",
                fake.display(),
                fake.display()
            ),
        )
        .unwrap();
        let at = split(&path(&d.join("a.txt"), None)).unwrap();
        assert_eq!(list(&path(&d.join("a.txt"), None), &at).unwrap().len(), 2);
        let commit = graph_log(&split(&path(&d, None)).unwrap(), 10).unwrap().0.remove(0);
        assert!(
            show(&d, &commit.hash).is_ok()
                && diff(&split(&path(&d.join("a.txt"), Some(&commit.hash)).join("a.txt")).unwrap())
                    .is_ok()
        );
        assert!(last_changes(&d).is_some() && for_search(&d, "HEAD", None, 10).is_ok());
        assert!(!mark.exists(), "the repository's gpg.program ran");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A Jujutsu repository with no `.git`, its commits in the git store below `.jj`, whose
    /// config names a clean filter for every file: line history never runs it.
    #[cfg(unix)]
    #[test]
    fn history_never_runs_filters_from_a_jujutsu_store() {
        let Some(d) = repo("jjstore") else { return };
        std::fs::write(d.join("a.txt"), "a\n").unwrap();
        add(&d);
        commit_as(&d, "Ada", 1_700_000_000, "one");
        // The layout `jj git init` makes: `.jj/repo/store/git_target` names the store.
        let store = d.join(".jj/repo/store");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::rename(d.join(".git"), store.join("git")).unwrap();
        std::fs::write(store.join("git_target"), "git").unwrap();
        assert!(crate::vcs::jj_store(&d).is_some());
        let (fake, mark) = (d.join("fake-filter"), d.join("ran"));
        crate::test_script(&fake, format!("#!/bin/sh\ntouch '{}'\ncat\n", mark.display()));
        let config = store.join("git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str(&format!("[filter \"x\"]\n\tclean = {}\n", fake.display()));
        std::fs::write(&config, text).unwrap();
        std::fs::write(d.join(".gitattributes"), "* filter=x\n").unwrap();
        std::fs::write(d.join("a.txt"), "a\nb\n").unwrap();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let b = crate::blame::blame(&d.join("a.txt"), &stop).unwrap();
        assert_eq!(b.lines.len(), 2);
        assert!(!mark.exists(), "the store's clean filter ran");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Such a Jujutsu repository inside a git repository whose config names a clean filter:
    /// the git status and diff (which find the outer `.git`) and line history (which uses the
    /// store) each turn off the filters of the repository they run in.
    #[cfg(unix)]
    #[test]
    fn history_never_runs_filters_around_a_jujutsu_store() {
        let Some(d) = repo("jjouter") else { return };
        let inner = d.join("inner");
        std::fs::create_dir(&inner).unwrap();
        std::fs::write(inner.join("a.txt"), "a\n").unwrap();
        add(&d);
        commit_as(&d, "Ada", 1_700_000_000, "outer");
        // The store: a repository of its own, made beside and moved below `.jj`.
        let Some(s) = repo("jjouter-store") else { return };
        std::fs::write(s.join("a.txt"), "a\n").unwrap();
        add(&s);
        commit_as(&s, "Ada", 1_700_000_000, "inner");
        let store = inner.join(".jj/repo/store");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::rename(s.join(".git"), store.join("git")).unwrap();
        std::fs::remove_dir_all(&s).unwrap();
        std::fs::write(store.join("git_target"), "git").unwrap();
        let (fake, mark) = (d.join("fake-filter"), d.join("ran"));
        crate::test_script(&fake, format!("#!/bin/sh\ntouch '{}'\ncat\n", mark.display()));
        let config = d.join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str(&format!("[filter \"x\"]\n\tclean = {}\n", fake.display()));
        std::fs::write(&config, text).unwrap();
        std::fs::write(d.join(".gitattributes"), "* filter=x\n").unwrap();
        std::fs::write(inner.join(".gitattributes"), "* filter=x\n").unwrap();
        std::fs::write(inner.join("a.txt"), "a\nb\n").unwrap();
        let _ = crate::git::Status::read_git(&inner);
        let mut c = crate::git::command(&inner);
        c.args(["diff", "HEAD", "--", "a.txt"]);
        let _ = crate::git::output(c);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let _ = crate::blame::blame(&inner.join("a.txt"), &stop);
        assert!(!mark.exists(), "the outer repository's clean filter ran");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A made-up tree with a link `a` to a folder outside and a folder `a` of the same name,
    /// and `.git` folders (also spelt as Windows reads them): copied out, nothing is written
    /// through the link, and no `.git`.
    #[cfg(unix)]
    #[test]
    fn history_copy_out_never_writes_through_a_link() {
        let Some(d) = repo("link") else { return };
        let outside = d.join("outside");
        std::fs::create_dir(&outside).unwrap();
        let git_in = |args: &[&str], input: &str| {
            let mut c = crate::tools::command("git");
            c.arg("-C")
                .arg(&d)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            let mut child = c.spawn().unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout)
                .unwrap()
                .trim()
                .to_string()
        };
        let blob = git_in(&["hash-object", "-w", "--stdin"], "evil\n");
        let link = git_in(
            &["hash-object", "-w", "--stdin"],
            &outside.to_string_lossy(),
        );
        let sub = git_in(&["mktree"], &format!("100644 blob {blob}\tevil\n"));
        let tree = git_in(
            &["mktree"],
            &format!(
                "120000 blob {link}\ta\n040000 tree {sub}\ta\n040000 tree {sub}\t.git\n100644 blob {blob}\tok\n"
            ),
        );
        let commit = git_in(
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit-tree",
                &tree,
                "-m",
                "x",
            ],
            "",
        );
        let dest = d.join("dest");
        std::fs::create_dir(&dest).unwrap();
        let at = At {
            target: d.clone(),
            base: d.clone(),
            commit: Some(commit),
            inner: String::new(),
            view: View::History,
            scope: Scope::Branch,
        };
        let _ = copy_out(&at, &dest);
        assert!(!outside.join("evil").exists(), "written through the link");
        assert!(
            std::fs::read_dir(&dest)
                .unwrap()
                .flatten()
                .all(|e| !e.path().join(".git").exists())
        );
        // `.git` as Windows would read other spellings of it: left out, the rest comes.
        let tree = git_in(
            &["mktree"],
            &format!(
                "040000 tree {sub}\t.GIT.\n040000 tree {sub}\tgit~1\n040000 tree {sub}\tsub\n100644 blob {blob}\tok\n"
            ),
        );
        let commit = git_in(
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit-tree",
                &tree,
                "-m",
                "y",
            ],
            "",
        );
        let out = copy_out(
            &At {
                commit: Some(commit),
                ..at
            },
            &dest,
        )
        .unwrap();
        assert!(out.join("ok").is_file() && out.join("sub/evil").is_file());
        for git in [".GIT.", "git~1"] {
            assert!(!out.join(git).exists(), "{git} was made");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A repository made by `git fast-import` from `stream`: any shape, quickly.
    fn import(name: &str, stream: &str) -> Option<PathBuf> {
        let d = repo(name)?;
        let mut c = crate::tools::command("git")
            .arg("-C")
            .arg(&d)
            .args(["fast-import", "--quiet"])
            .stdin(Stdio::piped())
            .spawn()
            .ok()?;
        c.stdin.take()?.write_all(stream.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success(), "fast-import");
        Some(d)
    }

    /// One commit of a fast-import stream on `branch`, with its parents as marks.
    fn mk(branch: &str, mark: usize, parents: &[usize]) -> String {
        let msg = format!("c{mark}");
        let mut s = format!(
            "commit {}\nmark :{mark}\ncommitter A <a@a> {} +0000\ndata {}\n{msg}\n",
            if branch.starts_with("refs/") { branch.to_string() } else { format!("refs/heads/{branch}") },
            1_700_000_000 + mark,
            msg.len()
        );
        for (i, p) in parents.iter().enumerate() {
            s += &format!("{} :{p}\n", if i == 0 { "from" } else { "merge" });
        }
        s + &format!("M 644 inline f{mark}\ndata 1\nx\n\n")
    }

    fn graph_of(dir: &Path) -> (Vec<Entry>, Vec<String>) {
        let entries = crate::fs::list(dir, true).unwrap();
        let rows = graph(dir, 0, entries.len());
        let w = rows.iter().map(|r| r.width()).max().unwrap_or(1);
        let text = rows
            .iter()
            .zip(&entries[1..])
            .map(|(r, e)| {
                assert!(e.path.ends_with(&r.id));
                format!("{} {}", crate::graph::boxes(r, w).trim_end(), &e.name[8..])
            })
            .collect();
        (entries, text)
    }

    #[test]
    fn history_graph_of_merges_and_branches() {
        // main: 1, 2, then 4 merges side's 3; feat: 5 on 2.
        let stream = [
            mk("main", 1, &[]),
            mk("main", 2, &[1]),
            mk("side", 3, &[1]),
            mk("main", 4, &[2, 3]),
            mk("feat", 5, &[2]),
        ]
        .concat();
        let Some(d) = import("graph", &stream) else {
            return;
        };
        let (_, rows) = graph_of(&path(&d, None));
        assert_eq!(rows, ["●─╮ c4", "│ ● c3", "● │ c2", "●─╯ c1"]);
        let all = path_in(&d, Scope::All, None);
        let (entries, rows) = graph_of(&all);
        assert_eq!(rows, ["● c5", "│ ●─╮ c4", "│ │ ● c3", "●─╯ │ c2", "●───╯ c1"]);
        // The tips are named, HEAD's first; a commit of the list leads into the folder at it.
        let tips = graph(&all, 0, 2);
        assert_eq!((tips[0].refs.clone(), tips[1].refs.clone()), (vec!["feat".to_string()], vec!["HEAD -> main".to_string()]));
        let at = split(&entries[1].path).unwrap();
        assert_eq!((at.scope, at.commit.is_some()), (Scope::All, true));
        assert!(crate::fs::list(&entries[1].path, true).unwrap().iter().any(|e| e.name == "f5"));
        assert_eq!(crate::fs::list(&entries[1].path, true).unwrap()[0].path, all);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn history_against_upstream() {
        // main: 1, 2, 3; origin/main: 1, 2, 4 (fetched, not merged).
        let stream = [
            mk("main", 1, &[]),
            mk("main", 2, &[1]),
            mk("main", 3, &[2]),
            mk("refs/remotes/origin/main", 4, &[2]),
        ]
        .concat();
        let Some(d) = import("upstream", &stream) else {
            return;
        };
        let list = path_in(&d, Scope::Upstream, None);
        // No upstream yet: said so, and nothing listed.
        let err = crate::fs::list(&list, true).unwrap_err().to_string();
        assert_eq!(err, crate::t!("history.no_upstream"));
        let git = |args: &[&str]| assert!(crate::tools::command("git").arg("-C").arg(&d).args(args).status().unwrap().success());
        git(&["remote", "add", "origin", "/nowhere/rocket.git"]);
        git(&["config", "branch.main.remote", "origin"]);
        git(&["config", "branch.main.merge", "refs/heads/main"]);
        let entries = crate::fs::list(&list, true).unwrap();
        let rows = graph(&list, 0, 2);
        let sides: Vec<_> = rows.iter().map(|r| r.side).collect();
        assert_eq!(entries.len(), 3);
        assert_eq!(sides, [Some(crate::graph::Side::Behind), Some(crate::graph::Side::Ahead)]);
        assert!(entries[1].name.ends_with("c4") && entries[2].name.ends_with("c3"));
        assert_eq!(split(&entries[1].path).unwrap().scope, Scope::Upstream);
        let line = upstream_line(&d).unwrap();
        assert!(line.contains("origin/main") && line.contains(&crate::t!("git.facts_never_fetched")), "{line}");
        // Never a fetch: the remote is nowhere, and nothing asked it.
        assert!(!d.join(".git/FETCH_HEAD").exists());
        // Its switch leads there and back.
        assert_eq!(switch_scope(&d, &d, Scope::Upstream), Some(list.clone()));
        assert_eq!(switch_scope(&list, &d, Scope::Upstream), Some(path(&d, None)));
        assert_eq!(switch_scope(&list, &d, Scope::All), Some(path_in(&d, Scope::All, None)));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn history_graph_of_many_branches() {
        let mut stream = mk("main", 1, &[]);
        for i in 2..=300 {
            stream += &mk(&format!("b{i}"), i, &[1]);
        }
        let Some(d) = import("many-branches", &stream) else {
            return;
        };
        let all = path_in(&d, Scope::All, None);
        let n = crate::fs::list(&all, true).unwrap().len() - 1;
        assert_eq!(n, 300);
        let rows = graph(&all, 0, n);
        // Every tip in a lane of its own, all meeting at 1.
        assert_eq!(rows[n - 1].up.len(), 299);
        assert!(rows[n - 1].up.iter().all(|&(_, to)| to == rows[n - 1].node));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn history_graph_of_100k_commits_is_quick() {
        let mut stream = String::new();
        for i in 1..=100_000 {
            stream += &format!(
                "commit refs/heads/main\nmark :{i}\ncommitter A <a@a> {} +0000\ndata 1\nc\n{}M 644 inline f\ndata {}\n{i}\n\n",
                1_600_000_000 + i,
                if i > 1 { format!("from :{}\n", i - 1) } else { String::new() },
                i.to_string().len() + 1,
            );
        }
        let Some(d) = import("big", &stream) else {
            return;
        };
        let list = path_in(&d, Scope::All, None);
        // Quick = bounded work: 100 000 commits in, `MAX_COMMITS` listed.
        let n = crate::fs::list(&list, true).unwrap().len() - 1;
        assert_eq!(n, MAX_COMMITS);
        assert_eq!(graph(&list, n - 30, n).len(), 30);
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Timings on a big repository: `COXSWAIN_BIG_REPO=<path> cargo test -p coxswain-core --release history_timings -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn history_timings() {
    let Ok(root) = std::env::var("COXSWAIN_BIG_REPO") else {
        return;
    };
    let root = PathBuf::from(root);
    let time = |what: &str, f: &dyn Fn() -> usize| {
        let t = std::time::Instant::now();
        let n = f();
        println!(
            "{what}: {n} in {:.0} ms",
            t.elapsed().as_secs_f64() * 1000.0
        );
    };
    time("last commit, top folder", &|| {
        last_changes(&root).map_or(0, |l| l.values().filter(|v| v.is_some()).count())
    });
    time("last commit, top folder again (cache)", &|| {
        last_changes(&root).map_or(0, |l| l.len())
    });
    let sub = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir() && !p.ends_with(".git"))
        .unwrap();
    time("last commit, a subfolder", &|| {
        last_changes(&sub).map_or(0, |l| l.values().filter(|v| v.is_some()).count())
    });
    time("commits of the top folder", &|| {
        crate::fs::list(&path(&root, None), true).unwrap().len()
    });
    time("commits of a rarely changed file", &|| {
        crate::fs::list(&path(&root.join("LICENSE"), None), true)
            .unwrap()
            .len()
    });
    let commits = crate::fs::list(&path(&root, None), true).unwrap();
    time("the top folder at a commit", &|| {
        crate::fs::list(&commits[1000].path, true).unwrap().len()
    });
    time("last commit at a commit", &|| {
        last_changes(&commits[1000].path).map_or(0, |l| l.len())
    });
    time("for the search store, 2000", &|| {
        for_search(&root, "HEAD", None, 2000).unwrap().len()
    });
}

/// Only git's history has scopes: a Subversion or CVS working copy's has one.
#[cfg(test)]
#[test]
fn history_scopes_are_gits_only() {
    let d = std::env::temp_dir().join(format!("coxswain-history-scoped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for (dir, file) in [("svn/.svn", "wc.db"), ("cvs/CVS", "Entries"), ("git/.git", "HEAD")] {
        std::fs::create_dir_all(d.join(dir)).unwrap();
        std::fs::write(d.join(dir).join(file), "").unwrap();
    }
    assert!(!scoped(&d.join("svn")) && !scoped(&d.join("cvs")));
    assert!(scoped(&d.join("git")));
    let _ = std::fs::remove_dir_all(&d);
}
