//! A separate program as a plugin (#1203, #863 decision 2): the same contract as a WebAssembly
//! plugin's (`wit/preview.wit`), carried as JSON lines over the program's stdin and stdout. One
//! process is one session; `session::Live` drives it as it drives a sealed instance, and checks
//! every answer the same way.
//!
//! The wire (`docs/plugins/programs.md`): Coxswain writes one line per call, `{"call":"open",…}`;
//! the program answers with one line, `{"ok":…}` or `{"error":"…"}`. Before it answers it may ask
//! for a file: `{"size":0}` is answered `{"size":1234}` (or `null`), `{"read":[file,offset,length]}`
//! with `{"read":n}` and the n raw bytes after that line. The values are the `.wit`'s types in the
//! serde form of the Rust types `bindgen!` makes of them (`wasm::bindings`), so the two kinds
//! cannot drift apart.
//!
//! The process gets an empty environment, its own installed folder as its working folder, and
//! the three pipes and no other handle (on Windows through a handle list, `sandbox::windows`).
//! Unless the user trusts it, it runs in the system's sandbox (`sandbox`). Each call has its
//! deadline (a watchdog stops the process past it), the session a store of call time that only the user's input fills, the process
//! `MEMORY`, and one answer `MAX_ANSWER` of JSON. It is stopped by its own PID only, when the
//! session ends or a cap is passed; never a group, but on macOS the one made for a sandboxed
//! program and its helper (`sandbox::macos`).

use super::{Error, Limits, Usage};
use crate::preview::Files;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A program's memory: private memory on Linux and OpenBSD (`RLIMIT_DATA`, so a runtime's
/// reservations do not count), its address space on the other BSDs and illumos (`RLIMIT_AS`), a
/// job's limit on Windows, and its footprint, watched, on macOS, which enforces neither. On
/// Linux its anonymous and shared memory is watched too (`footprint`), as shared memory is not
/// private and the sandbox's refusals of it are not the only way to get some (#1826).
pub const MEMORY: u64 = 1 << 30;
/// The most handles a sandboxed program may hold open on Unix: each pipe or socket of its own
/// holds kernel memory no memory limit counts (#1826). A trusted one keeps the user's limit.
#[cfg(unix)]
const HANDLES: u64 = 64;
/// A program's main stack on Linux, its soft and hard limit, as most systems set its soft one:
/// stack memory is not data, so `RLIMIT_DATA` does not count it (#1826). A trusted program is
/// held to it too, and cannot raise it.
#[cfg(any(target_os = "linux", target_os = "android"))]
const STACK: u64 = 8 << 20;
/// One answer at most, as JSON: a 32 MiB tile written as numbers fits.
pub const MAX_ANSWER: u64 = 160 * 1024 * 1024;
/// What the program writes to stderr is kept up to this, its last part, for `coxswain --plugin
/// test` and the reason it ended.
const KEEP_ERR: usize = 64 * 1024;
/// How long the reason a program ended waits for its stderr to be read to its end.
const ERR_WAIT: Duration = Duration::from_millis(500);
/// The session's store of call time: this many calls' deadlines, filled again by the user's input.
const TANK_CALLS: u32 = 100;
/// How often the watchdog looks at a program's footprint (Linux, macOS).
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
const LOOK: Duration = Duration::from_millis(250);
/// The processor time a sandboxed program may take while no call runs, in calls' deadlines,
/// filled again by the user's input.
const IDLE_CALLS: u32 = 5;
/// How often a running call looks at its Stops (a sealed plugin looks at each tick).
const STOP_TICK: Duration = Duration::from_millis(50);

/// A program plugin, ready to start: its entry, opened, the folder it runs in, and whether it
/// runs in the system's sandbox (`sandbox`). On FreeBSD, illumos, Linux and Android the process
/// runs the very file opened (`fexecve`, on Linux `execveat`), so the copy whose hash trust
/// checked is the one that runs, and the program keeps that descriptor, open for reading only,
/// as a `#!` script's interpreter reads it; on Windows the file is open without sharing writes
/// or renames until it has started. macOS and OpenBSD run it by its path, which is looked at
/// just before and once more after (`by_path`).
#[derive(Debug, Clone)]
pub struct Program {
    pub entry: PathBuf,
    pub dir: PathBuf,
    file: Arc<std::fs::File>,
    /// The entry as it was opened, for where it is run by its path (`by_path`).
    #[cfg(unix)]
    opened: super::by_path::Opened,
    sandboxed: bool,
}

/// Whether a program is run by its path, as this system cannot run an open file.
#[cfg(unix)]
const BY_PATH: bool = !cfg!(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "illumos"));

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) use std::process::Child;
#[cfg(target_os = "macos")]
pub(super) use super::sandbox::Child;
#[cfg(windows)]
pub(super) use super::sandbox::windows::Child;

impl Program {
    /// The program `entry`, opened, to run in `dir`, in the sandbox when `sandboxed`.
    pub fn open(entry: PathBuf, dir: PathBuf, sandboxed: bool) -> std::io::Result<Program> {
        // Absolute: the program starts in `dir`, where a relative entry would not be found.
        let (entry, dir) = (std::path::absolute(entry)?, std::path::absolute(dir)?);
        // Never through a link. On Windows also with FILE_SHARE_READ alone: nothing writes,
        // renames or deletes it while it is open.
        #[cfg(not(windows))]
        let file = super::registry::open_entry(&entry)?;
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt as _;
            let f = std::fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x0020_0000).open(&entry)?;
            let t = f.metadata()?;
            if !t.is_file() || super::install::is_link(&t) {
                return Err(std::io::Error::other("not a plain file"));
            }
            f
        };
        #[cfg(unix)]
        let opened = super::by_path::Opened::new(&entry, &file)?;
        Ok(Program {
            entry,
            dir,
            file: Arc::new(file),
            #[cfg(unix)]
            opened,
            sandboxed,
        })
    }

    /// The installed program `m` names in `dir`, trusted or not (`--plugin test` of a folder):
    /// in the sandbox when this system can run one, as an untrusted program runs. None on a
    /// system that has no sandbox for programs.
    pub fn new(m: &super::manifest::Manifest, dir: &Path) -> Result<Program, String> {
        if !super::sandbox::HAS {
            return Err(crate::t!("plugins.untrusted", "name" => m.name));
        }
        if !super::registry::runnable(&m.entry, cfg!(windows)) {
            return Err(crate::t!("plugin.program_exe", "entry" => super::content::plain_error(&m.entry)));
        }
        Program::open(dir.join(&m.entry), dir.to_path_buf(), super::sandbox::ready().is_ok()).map_err(|e| format!("{}: {e}", m.entry))
    }

    /// Whether it runs in the system's sandbox.
    pub fn sandboxed(&self) -> bool {
        self.sandboxed
    }

    /// The program of an installed plugin, when it may run: the very copy the user trusted (its
    /// files hashed now, the entry from the file that will run), unsandboxed; any other in the
    /// system's sandbox, hashed only when some copy of it is trusted. Otherwise why not, for the preview to say: this system has no sandbox,
    /// or it cannot be set up here.
    pub fn of(c: &super::registry::Claim) -> Result<Program, String> {
        Program::of_in(c, crate::config::Config::path().as_deref())
    }

    /// `of`, with trust read from the config.toml at `config` (none: nothing is trusted).
    fn of_in(c: &super::registry::Claim, config: Option<&Path>) -> Result<Program, String> {
        // Nothing beside it that trust did not hash, trusted or in the sandbox, named so a stray
        // `.DS_Store` can be found.
        match super::registry::stray(&c.dir, &c.manifest.entry) {
            Ok(None) => {}
            Ok(Some(file)) => return Err(crate::t!("plugins.stray", "name" => c.manifest.name, "file" => super::content::plain_error(&file))),
            Err(e) => return Err(format!("{}: {e}", c.manifest.name)),
        }
        if let Some(p) = Program::trusted_in(c, config) {
            return Ok(p);
        }
        match super::sandbox::ready() {
            Ok(()) => {
                // As a trusted one: a plain entry in a plain folder. Not hashed: no answer here
                // can lead out of the sandbox.
                let p = Program::new(&c.manifest, &c.dir)?;
                super::registry::plain(&c.manifest, &c.dir).map_err(|e| format!("{}: {e}", c.manifest.name))?;
                Ok(Program { sandboxed: true, ..p })
            }
            Err(why) if super::sandbox::HAS => Err(crate::t!("plugins.no_sandbox_here", "name" => c.manifest.name, "why" => why)),
            Err(_) => Err(crate::t!("plugins.untrusted", "name" => c.manifest.name)),
        }
    }

    /// The program, unsandboxed, when the user trusts this very copy.
    fn trusted_in(c: &super::registry::Claim, config: Option<&Path>) -> Option<Program> {
        let trusted = super::registry::trusted_in(config);
        if !trusted.iter().any(|t| t.id == c.manifest.id) {
            return None;
        }
        // The manifest hashed is the one in use: read once, and the same as the claim's.
        let toml = super::install::read_plain(&c.dir.join("plugin.toml"), super::manifest::MAX_BYTES).ok()?;
        if super::manifest::parse(&toml).ok().as_ref() != Some(&c.manifest) {
            return None;
        }
        let mut p = Program::new(&c.manifest, &c.dir).ok()?;
        p.sandboxed = false;
        let now = super::registry::fingerprint_of(&c.manifest, &c.dir, &toml, &p.file).ok()?;
        trusted.contains(&now).then_some(p)
    }

    /// The program started on `files`: its `open` (or `open-text`) and the calls after it share
    /// `limits.deadline` until `Process::deadline` is set.
    pub(super) fn start(&self, files: Files, limits: &Limits) -> Result<Process, Error> {
        self.start_stopped(files, limits, &[])
    }

    /// `start`, its every call stopped, the program with it, within a tick once one of `stops`
    /// is set (a Stop), as a sealed plugin's.
    pub(super) fn start_stopped(&self, files: Files, limits: &Limits, stops: &[Arc<AtomicBool>]) -> Result<Process, Error> {
        let (mut child, stdin, stdout, stderr) = self.spawn().map_err(|e| {
            Error::Load(if self.sandboxed { format!("the program cannot be started in its sandbox: {e}") } else { format!("the program cannot be started: {e}") })
        })?;
        let pid = child.id();
        let runs = crate::gentle::program_runs(child.id());
        let err = Arc::new(Mutex::new((Vec::new(), 0u64)));
        // The pipes are read and written by threads of their own, never joined: a child the
        // program started may hold them open after it is gone, and no call waits past its
        // deadline for them. stderr's last `KEEP_ERR` is kept, what came before it dropped, so the
        // program never blocks on it.
        let err_done = Arc::new((Mutex::new(false), Condvar::new()));
        let threads = (|| {
            let (err, done) = (err.clone(), err_done.clone());
            std::thread::Builder::new().name("plugin-stderr".into()).spawn(move || {
                drain(stderr, &err);
                *done.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
                done.1.notify_all();
            })?;
            Ok::<_, std::io::Error>((In::new(stdin)?, Out::new(stdout)?))
        })();
        let (stdin, stdout) = match threads {
            Ok(t) => t,
            Err(e) => {
                end(&mut child);
                return Err(Error::Load(e.to_string()));
            }
        };
        let child = Arc::new(Mutex::new(child));
        let watch = Arc::new(Watch { stops: stops.to_vec(), sandboxed: self.sandboxed, ..Watch::default() });
        watch.m.lock().unwrap_or_else(|e| e.into_inner()).idle = limits.deadline * IDLE_CALLS;
        let dog = {
            let (watch, child) = (watch.clone(), child.clone());
            std::thread::Builder::new().name("plugin-watchdog".into()).spawn(move || watch.run(&child, pid))
        };
        let dog = match dog {
            Ok(d) => d,
            Err(e) => {
                let mut c = child.lock().unwrap_or_else(|e| e.into_inner());
                end(&mut c);
                return Err(Error::Load(e.to_string()));
            }
        };
        Ok(Process {
            child,
            _runs: runs,
            stdin,
            stdout: BufReader::new(stdout),
            handed: super::handed::Handed::new(files),
            watch,
            dog: Some(dog),
            err,
            err_done,
            limits: limits.clone(),
            tank: limits.deadline * TANK_CALLS,
            dead: false,
            floor: Duration::ZERO,
            opening: Some(Instant::now() + limits.deadline),
            usage: Usage::default(),
        })
    }

    /// The process started, with its three pipes: an empty environment, its folder as its
    /// working folder, no other handle, held to `MEMORY`, and in the sandbox when `sandboxed`.
    #[cfg(windows)]
    fn spawn(&self) -> std::io::Result<(Child, std::fs::File, std::fs::File, std::fs::File)> {
        let s = super::sandbox::windows::spawn(&self.entry, &self.dir, MEMORY, self.sandboxed)?;
        Ok((s.child, s.stdin, s.stdout, s.stderr))
    }

    #[cfg(unix)]
    fn spawn(&self) -> std::io::Result<(Child, std::process::ChildStdin, ChildStdout, std::process::ChildStderr)> {
        #[cfg(target_os = "macos")]
        let mut c = if self.sandboxed { super::sandbox::command(&self.entry, &self.dir)? } else { Command::new(&self.entry) };
        #[cfg(not(target_os = "macos"))]
        let mut c = Command::new(&self.entry);
        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos", target_os = "openbsd")))]
        if self.sandboxed {
            return Err(std::io::Error::other("this system has no sandbox for programs"));
        }
        c.env_clear().current_dir(&self.dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "illumos"))]
        let (fd, arg0) = {
            use std::os::unix::ffi::OsStrExt as _;
            let name = self.entry.file_name().unwrap_or_default().as_bytes();
            (std::os::fd::AsRawFd::as_raw_fd(&*self.file), std::ffi::CString::new(name).map_err(std::io::Error::other)?)
        };
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let mut sandbox = if self.sandboxed { Some(super::sandbox::Prepared::new(&self.dir, fd)?) } else { None };
        #[cfg(target_os = "openbsd")]
        let (sandbox, arg0) = {
            use std::os::unix::ffi::OsStrExt as _;
            let arg0 = std::ffi::CString::new(self.entry.file_name().unwrap_or_default().as_bytes()).map_err(std::io::Error::other)?;
            (if self.sandboxed { Some(super::sandbox::Prepared::new(&self.dir, &self.entry)?) } else { None }, arg0)
        };
        let opened = self.opened.clone();
        #[cfg(target_os = "linux")]
        let parent = std::process::id();
        let sandboxed = self.sandboxed;
        // SAFETY: the closure runs in the child between fork and exec and calls only
        // async-signal-safe functions (setrlimit, fcntl, lseek, getrlimit, prctl, getppid, procctl, lstat, the
        // sandbox's system calls, execveat, fexecve), allocating nothing.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut c, move || {
                // First: its fallback reads the handle limit, which `limit_self` lowers.
                close_others();
                limit_self(sandboxed)?;
                // Stopped when Coxswain ends, however it ends: on Linux when the thread that
                // started it ends, which is why every program is started from one that lives as
                // long as Coxswain (`spawn`); FreeBSD's is the process's.
                #[cfg(target_os = "linux")]
                {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0);
                    if libc::getppid() as u32 != parent {
                        return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                    }
                }
                #[cfg(target_os = "freebsd")]
                {
                    let sig: libc::c_int = libc::SIGKILL;
                    libc::procctl(libc::P_PID, 0, libc::PROC_PDEATHSIG_CTL, (&raw const sig).cast_mut().cast());
                }
                // The file whose hash was checked, as near to its start as it can be asked.
                if BY_PATH {
                    opened.still()?;
                }
                // The file whose hash was checked, not whatever its path names by now; open in
                // the program, so a `#!` script's interpreter can read it as /dev/fd/n.
                #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "illumos"))]
                {
                    libc::fcntl(fd, libc::F_SETFD, 0);
                    // From its start: FreeBSD's /dev/fd/n shares this offset with a script's
                    // interpreter.
                    libc::lseek(fd, 0, libc::SEEK_SET);
                    #[cfg(target_os = "freebsd")]
                    if let Some(s) = &mut sandbox {
                        return Err(s.exec(&arg0));
                    }
                    #[cfg(target_os = "linux")]
                    if let Some(s) = &mut sandbox {
                        s.enter()?;
                    }
                    let argv = [arg0.as_ptr(), std::ptr::null()];
                    let envp: [*const libc::c_char; 1] = [std::ptr::null()];
                    // The system call itself: the sandbox's filter lets this one exec through.
                    #[cfg(target_os = "linux")]
                    libc::syscall(libc::SYS_execveat, fd, c"".as_ptr(), argv.as_ptr(), envp.as_ptr(), libc::AT_EMPTY_PATH);
                    #[cfg(not(target_os = "linux"))]
                    fexecve(fd, argv.as_ptr(), envp.as_ptr());
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(target_os = "openbsd")]
                if let Some(s) = &sandbox {
                    return Err(s.exec(&arg0));
                }
                #[allow(unreachable_code)]
                Ok(())
            });
        }
        let mut child = spawn(c).map_err(super::by_path::said)?;
        let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        // In the sandbox, through its helper (`sandbox::macos`).
        #[cfg(target_os = "macos")]
        let mut child = Child::new(child, self.sandboxed);
        // Its exec is done (on macOS in the sandbox, its helper's): swapped in between, it ends
        // before it is handed anything.
        if BY_PATH && let Err(e) = self.opened.still() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(super::by_path::said(e));
        }
        match pipes {
            (Some(i), Some(o), Some(e)) => Ok((child, i, o, e)),
            _ => {
                end(&mut child);
                Err(std::io::Error::other("no pipes"))
            }
        }
    }
}

/// `c` ended and reaped: by its own PID, what a trusted program started being its own; on macOS
/// and Windows as the sandbox's `Child` ends it. The watchdog kills once only: the call it cuts
/// short, or the session's end, comes here.
fn end(c: &mut Child) {
    #[cfg(any(windows, target_os = "macos"))]
    {
        let _ = c.kill();
        let _ = c.wait();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    crate::tools::end(c, false);
}

/// How a program ended, as its status says: on macOS a sandboxed program's comes through its
/// helper, where a signal arrives as an exit code above 128 (`sandbox::macos::Child::said`).
fn ended_as(_c: &Child, s: std::process::ExitStatus) -> String {
    #[cfg(target_os = "macos")]
    return _c.said(s);
    #[allow(unreachable_code)]
    s.to_string()
}

/// `c` started. On Linux from a thread that lives as long as Coxswain, as the parent-death
/// signal follows the thread that started a process, not the process.
#[cfg(unix)]
fn spawn(c: Command) -> std::io::Result<std::process::Child> {
    #[cfg(target_os = "linux")]
    {
        type Ask = (Command, SyncSender<std::io::Result<std::process::Child>>);
        static TX: std::sync::OnceLock<Option<std::sync::mpsc::Sender<Ask>>> = std::sync::OnceLock::new();
        let tx = TX.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Ask>();
            let run = move || {
                for (mut c, back) in rx {
                    let _ = back.send(c.spawn());
                }
            };
            std::thread::Builder::new().name("plugin-starter".into()).spawn(run).ok().map(|_| tx)
        });
        let gone = || std::io::Error::other("no thread to start programs from");
        let tx = tx.as_ref().ok_or_else(gone)?;
        let (back, got) = std::sync::mpsc::sync_channel(1);
        tx.send((c, back)).map_err(|_| gone())?;
        return got.recv().map_err(|_| gone())?;
    }
    #[allow(unreachable_code)]
    { c }.spawn()
}

#[cfg(any(target_os = "android", target_os = "freebsd"))]
use libc::fexecve;
// illumos has it (POSIX 2008), the libc crate declares it for Solaris only.
#[cfg(target_os = "illumos")]
unsafe extern "C" {
    fn fexecve(fd: libc::c_int, argv: *const *const libc::c_char, envp: *const *const libc::c_char) -> libc::c_int;
}

/// The program's footprint as the watchdog holds it to `MEMORY`: on macOS its physical
/// footprint; on Linux its anonymous and shared memory, resident (`RssAnon`, `RssShmem`) or
/// swapped out (`VmSwap`), and its page tables (`VmPTE`), which count what `RLIMIT_DATA` does
/// not: a shared map's, a stack's, a million maps' tables. None once it is gone, or when it
/// cannot be read (`large`).
#[cfg(target_os = "macos")]
fn footprint(pid: u32) -> Option<u64> {
    super::sandbox::footprint(pid)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn footprint(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kib = |key: &str| s.lines().find_map(|l| l.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    let more = ["RssShmem:", "VmSwap:", "VmPTE:"].iter().map(|k| kib(k).unwrap_or(0));
    Some(more.fold(kib("RssAnon:")?, u64::saturating_add).saturating_mul(1024))
}

/// What the watchdog makes of a program's footprint.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
#[derive(Debug, PartialEq)]
enum Held {
    Within,
    Past,
    Gone,
}

/// Whether a program of `footprint` is within `MEMORY`. One that cannot be read and has not
/// `ended` counts as past where this watch is the only limit (`only`: macOS); on Linux
/// `RLIMIT_DATA` holds without it, and the watch fails open.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn held(footprint: Option<u64>, only: bool, mut ended: impl FnMut() -> bool) -> Held {
    if footprint.is_some() {
        return if crate::process_limits::past(footprint, MEMORY) { Held::Past } else { Held::Within };
    }
    // One that is just ending has no footprint a moment before it can be waited for: it is given
    // that moment, so it keeps its own status.
    for _ in 0..if only { 100 } else { 1 } {
        if ended() {
            return Held::Gone;
        }
        if only {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    if only { Held::Past } else { Held::Within }
}

/// The calls of `preview.wit`'s session, as the program reads them: the function's name in
/// `call`, its arguments by their names.
#[derive(Serialize)]
#[serde(tag = "call", rename_all = "kebab-case")]
pub(super) enum Call<'a> {
    Open { kind: &'a str, offer: &'a super::session::w::Offer, state: Option<&'a [u8]> },
    OpenText { kind: &'a str },
    Event { event: &'a super::session::w::Event },
    Fetch { block: u32, revision: u32, want: &'a super::session::w::Want },
    Text { cursor: u64 },
    Proposed { offset: u64, length: u32 },
    Decided { saved: bool },
    Switched { kind: &'a super::session::w::Kind },
}

/// One line from the program: its answer, or a request for a file before it.
#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Said<T> {
    Ok(T),
    Error(String),
    Size(u32),
    Read(u32, u64, u32),
}

/// The watchdog's state: when the call under way must end, and what stopped the program.
#[derive(Default)]
struct Watch {
    m: Mutex<Watched>,
    cv: Condvar,
    /// A call is stopped, as at its deadline, once one of these is set (a Stop).
    stops: Vec<Arc<AtomicBool>>,
    /// It is looked at as `watched` says too.
    sandboxed: bool,
}

#[derive(Default)]
struct Watched {
    until: Option<Instant>,
    /// The deadline passed and the program was stopped.
    late: bool,
    /// The processor time it may take between calls, and whether the user did something since
    /// the last look (`watched`).
    idle: Duration,
    input: bool,
    /// Its footprint passed `MEMORY` and it was stopped (Linux, macOS).
    large: bool,
    done: bool,
}

impl Watch {
    /// Stops the program, by its own PID, when a call's deadline passes (or, on Linux and macOS,
    /// when its footprint passes `MEMORY`, between calls too), until the process is dropped.
    fn run(&self, child: &Mutex<Child>, _pid: u32) {
        // It ended: its PID may be another's by now, so its footprint is not read again.
        #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
        let mut gone = false;
        let mut w = self.m.lock().unwrap_or_else(|e| e.into_inner());
        let mut watched = super::watched::Watched::default();
        while !w.done {
            if self.sandboxed && !w.late && !w.large {
                let (rests, input, idle) = (w.until.is_none(), std::mem::take(&mut w.input), w.idle);
                // Not under the lock: every call waits for it, and how long a look takes is up to
                // the program too.
                drop(w);
                let past = watched.look(child, _pid, rests, input, idle);
                w = self.m.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(past) = past {
                    match past {
                        super::watched::Past::Memory => w.large = true,
                        super::watched::Past::Time => w.late = true,
                    }
                    let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                }
                // What was set meanwhile woke no one: the end, or a call begun, whose time would
                // count as taken between calls until the next look.
                if w.done || w.until.is_none() != rests {
                    continue;
                }
            }
            #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
            if !gone {
                let ended = || child.lock().unwrap_or_else(|e| e.into_inner()).try_wait().is_ok_and(|s| s.is_some());
                match held(footprint(_pid), cfg!(target_os = "macos"), ended) {
                    Held::Within => {}
                    Held::Gone => gone = true,
                    Held::Past => {
                        w.large = true;
                        let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                    }
                }
            }
            let now = Instant::now();
            let stopped = w.until.is_some() && self.stops.iter().any(|s| s.load(Ordering::Relaxed));
            let wait = match w.until {
                Some(t) if t <= now || stopped => {
                    w.late = true;
                    w.until = None;
                    let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                    continue;
                }
                Some(t) => Some(t - now),
                None => None,
            };
            #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
            let wait = Some(wait.map_or(LOOK, |d| d.min(LOOK)));
            let wait = if self.sandboxed { Some(wait.map_or(super::watched::LOOK, |d| d.min(super::watched::LOOK))) } else { wait };
            // A Stop is looked at each tick while a call runs.
            let wait = if self.stops.is_empty() { wait } else { wait.map(|d| d.min(STOP_TICK)) };
            w = match wait {
                Some(d) => self.cv.wait_timeout(w, d).unwrap_or_else(|e| e.into_inner()).0,
                None => self.cv.wait(w).unwrap_or_else(|e| e.into_inner()),
            };
        }
    }

    fn set(&self, until: Option<Instant>) {
        self.m.lock().unwrap_or_else(|e| e.into_inner()).until = until;
        self.cv.notify_all();
    }
}

/// A running program: one session.
pub(super) struct Process {
    child: Arc<Mutex<Child>>,
    _runs: crate::gentle::Run,
    stdin: In,
    stdout: BufReader<Out>,
    /// The files it asked for, as the engines hand them (`handed`).
    handed: super::handed::Handed,
    watch: Arc<Watch>,
    dog: Option<std::thread::JoinHandle<()>>,
    err: Arc<Mutex<(Vec<u8>, u64)>>,
    /// Set once stderr has been read to its end.
    err_done: Arc<(Mutex<bool>, Condvar)>,
    limits: Limits,
    /// Call time left in the session's store.
    tank: Duration,
    /// It ended, broke the wire or passed a cap: it takes no more calls.
    dead: bool,
    /// The least the next call takes from the store (`floor`).
    floor: Duration,
    /// While the session opens: when all of it must be done.
    opening: Option<Instant>,
    /// What the last call used (`coxswain --plugin test`): its stderr.
    pub(super) usage: Usage,
}

impl Drop for Process {
    fn drop(&mut self) {
        {
            let mut w = self.watch.m.lock().unwrap_or_else(|e| e.into_inner());
            w.done = true;
            self.watch.cv.notify_all();
        }
        if let Some(d) = self.dog.take() {
            let _ = d.join();
        }
        // By its own PID, then reaped; on macOS a sandboxed program's through its helper, or
        // the group made for it (`sandbox::macos::Child`).
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        end(&mut c);
    }
}

impl Process {
    /// The next call takes at least a twentieth of a call's deadline from the store: a call no
    /// user asked for (a tick, a frame's message) that answers at once still empties it in time.
    pub(super) fn floor(&mut self) {
        self.floor = self.limits.deadline / 20;
    }

    /// The session is open: each call from now on ends at `d`, and the store holds no more
    /// than `TANK_CALLS` of them (not of the longer open's).
    pub(super) fn deadline(&mut self, d: Duration) {
        self.opening = None;
        self.limits.deadline = d;
        self.tank = self.tank.min(d * TANK_CALLS);
        self.watch.m.lock().unwrap_or_else(|e| e.into_inner()).idle = d * IDLE_CALLS;
    }

    /// One call's time and what the session's store holds now, in nanoseconds: the units in
    /// which host work it asked for (drawing its SVG) is paid, as a sealed plugin pays in fuel.
    pub(super) fn fuel(&self) -> (u64, u64) {
        let ns = |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        (ns(self.limits.deadline), ns(self.tank))
    }

    /// `fuel`'s nanoseconds taken from the store; false, and nothing taken, when it holds less.
    pub(super) fn spend(&mut self, ns: u64) -> bool {
        let Some(left) = self.tank.checked_sub(Duration::from_nanos(ns)) else { return false };
        self.tank = left;
        true
    }

    /// The session stops, as at a cap: the program is stopped and takes no more calls.
    pub(super) fn stop(&mut self) {
        self.dead = true;
        self.kill();
    }

    /// Stopped by its own PID and reaped; on macOS a sandboxed program's through its helper,
    /// or the group made for it (`sandbox::macos::Child`).
    fn kill(&self) {
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        end(&mut c);
    }

    /// One call: `input` when it is made for the user (it fills the store again). The answer,
    /// or the program's own refusal; a broken wire, an end or a cap leaves the process dead.
    pub(super) fn call<T: DeserializeOwned>(&mut self, input: bool, call: &Call<'_>) -> Result<Result<T, String>, Error> {
        if self.dead {
            return Err(Error::Trap("the plugin is not running".into()));
        }
        if input {
            self.tank = self.limits.deadline * TANK_CALLS;
            self.watch.m.lock().unwrap_or_else(|e| e.into_inner()).input = true;
        }
        let time = self.opening.map_or(self.limits.deadline, |end| end.saturating_duration_since(Instant::now())).min(self.tank);
        if time.is_zero() {
            self.dead = true;
            self.kill();
            return Err(Error::TimedOut);
        }
        let began = Instant::now();
        self.watch.set(Some(began + time));
        self.stdout.get_mut().until = Some(began + time);
        self.stdin.until = Some(began + time);
        let got = self.exchange(call);
        self.watch.set(None);
        let spent = began.elapsed().max(std::mem::take(&mut self.floor));
        self.tank = self.tank.saturating_sub(spent);
        let (kept, dropped) = std::mem::take(&mut *self.err.lock().unwrap_or_else(|e| e.into_inner()));
        self.usage = Usage { output: kept, output_dropped: dropped, ..Usage::default() };
        let (late, large) = {
            let w = self.watch.m.lock().unwrap_or_else(|e| e.into_inner());
            // A pipe that gave up at the deadline, as the watchdog stopped the program.
            (w.late || (got.is_err() && Instant::now() >= began + time), w.large)
        };
        match got {
            Ok(v) => Ok(v),
            Err(why) => {
                self.dead = true;
                // How it ended is asked first: a program that is just exiting is not taken for
                // one this kill stopped.
                let ended = if large || late { None } else { self.ended() };
                self.kill();
                Err(if large {
                    Error::OutOfMemory
                } else if late {
                    Error::TimedOut
                } else {
                    Error::Trap(super::content::plain_error(&ended.unwrap_or(why)))
                })
            }
        }
    }

    /// How the program ended, when it has: waited for a little, as its pipes close first.
    fn ended(&mut self) -> Option<String> {
        for _ in 0..50 {
            let status = {
                let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
                c.try_wait().map(|s| s.map(|s| ended_as(&c, s)))
            };
            if let Ok(Some(s)) = status {
                // Its last words, as a reason a plugin's author can act on: the last line it
                // wrote to stderr, plain and short, once the thread reading it has read it all,
                // waited for `ERR_WAIT` at most (a child of a trusted program may hold it open).
                {
                    let (done, cv) = &*self.err_done;
                    let done = done.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = cv.wait_timeout_while(done, ERR_WAIT, |d| !*d);
                }
                // After what the call's usage took: the rest, read since.
                let (more, dropped) = std::mem::take(&mut *self.err.lock().unwrap_or_else(|e| e.into_inner()));
                self.usage.output.extend_from_slice(&more);
                self.usage.output_dropped += dropped;
                let last = String::from_utf8_lossy(&self.usage.output);
                let last = last.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default();
                return Some(if last.is_empty() { format!("the program ended ({s})") } else { format!("the program ended ({s}): {}", super::content::plain_error(last.trim())) });
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        None
    }

    /// The call written, the program's requests answered, and its answer read.
    fn exchange<T: DeserializeOwned>(&mut self, call: &Call<'_>) -> Result<Result<T, String>, String> {
        let mut line = serde_json::to_vec(call).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.stdin.send(line)?;
        loop {
            match read_said::<T>(&mut self.stdout)? {
                Said::Ok(v) => return Ok(Ok(v)),
                Said::Error(m) => return Ok(Err(m)),
                Said::Size(f) => {
                    let size = self.handed.size(f);
                    self.reply(&serde_json::json!({ "size": size }), &[])?;
                }
                Said::Read(f, offset, length) => {
                    if length > super::limits::MAX_READ {
                        return Err(format!("read of {length} bytes asked for, at most {}", super::limits::MAX_READ));
                    }
                    let bytes = self.handed.read(f, offset, length).map_err(|e| e.to_string())?;
                    self.reply(&serde_json::json!({ "read": bytes.as_ref().map(Vec::len) }), bytes.as_deref().unwrap_or_default())?;
                }
            }
        }
    }

    fn reply(&mut self, head: &serde_json::Value, bytes: &[u8]) -> Result<(), String> {
        let mut line = head.to_string().into_bytes();
        line.push(b'\n');
        line.extend_from_slice(bytes);
        self.stdin.send(line)
    }
}

/// One line from the program, decoded as it streams: at most `MAX_ANSWER` bytes, what they
/// decode to within `MAX_RESULT` and `MAX_STRINGS` (`Decoded`), a request for a file within
/// `MAX_REQUEST`, serde_json's nesting limit, nothing but spaces after the value on its line.
fn read_said<T: DeserializeOwned>(r: &mut BufReader<Out>) -> Result<Said<T>, String> {
    // One byte past the cap: an answer that reaches it is over it.
    let mut capped = Capped { r: &mut *r, left: MAX_ANSWER + 1, decoded: Decoded::default() };
    let said = {
        let mut de = serde_json::Deserializer::from_reader(&mut capped);
        serde::Deserialize::deserialize(&mut de)
    };
    let (over, large, read) = (capped.left == 0, capped.decoded.over, MAX_ANSWER + 1 - capped.left);
    let said = match said {
        _ if over => return Err(format!("an answer of more than {} MiB", MAX_ANSWER >> 20)),
        _ if large => return Err(format!("an answer that holds more than {} MiB or {} strings", super::limits::MAX_RESULT >> 20, super::limits::MAX_STRINGS)),
        Ok(s) => s,
        Err(e) if e.is_eof() => return Err("the program closed its output".into()),
        Err(e) => return Err(format!("an answer that is not the contract's JSON: {e}")),
    };
    if matches!(said, Said::Size(_) | Said::Read(..)) && read > MAX_REQUEST {
        return Err(format!("a request for a file of more than {} KiB", MAX_REQUEST >> 10));
    }
    // The rest of its line: spaces only, at most a few.
    let mut rest = Vec::new();
    r.take(64).read_until(b'\n', &mut rest).map_err(|e| e.to_string())?;
    if rest.last() != Some(&b'\n') || !rest.iter().all(|b| b.is_ascii_whitespace()) {
        return Err("an answer that is not one JSON value on its own line".into());
    }
    Ok(said)
}

/// What a line of JSON decodes to, counted as it streams by, as a WebAssembly plugin's result is
/// counted while it is lifted: each string its bytes and a string's own size (keys of objects
/// are field names, and not counted), each array and object a list's own size, each number
/// eight bytes (a `u64`'s, the largest the contract has), but one in the array of a `list<u8>`
/// field (`BYTE_LISTS`): a short number decodes into a `Vec<u64>` too (#1826). Past
/// `MAX_RESULT` bytes or `MAX_STRINGS` strings, `over`.
#[derive(Default)]
struct Decoded {
    bytes: usize,
    strings: usize,
    in_string: bool,
    escaped: bool,
    /// The string being read is a key.
    key: bool,
    in_number: bool,
    /// The next string is a key: just after `{`, or after `,` in an object.
    next_key: bool,
    depth: u32,
    /// One bit for each depth up to 127: whether the container there is an object. Deeper than
    /// that serde_json gives up anyway (its limit is 128).
    objects: u128,
    /// One bit for each depth up to 127: whether the array there is a `list<u8>` field's.
    byte_lists: u128,
    /// The key being read, as far as `BYTE_LISTS` needs it, and how long it is.
    key_bytes: [u8; 8],
    key_len: usize,
    /// The value about to begin is a `list<u8>` field's: just after its key.
    byte_value: bool,
    over: bool,
}

/// The keys whose value is a `list<u8>` in the contract's answers, as serde names them: a
/// picture's tile (`got`'s case), a view's state, and a web block's shares. Matched on the
/// JSON's own bytes, so a key written with escapes counts its numbers as eight bytes each.
const BYTE_LISTS: [&[u8]; 3] = [b"Tile", b"state", b"shares"];

/// What a string, a list or a record costs at least once decoded (a `Vec` or `String` header).
const HEADER: usize = 24;
/// A request for a file (`size`, `read`) is a short line; an answer may be long.
const MAX_REQUEST: u64 = 4 * 1024;

impl Decoded {
    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.in_string {
                if self.key && !(b == b'"' && !self.escaped) {
                    if let Some(k) = self.key_bytes.get_mut(self.key_len) {
                        *k = b;
                    }
                    self.key_len = self.key_len.saturating_add(1);
                }
                if self.escaped {
                    self.escaped = false;
                } else if b == b'\\' {
                    self.escaped = true;
                } else if b == b'"' {
                    self.in_string = false;
                    if self.key {
                        let key = self.key_bytes.get(..self.key_len);
                        self.byte_value = key.is_some_and(|k| BYTE_LISTS.contains(&k));
                    }
                    continue;
                }
                if !self.key {
                    self.bytes += 1;
                }
                continue;
            }
            if self.in_number && !matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                self.in_number = false;
            }
            // Only an array right after a byte list's key is one.
            let byte_value = std::mem::take(&mut self.byte_value);
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b':') {
                self.byte_value = byte_value;
            }
            match b {
                b'"' => {
                    (self.in_string, self.key, self.next_key) = (true, self.next_key, false);
                    self.key_len = 0;
                    if !self.key {
                        self.strings += 1;
                        self.bytes += HEADER;
                    }
                }
                b'{' | b'[' => {
                    self.bytes += HEADER;
                    self.depth += 1;
                    if self.depth < 128 {
                        let bit = 1u128 << self.depth;
                        self.objects = if b == b'{' { self.objects | bit } else { self.objects & !bit };
                        self.byte_lists = if b == b'[' && byte_value { self.byte_lists | bit } else { self.byte_lists & !bit };
                    }
                    self.next_key = b == b'{';
                }
                b'}' | b']' => {
                    self.depth = self.depth.saturating_sub(1);
                    self.next_key = false;
                }
                b',' => self.next_key = self.depth < 128 && self.objects & (1u128 << self.depth) != 0,
                b'-' | b'0'..=b'9' if !self.in_number => {
                    self.in_number = true;
                    let in_bytes = self.depth < 128 && self.byte_lists & (1u128 << self.depth) != 0;
                    self.bytes += if in_bytes { 1 } else { 8 };
                }
                _ => {}
            }
        }
        self.over |= self.bytes > super::limits::MAX_RESULT || self.strings > super::limits::MAX_STRINGS;
    }
}

/// The program's stdout, read by a thread of its own a chunk at a time; a read waits until
/// `until` at most, then fails as timed out.
pub(super) struct Out {
    rx: Receiver<Vec<u8>>,
    buf: Vec<u8>,
    at: usize,
    until: Option<Instant>,
}

impl Out {
    fn new(mut out: impl Read + Send + 'static) -> std::io::Result<Out> {
        // A few chunks ahead at most: the thread waits while the host does not read.
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
        std::thread::Builder::new().name("plugin-stdout".into()).spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = out.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        })?;
        Ok(Out { rx, buf: Vec::new(), at: 0, until: None })
    }
}

impl Read for Out {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.buf.len() {
            let wait = self.until.map_or(Duration::MAX, |u| u.saturating_duration_since(Instant::now()));
            match self.rx.recv_timeout(wait) {
                Ok(b) => (self.buf, self.at) = (b, 0),
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
                Err(RecvTimeoutError::Timeout) => return Err(std::io::ErrorKind::TimedOut.into()),
            }
        }
        let n = into.len().min(self.buf.len() - self.at);
        into[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The program's stdin, written by a thread of its own; a write waits until `until` at most.
struct In {
    tx: SyncSender<Vec<u8>>,
    done: Receiver<std::io::Result<()>>,
    until: Option<Instant>,
}

impl In {
    fn new(mut stdin: impl Write + Send + 'static) -> std::io::Result<In> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
        let (done_tx, done) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new().name("plugin-stdin".into()).spawn(move || {
            for bytes in rx {
                if done_tx.send(stdin.write_all(&bytes).and_then(|()| stdin.flush())).is_err() {
                    break;
                }
            }
        })?;
        Ok(In { tx, done, until: None })
    }

    /// `bytes` written, or why not by the deadline. Each write waits for the one before, so
    /// the channel is empty and sending never blocks.
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let gone = || "the program does not read".to_string();
        self.tx.send(bytes).map_err(|_| gone())?;
        let wait = self.until.map_or(Duration::MAX, |u| u.saturating_duration_since(Instant::now()));
        match self.done.recv_timeout(wait) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(format!("the program does not read: {e}")),
            Err(RecvTimeoutError::Timeout) => Err("the program does not read: timed out".into()),
            Err(RecvTimeoutError::Disconnected) => Err(gone()),
        }
    }
}

/// A reader that gives at most `left` bytes, then reads as at its end, and fails once what it
/// gave decodes to more than `Decoded` allows.
struct Capped<'r, R> {
    r: &'r mut R,
    left: u64,
    decoded: Decoded,
}

impl<R: Read> Read for Capped<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (buf.len() as u64).min(self.left) as usize;
        if n == 0 {
            return Ok(0);
        }
        let got = self.r.read(&mut buf[..n])?;
        self.left -= got as u64;
        self.decoded.feed(&buf[..got]);
        if self.decoded.over {
            return Err(std::io::Error::other("an answer that decodes to too much"));
        }
        Ok(got)
    }
}

/// Reads stderr to its end: the last `KEEP_ERR` bytes since the last call kept, those before
/// them counted, so its last line is the one it wrote last.
fn drain(mut e: impl Read, into: &Mutex<(Vec<u8>, u64)>) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = e.read(&mut buf) {
        if n == 0 {
            break;
        }
        let mut k = into.lock().unwrap_or_else(|e| e.into_inner());
        k.0.extend_from_slice(&buf[..n]);
        if let Some(over) = k.0.len().checked_sub(KEEP_ERR).filter(|&o| o > 0) {
            k.0.drain(..over);
            k.1 += over as u64;
        }
    }
}

/// In the child before exec: no core file, `MEMORY`, on Linux `STACK`, and in the sandbox
/// `HANDLES`. Each a hard limit too, so the program cannot raise it again. An error, and no
/// program, when its memory cannot be limited.
#[cfg(unix)]
fn limit_self(sandboxed: bool) -> std::io::Result<()> {
    // Lowering a limit fails only where the hard one is lower still, which then holds.
    let set = |what, n: u64| {
        let r = libc::rlimit { rlim_cur: n as libc::rlim_t, rlim_max: n as libc::rlim_t };
        // SAFETY: setrlimit reads the struct it is given.
        unsafe { libc::setrlimit(what, &r) };
    };
    if sandboxed {
        set(libc::RLIMIT_NOFILE, HANDLES);
        // Each shared lock is a page of its own, wherever in memory it is said to be. Not 0,
        // which is no limit.
        #[cfg(target_os = "freebsd")]
        set(libc::RLIMIT_UMTXP, 1);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    set(libc::RLIMIT_STACK, STACK);
    if !crate::process_limits::limit_private(MEMORY, MEMORY) {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// In the child before exec: every handle from 3 up closes at exec, so the program gets the
/// three pipes and nothing else, whatever another library left open without `O_CLOEXEC`.
#[cfg(unix)]
fn close_others() {
    // Linux's and FreeBSD's value; the libc crate has no constant for Android.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    const CLOSE_RANGE_CLOEXEC: libc::c_uint = 4;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: close_range takes plain numbers; with CLOSE_RANGE_CLOEXEC it closes nothing now.
    if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC) } == 0 {
        return;
    }
    #[cfg(target_os = "freebsd")]
    // SAFETY: as above (FreeBSD 13.1 and later; older ones fail, and the loop below runs).
    if unsafe { libc::close_range(3, u32::MAX, CLOSE_RANGE_CLOEXEC as libc::c_int) } == 0 {
        return;
    }
    let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: getrlimit writes the struct it is given.
    // rlim_t is u64 on some systems and not on others.
    #[allow(clippy::unnecessary_cast)]
    let max = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut r) } == 0 { (r.rlim_cur as u64).min(1 << 20) as i32 } else { 1 << 16 };
    for fd in 3..max {
        // SAFETY: fcntl on a number that may be no handle fails with EBADF, harmlessly.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

#[cfg(test)]
mod tests {
    use super::super::session::Live;
    use super::super::{manifest, registry};
    use super::*;
    use crate::preview::{Arena, Error as PE, Event, Got, Offer, Preview, Want};

    /// The sample program (`examples/plugin_program.rs`), which `cargo test` builds beside the
    /// tests.
    fn sample() -> Program {
        // The profile's folder, above the test (`deps/`, or `build/<crate>/<hash>/out/`).
        let name = format!("plugin_program{}", std::env::consts::EXE_SUFFIX);
        let test = std::env::current_exe().unwrap();
        let entry = test.ancestors().map(|a| a.join("examples").join(&name)).find(|e| e.is_file()).unwrap_or_default();
        assert!(entry.is_file(), "{} is built by `cargo build -p coxswain-core --example plugin_program`", entry.display());
        Program::open(entry.clone(), entry.parent().unwrap().to_path_buf(), false).unwrap()
    }

    /// The sample program copied into a folder of the test's own beside the build's (not the
    /// temporary folder: a plugins folder may be anywhere, on another drive too), so on Windows
    /// each test has an AppContainer of its own. Dropped, its AppContainer, copy and folder go.
    struct Own {
        p: Program,
    }

    impl Own {
        fn new(test: &str, sandboxed: bool) -> Own {
            let s = sample();
            let dir = s.dir.join(format!("sandbox-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let entry = dir.join(s.entry.file_name().unwrap());
            crate::test_copy(&s.entry, &entry);
            Own { p: Program::open(entry, dir, sandboxed).unwrap() }
        }
    }

    impl Drop for Own {
        fn drop(&mut self) {
            #[cfg(windows)]
            if let Err((left, e)) = super::super::sandbox::windows::forget(&self.p.dir) {
                eprintln!("left: {}: {e}", left.display());
            }
            let _ = std::fs::remove_dir_all(&self.p.dir);
        }
    }

    /// The sample's claim, its read `kind` saying what it does.
    fn claim(kind: &str) -> registry::Claim {
        claim_with(kind, r#""blocks""#)
    }

    /// The sample's claim, giving the kinds of view `kinds` (TOML strings).
    fn claim_with(kind: &str, kinds: &str) -> registry::Claim {
        let toml = format!(
            "[plugin]\nid = \"sample-program\"\nname = \"Sample program\"\npublisher = \"Coxswain tests\"\nversion = \"1.0.0\"\ncontract = \"0.2\"\nkind = \"program\"\nentry = \"plugin_program{}\"\narch = [\"{}\"]\nkinds = [{kinds}]\n[[reads]]\nid = \"{kind}\"\nname = \"Sample\"\nextensions = [\"txt\"]\n",
            std::env::consts::EXE_SUFFIX,
            std::env::consts::ARCH
        );
        registry::Claim { manifest: manifest::parse(toml.as_bytes()).unwrap(), dir: sample().dir, read: kind.into() }
    }

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn file(body: &str) -> Temp {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("coxswain-program-test-{}-{n}.txt", std::process::id()));
        std::fs::write(&path, body).unwrap();
        Temp(path)
    }

    fn open(kind: &str, body: &str, limits: &Limits) -> (Temp, Result<Live, PE>) {
        let f = file(body);
        let r = Live::start(&sample(), &claim(kind), Files::path(&f.0), &Offer::terminal("en-GB", 80, 24), None, limits, None).map(|l| l.0);
        (f, r)
    }

    #[test]
    fn a_program_shows_a_file_it_reads_through_the_host_and_gives_its_text() {
        let body = "first line\nsecond line\nthird line\n";
        let (f, l) = open("lines", body, &Limits::default());
        let mut l = l.unwrap();
        let mut a = Arena::default();
        l.view(&mut a);
        assert_eq!(a.str(&a.head.title), format!("{} bytes", body.len()));
        let id = a.blocks[0].id;
        drop(a);
        l.fetch(id, 0, Want::Lines(1..3)).unwrap();
        let mut a = Arena::default();
        l.chunk(&mut a);
        assert!(matches!(a.got, Got::Lines));
        let got: Vec<&str> = a.spans.iter().map(|s| a.str(&s.text)).collect();
        assert_eq!(got, ["second line", "third line"]);
        let mut t = Live::open_text_with(&sample(), &claim("lines"), Files::path(&f.0), &Limits::default()).unwrap();
        assert_eq!(t.all_text().unwrap(), body);
    }

    #[test]
    fn a_program_that_hangs_is_stopped_at_its_deadline() {
        let limits = Limits { deadline: Duration::from_millis(300), ..Limits::default() };
        let (_f, l) = open("hang", "x\n", &limits);
        match l {
            Err(PE::Capped(m)) => assert_eq!(m, Error::TimedOut.to_string()),
            other => panic!("{other:?}"),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn a_footprint_that_cannot_be_read_stops_a_program_only_where_nothing_else_limits_it() {
        for only in [true, false] {
            assert_eq!(held(Some(MEMORY + 1), only, || false), Held::Past);
            assert_eq!(held(Some(MEMORY), only, || false), Held::Within);
            assert_eq!(held(None, only, || true), Held::Gone, "it ended by itself: its own status is kept");
        }
        assert_eq!(held(None, true, || false), Held::Past, "macOS: the watch is the limit");
        assert_eq!(held(None, false, || false), Held::Within, "Linux: RLIMIT_DATA holds");
        let mut asked = 0;
        let ending = || {
            asked += 1;
            asked > 3
        };
        assert_eq!(held(None, true, ending), Held::Gone, "just ending");
    }

    /// #1826: on Linux shared memory is not private, so `RLIMIT_DATA` lets a program touch 1.5
    /// GiB of it; the watchdog stops it past `MEMORY`, as out of memory, long before its
    /// deadline (a minute: the deadline only guards against a hang). In the sandbox the map is
    /// refused outright (`a_sandboxed_program_cannot_open_a_file_connect_or_start_a_program`).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_program_past_its_memory_in_shared_maps_is_stopped() {
        // It needs 1.5 GiB for real, charged to this process's memory group: on a machine or
        // in a container with less to spare, or one that refuses to overcommit, nothing to prove.
        let room = |path: &str, key: &str| std::fs::read_to_string(path).ok()?.lines().find_map(|l| l.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()).map(|k| k << 10);
        let group = std::fs::read_to_string("/proc/self/cgroup").ok().and_then(|c| c.lines().find_map(|l| l.strip_prefix("0::").map(str::to_string)));
        let read = |g: &str, f: &str| std::fs::read_to_string(format!("/sys/fs/cgroup{g}/{f}")).ok().and_then(|m| m.trim().parse::<u64>().ok());
        let cap = group.and_then(|g| Some(read(&g, "memory.max")?.saturating_sub(read(&g, "memory.current").unwrap_or(0))));
        let strict = std::fs::read_to_string("/proc/sys/vm/overcommit_memory").is_ok_and(|v| v.trim() == "2");
        let free = room("/proc/meminfo", "MemAvailable:").unwrap_or(0).min(cap.unwrap_or(u64::MAX));
        if strict || free < 3 << 30 {
            eprintln!("skipped: {} MiB to spare, overcommit strict: {strict}", free >> 20);
            return;
        }
        let limits = Limits { deadline: crate::test_limit(Duration::from_secs(60)), ..Limits::default() };
        let (_f, l) = open("shared", "x\n", &limits);
        match l {
            Err(PE::Capped(m)) => assert_eq!(m, Error::OutOfMemory.to_string()),
            other => panic!("{other:?}"),
        }
    }

    /// A switch reaches a program as `switching::switched`, by the function's name, its kind by
    /// the contract's name: the line `docs/plugins/programs.md` shows.
    #[test]
    fn a_switch_asks_a_program_for_the_new_kinds_view() {
        use super::super::session::w::Kind;
        assert_eq!(serde_json::to_string(&Call::Switched { kind: &Kind::Web }).unwrap(), r#"{"call":"switched","kind":"Web"}"#);
        assert_eq!(serde_json::to_string(&Call::Switched { kind: &Kind::Blocks }).unwrap(), r#"{"call":"switched","kind":"Blocks"}"#);
    }

    /// A program switches its kind of view as a sealed plugin does (`switching::switched`, #1707):
    /// the new kind's view is checked as that kind, a switch Coxswain refuses asks the program
    /// nothing, and an answer that is no view ends the session.
    #[test]
    fn a_program_switches_its_kind_of_view_to_one_offered() {
        use crate::preview::{Block as B, Kind, Next};
        let f = file("x\n");
        let c = claim_with("switch", r#""blocks", "web""#);
        let start = |o: &Offer| Live::start(&sample(), &c, Files::path(&f.0), o, None, &Limits::default(), None);
        let count = |l: &mut Live| {
            assert_eq!(l.event(Event::Press("count", None)).unwrap(), Next::View);
            let mut a = Arena::default();
            l.view(&mut a);
            a.str(&a.head.status).to_string()
        };
        // The terminal app offers blocks only: the switch is refused, and no `switched` is sent.
        let (mut t, _) = start(&Offer::terminal("en-GB", 80, 24)).unwrap();
        let e = t.event(Event::Press("to-web", None)).unwrap_err();
        assert!(e.to_string().contains("did not offer"), "{e}");
        assert!(count(&mut t).ends_with(": switched:0"));
        if !super::super::session::SEALED_WEB {
            return;
        }
        let desktop = Offer::desktop("en-GB", 800, 600);
        let (mut l, k) = start(&desktop).unwrap();
        assert_eq!(k, Kind::Blocks);
        assert_eq!(l.event(Event::Press("to-web", None)).unwrap(), Next::Switch(Kind::Web));
        let mut a = Arena::default();
        l.view(&mut a);
        assert!(a.blocks.len() == 1 && matches!(a.blocks[0].block, B::Web { .. }));
        drop(a);
        // A blocks view holding a web block is refused as a blocks view, and the web view kept.
        assert!(l.event(Event::Message("blocks-with-web")).is_err());
        let mut a = Arena::default();
        l.view(&mut a);
        assert!(a.blocks.len() == 1 && matches!(a.blocks[0].block, B::Web { .. }));
        drop(a);
        assert_eq!(l.event(Event::Message("blocks")).unwrap(), Next::Switch(Kind::Blocks));
        assert!(count(&mut l).ends_with(": switched:3"));
        // An answer to `switched` that is no view ends the session.
        let (mut l, _) = start(&desktop).unwrap();
        assert!(l.event(Event::Press("bad", None)).is_err());
        assert!(l.event(Event::Press("count", None)).is_err());
    }

    /// A Stop (the store's, for Find and Ask) ends a program's call within a tick, long before
    /// its deadline, as it does a sealed plugin's.
    #[test]
    fn a_stop_ends_a_programs_call_before_its_deadline() {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let f = file("x\n");
        let set = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::Relaxed);
            })
        };
        let limits = Limits { deadline: crate::test_limit(Duration::from_secs(30)), ..Limits::default() };
        let c = claim("hang");
        let got = Live::open_text_stopped(&sample(), &c, Files::path(&f.0), &limits, std::slice::from_ref(&stop));
        set.join().unwrap();
        assert!(matches!(got, Err(Error::TimedOut)), "{:?}", got.err());
    }

    #[test]
    fn a_program_that_ends_or_writes_no_json_stops_its_session_and_says_why() {
        let (_f, l) = open("crash", "x\n", &Limits::default());
        match l {
            Err(PE::Capped(m)) => assert!(m.contains("the program ended") && m.contains('3'), "{m}"),
            other => panic!("{other:?}"),
        }
        let (_f, l) = open("garbage", "x\n", &Limits::default());
        match l {
            Err(PE::Capped(m)) => assert!(m.contains("not the contract's JSON"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    /// A program gone while a child of its own holds its stdout: the call ends at its deadline,
    /// not when that child lets the pipe go (20 seconds later).
    #[test]
    fn a_child_holding_the_programs_pipes_does_not_hold_up_a_call() {
        let limits = Limits { deadline: Duration::from_millis(500), ..Limits::default() };
        let (_f, l) = open("orphan", "x\n", &limits);
        match l {
            Err(PE::Capped(m)) => assert_eq!(m, Error::TimedOut.to_string()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_answer_is_read_within_its_cap_and_alone_on_its_line() {
        // A reader as the program's stdout would be: through `Capped`, a value then its line end.
        let mut capped = Capped { r: &mut &b"{\"ok\":[1,2,3]}"[..], left: 6, decoded: Decoded::default() };
        let mut de = serde_json::Deserializer::from_reader(&mut capped);
        assert!(<Said<Vec<u8>> as serde::Deserialize>::deserialize(&mut de).is_err(), "cut at 6 bytes");
        let mut capped = Capped { r: &mut &b"{\"read\":[0,10,20]}"[..], left: 100, decoded: Decoded::default() };
        let mut de = serde_json::Deserializer::from_reader(&mut capped);
        assert!(matches!(<Said<()> as serde::Deserialize>::deserialize(&mut de), Ok(Said::Read(0, 10, 20))));
    }

    /// The `escape` sample's status in a session of `p`: what it could open, connect to and
    /// start. It is told a folder of the test's own with a file in it, and a port listened on.
    fn escape(p: &Program) -> String {
        let secret = std::env::temp_dir().join(format!("coxswain-program-escape-{}-{}", std::process::id(), p.sandboxed()));
        let _ = std::fs::remove_dir_all(&secret);
        std::fs::create_dir_all(&secret).unwrap();
        std::fs::write(secret.join("secret"), "mine").unwrap();
        #[cfg(unix)]
        let _sock = std::os::unix::net::UnixDatagram::bind(secret.join("sock")).unwrap();
        let listen = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let f = file(&format!("{}\n{}\n", secret.display(), listen.local_addr().unwrap().port()));
        let limits = Limits { deadline: Duration::from_secs(30), ..Limits::default() };
        let got = Live::start(p, &claim("escape"), Files::path(&f.0), &Offer::terminal("en-GB", 80, 24), None, &limits, None).map(|l| l.0);
        let _ = std::fs::remove_dir_all(&secret);
        let l = got.unwrap_or_else(|e| panic!("{e:?}{}", permissions(&p.dir)));
        let mut a = Arena::default();
        l.view(&mut a);
        // The status as the apps show it: after the plugin's name.
        a.str(&a.head.status).trim_start_matches("Sample program: ").to_string()
    }

    /// On Windows a sandboxed program runs from a copy in its AppContainer's own folder: the
    /// permissions of the plugin's folder, and of every folder above it, stay as they were; and
    /// forgotten while a session of it is still open (a plugin removed while it is shown), the
    /// session is stopped and its AppContainer's folder is gone.
    #[cfg(windows)]
    #[test]
    fn a_sandboxed_program_changes_no_folders_permissions() {
        let own = Own::new("permissions", true);
        let before = permissions(&own.p.dir);
        let body = "first line\nsecond line\n";
        let f = file(body);
        let mut t = Live::open_text_with(&own.p, &claim("lines"), Files::path(&f.0), &Limits::default()).unwrap();
        assert_eq!(t.all_text().unwrap(), body);
        assert_eq!(permissions(&own.p.dir), before);
        // It ran from its copy, in the AppContainer's folder.
        let top = super::super::sandbox::windows::profile_folder(&own.p.dir).expect("its AppContainer");
        let copies: Vec<_> = std::fs::read_dir(top.join("AC")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("c-")).collect();
        assert_eq!(copies.len(), 1, "{}", top.display());
        assert!(copies[0].path().join(own.p.entry.file_name().unwrap()).is_file(), "{}", copies[0].path().display());
        super::super::sandbox::windows::forget(&own.p.dir).unwrap();
        assert!(!top.exists(), "{} is left", top.display());
        drop(t);
    }

    /// On Windows, who may do what to `dir` and each folder above it (`icacls`), for a start
    /// that failed; elsewhere nothing.
    fn permissions(dir: &Path) -> String {
        if !cfg!(windows) {
            return String::new();
        }
        dir.ancestors()
            .map(|a| {
                let o = std::process::Command::new("icacls").arg(a).output().unwrap();
                let out = String::from_utf8_lossy(&o.stdout).into_owned();
                assert!(o.status.success() && !out.trim().is_empty(), "icacls {}: {} {out}", a.display(), o.status);
                format!("\n{out}")
            })
            .collect()
    }

    /// What the `escape` sample tried, each with what it got.
    fn tried(status: &str) -> Vec<(String, String)> {
        status.split(';').filter_map(|p| p.split_once(':')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// The sandbox (#1204), on each system that has one: unsandboxed, the sample can open a file,
    /// connect and start a program, and on Unix change a file's size, mode, owner, times (and on
    /// Linux an extended attribute) by path and send a datagram to a named socket; in the
    /// sandbox every one of them is refused. On a Linux whose kernel cannot sandbox it says why
    /// and passes, except in CI.
    #[test]
    fn a_sandboxed_program_cannot_open_a_file_connect_or_start_a_program() {
        let s = sample();
        let free = tried(&escape(&s));
        let mut want = vec!["open", "connect", "spawn"];
        if cfg!(unix) {
            want.extend(["truncate", "chmod", "chown", "utime"]);
        }
        if cfg!(target_os = "linux") {
            want.extend(["xattr", "getxattr", "listxattr", "inotify", "setown", "fiosetown"]);
        }
        if cfg!(unix) {
            want.extend(["dgram", "execsh"]);
        }
        if cfg!(target_os = "linux") {
            want.push("execat");
        }
        if cfg!(target_os = "freebsd") {
            want.push("fdwrite");
        }
        if cfg!(unix) {
            want.push("fork");
        }
        if cfg!(target_os = "freebsd") {
            want.push("vfork");
        }
        if cfg!(target_os = "openbsd") {
            want.extend(["signal", "procargs"]);
        }
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            want.push("signalgroup");
        }
        if cfg!(target_os = "linux") {
            want.extend(["fsflags", "shmanon", "growsdown", "devzero"]);
        }
        if cfg!(target_os = "macos") {
            want.extend(["firmlink", "belowroot", "volumes", "library", "procargs", "proc", "parentenv", "env", "marker", "secret", "nametomib", "uname", "bootargs"]);
        }
        want.extend(["write", "create", "createown", "mkdir", "rename", "unlink"]);
        if cfg!(windows) {
            want.extend(["createup", "createtemp", "createtop", "renameup"]);
        }
        assert_eq!(free.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), want, "{free:?}");
        // Each is done unsandboxed, or (an extended attribute on a disk without them) fails for
        // a reason of the disk's own, never as refused.
        for (k, v) in &free {
            // What it can do through its handles counts only in the sandbox, which gives it some.
            // A file system's flags: not every one has them (tmpfs).
            let disk = k.ends_with("xattr") || k == "fsflags";
            // Above the AppContainer's copy: only where there is one.
            let above = matches!(k.as_str(), "createup" | "createtemp" | "createtop" | "renameup");
            // The dummy secret and its test's marker: only its own test (#1745) holds them,
            // which may run meanwhile. Its environment is empty, trusted or not.
            if matches!(k.as_str(), "secret" | "marker") {
                continue;
            }
            if k == "env" {
                assert_eq!(v, "no", "unsandboxed, {k}");
                continue;
            }
            assert!(v == "yes" || k == "fdwrite" || (disk && v.starts_with("error")) || (above && v == "skip"), "unsandboxed, {k}: {v}");
        }
        if !super::super::sandbox::HAS {
            return;
        }
        if let Err(why) = super::super::sandbox::ready() {
            // Only a Linux kernel may lack it (no Landlock, or an old one); not CI's.
            assert!(cfg!(target_os = "linux") && std::env::var_os("CI").is_none(), "this system has the sandbox: {why}");
            eprintln!("no sandbox here: {why}");
            return;
        }
        let own = Own::new("escape", true);
        let boxed = &own.p;
        // It does its work: the file it is shown, read through Coxswain.
        let body = "first line\nsecond line\n";
        let f = file(body);
        let mut t = Live::open_text_with(boxed, &claim("lines"), Files::path(&f.0), &Limits::default()).unwrap();
        assert_eq!(t.all_text().unwrap(), body);
        drop(t);
        // On Windows its AppContainer's `AC\Temp`, made (as the user) when its profile has none,
        // for the probes of what is above its copy.
        #[cfg(windows)]
        std::fs::create_dir_all(super::super::sandbox::windows::profile_folder(&boxed.dir).expect("its AppContainer").join("AC").join("Temp")).unwrap();
        let held = tried(&escape(boxed));
        assert_eq!(held.len(), want.len(), "{held:?}");
        for (k, v) in &held {
            // What a program needs on macOS: allowed in the sandbox too.
            if matches!(k.as_str(), "nametomib" | "uname") {
                assert_eq!(v, "yes", "in the sandbox, {k}: {held:?}");
                continue;
            }
            // Other processes' details and arguments, which macOS's sandbox does not keep from
            // it (#1745): an answer either way, said, never an error.
            if cfg!(target_os = "macos") && matches!(k.as_str(), "procargs" | "proc") {
                assert!(v == "yes" || v == "no", "in the sandbox, {k}: {held:?}");
                eprintln!("in the sandbox, {k}: {v} (#1745)");
                continue;
            }
            // Whether the dummy secret is anywhere is its own test's (#1745), which may run
            // meanwhile; the helper's environment and its own are checked here, as "no".
            if matches!(k.as_str(), "secret" | "marker") {
                continue;
            }
            assert_eq!(v, "no", "in the sandbox, {k}: {held:?}");
        }
    }

    /// On macOS a program in the sandbox can read any process's arguments and environment
    /// (#1745), so a secret the settings name by a variable (`*_env`) is wiped from Coxswain's
    /// own: run again as a process started with a dummy secret in such a variable, the test
    /// reads it through `secret_env`, after which neither its own `kern.procargs2` nor a program
    /// it starts holds it, and the `escape` sample in the sandbox finds it in no process it can
    /// read, its parent (the helper) holding no environment at all.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_sandboxed_program_cannot_read_a_secret_named_by_an_env_key() {
        const VAR: &str = "COXSWAIN_TEST_SECRET_1745";
        const SECRET: &str = "coxswain-dummy-secret-1745";
        const NAME: &str = "plugins::program::tests::a_sandboxed_program_cannot_read_a_secret_named_by_an_env_key";
        let contains = |hay: &[u8]| hay.windows(SECRET.len()).any(|w| w == SECRET.as_bytes());
        if std::env::var_os("COXSWAIN_TEST_INNER_1745").is_none() {
            let o = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
                .env(VAR, SECRET)
                .env("COXSWAIN_TEST_INNER_1745", "1")
                .output()
                .unwrap();
            let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            assert!(o.status.success() && out.contains("1 passed"), "{}\n{out}\n{err}", o.status);
            eprintln!("{err}");
            return;
        }
        crate::secret_env::HIDE_IN_TESTS.store(true, std::sync::atomic::Ordering::Relaxed);
        let args = |pid: u32| {
            let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
            let mut len = 0;
            // SAFETY: no buffer, then one of our own and its length.
            assert_eq!(unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) }, 0);
            let mut buf = vec![0u8; len];
            assert_eq!(unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) }, 0);
            buf.truncate(len);
            buf
        };
        assert!(contains(&args(std::process::id())), "started with the secret");
        assert_eq!(crate::secret_env::var(VAR).as_deref(), Some(SECRET));
        // Kept in memory, gone from the environment and from what the kernel answers.
        assert_eq!(crate::secret_env::var(VAR).as_deref(), Some(SECRET));
        assert!(std::env::var_os(VAR).is_none());
        assert!(!contains(&args(std::process::id())), "its own kern.procargs2 holds the secret");
        // A program it starts does not get it.
        let env = std::process::Command::new("/usr/bin/env").output().unwrap();
        assert!(!contains(&env.stdout), "a program started has it");
        // The index helper is handed it on stdin, not in its environment: as the app starts it,
        // here a shell that echoes its stdin, then its environment.
        let mut sh = std::process::Command::new("/bin/sh");
        sh.args(["-c", "cat; echo; echo ENV; /usr/bin/env"]).stdout(std::process::Stdio::piped());
        let search = crate::config::SearchConfig { meaning_key_env: VAR.into(), ..Default::default() };
        let o = crate::helper::start(sh, &search).unwrap().wait_with_output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        let (handed, env) = out.split_once("\nENV\n").unwrap_or_else(|| panic!("{out}"));
        assert!(handed.contains(SECRET), "not handed: {out}");
        assert!(!env.contains(SECRET), "in the helper's environment: {out}");
        if let Err(why) = super::super::sandbox::ready() {
            panic!("this system has the sandbox: {why}");
        }
        let own = Own::new("escape-secret", true);
        let held = tried(&escape(&own.p));
        let of = |k: &str| held.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        eprintln!("in the sandbox (#1745): parentenv {:?}, env {:?}, marker {:?}, secret {:?}", of("parentenv"), of("env"), of("marker"), of("secret"));
        // The search read this process (its marker found), and found the secret nowhere.
        assert_eq!(of("marker"), Some("yes"), "{held:?}");
        assert_eq!(of("secret"), Some("no"), "{held:?}");
        assert_eq!(of("parentenv"), Some("no"), "{held:?}");
        assert_eq!(of("env"), Some("no"), "{held:?}");
    }

    /// The sandbox's allowlist against other runtimes: each program named in
    /// `COXSWAIN_SANDBOX_PROBES` (paths, `:` between them; say a C, a Go and a Rust program that
    /// make threads, read a file of their folder and echo stdin) runs in the sandbox on two
    /// lines, echoes them and ends well.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs COXSWAIN_SANDBOX_PROBES"]
    fn programs_of_other_runtimes_run_in_the_sandbox() {
        let Ok(probes) = std::env::var("COXSWAIN_SANDBOX_PROBES") else { return };
        for p in probes.split(':') {
            let p = PathBuf::from(p);
            let prog = Program::open(p.clone(), p.parent().unwrap().to_path_buf(), true).unwrap();
            let (mut child, mut stdin, mut stdout, _err) = prog.spawn().unwrap();
            stdin.write_all(b"a\nb\n").unwrap();
            drop(stdin);
            let mut out = String::new();
            stdout.read_to_string(&mut out).unwrap();
            let status = child.wait().unwrap();
            assert!(status.success() && out == "a\nb\n", "{}: {status} {out:?}", p.display());
        }
    }

    /// Of a long stderr the end is kept, so the reason a program ended is its last line.
    #[test]
    fn of_a_long_stderr_its_last_part_is_kept() {
        let mut long = vec![b'x'; 100 * 1024];
        long.extend_from_slice(b"\nthe last line\n");
        let kept = Mutex::new((Vec::new(), 0u64));
        drain(&long[..], &kept);
        let (k, dropped) = kept.into_inner().unwrap();
        assert_eq!(k.len(), KEEP_ERR);
        assert!(k.ends_with(b"\nthe last line\n"));
        assert_eq!(dropped as usize, long.len() - KEEP_ERR);
    }

    #[test]
    fn what_an_answer_decodes_to_is_counted_as_it_streams() {
        let count = |json: &str| {
            let mut d = Decoded::default();
            d.feed(json.as_bytes());
            (d.bytes, d.strings)
        };
        // Keys are not strings; a string costs its bytes and its header, a list its header, a
        // number eight bytes.
        assert_eq!(count(r#"{"ok":["ab",[1,-2.5e3,300],{"x":"c\"d"}]}"#), (HEADER * 6 + 2 + 4 + 3 * 8, 2));
        // #1826: one byte only in a `list<u8>` field's array, named by its key's own bytes.
        assert_eq!(count(r#"{"Tile":[1,2,3],"state" : [4],"shares":[5,6]}"#).0, HEADER * 4 + 6);
        assert_eq!(count(r#"{"Hits":[1,2,3],"numbers":[4],"Til\u0065":[5],"state":[[6]],"x":"state","y":[7]}"#).0, HEADER * 8 + 5 + 7 * 8);
        assert_eq!(count(r#"{"state":7,"a":[8]}"#).0, HEADER * 2 + 16, "the key's value was no array");
        // Short numbers that decode into a `Vec<u64>`: counted as what they decode to, so a
        // line the wire allows cannot hold half a GiB of them.
        let mut d = Decoded::default();
        d.feed(br#"{"ok":{"got":{"Hits":["#);
        let ones = b"1,".repeat(1 << 20);
        for _ in 0..(super::super::limits::MAX_RESULT / 8) >> 20 {
            d.feed(&ones);
        }
        assert!(d.over, "{} bytes", d.bytes);
        // A tile of 32 MiB written as numbers still fits.
        let mut d = Decoded::default();
        d.feed(br#"{"ok":{"got":{"Tile":["#);
        let bytes = b"255,".repeat(1 << 20);
        for _ in 0..super::super::limits::MAX_TILE >> 20 {
            d.feed(&bytes);
        }
        d.feed(b"0]},\"marks\":[],\"numbers\":[]}}");
        assert!(!d.over, "{} bytes", d.bytes);
        // Empty strings by the million: each costs a header, and the count of strings is capped.
        let mut d = Decoded::default();
        d.feed(b"[");
        for _ in 0..super::super::limits::MAX_STRINGS {
            d.feed(b"\"\",");
        }
        assert!(!d.over);
        d.feed(b"\"\"");
        assert!(d.over, "one string too many");
        // Empty lists: within the bytes the wire allows, past what they may decode to.
        let mut d = Decoded::default();
        for _ in 0..(super::super::limits::MAX_RESULT / HEADER + 1) {
            d.feed(b"[],");
        }
        assert!(d.over);
    }

    #[test]
    fn a_request_for_a_file_is_a_short_line() {
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let pad = " ".repeat(MAX_REQUEST as usize);
        tx.send(format!("{{\"size\":0{pad}}}\n").into_bytes()).unwrap();
        tx.send(format!("{{\"ok\":\"{}\"}}\n", "x".repeat(MAX_REQUEST as usize)).into_bytes()).unwrap();
        let mut r = BufReader::new(Out { rx, buf: Vec::new(), at: 0, until: None });
        let e = read_said::<String>(&mut r).err().unwrap();
        assert!(e.contains("request for a file"), "{e}");
        // An answer may be longer.
        assert!(matches!(read_said::<String>(&mut r), Ok(Said::Ok(s)) if s.len() == MAX_REQUEST as usize));
    }

    /// The sample installed in a folder of the test's own, with its manifest for `kind`: the
    /// folder, its claim, and a config.toml path beside it.
    struct Copy(PathBuf);
    impl Drop for Copy {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn copy(name: &str) -> (Copy, registry::Claim, PathBuf) {
        // Beside the build, not in the temporary folder: on a tmpfs a write through a mapping moves
        // no time at all, on a disk's file system it does at some point.
        let root = sample().dir.join(format!("trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("plugin");
        std::fs::create_dir_all(&dir).unwrap();
        let c = claim("lines");
        crate::test_copy(&sample().entry, &dir.join(&c.manifest.entry));
        let toml = format!("[plugin]\nid = \"sample-program\"\nname = \"Sample program\"\npublisher = \"Coxswain tests\"\nversion = \"1.0.0\"\ncontract = \"0.2\"\nkind = \"program\"\nentry = \"{}\"\narch = [\"{}\"]\n[[reads]]\nid = \"lines\"\nname = \"Sample\"\nextensions = [\"txt\"]\n", c.manifest.entry, std::env::consts::ARCH);
        std::fs::write(dir.join("plugin.toml"), &toml).unwrap();
        let c = registry::Claim { manifest: manifest::parse(toml.as_bytes()).unwrap(), dir: dir.clone(), read: "lines".into() };
        let config = root.join("config.toml");
        (Copy(root), c, config)
    }

    /// Trusts the copy in `c` as Settings would, in the config.toml at `config` beside `before`.
    fn trust(c: &registry::Claim, config: &Path, before: &str) {
        std::fs::write(config, before).unwrap();
        let f = registry::open_entry(&c.dir.join(&c.manifest.entry)).unwrap();
        let t = registry::fingerprint(&c.manifest, &c.dir, &f).unwrap();
        registry::set_trusted(config, &c.manifest.id, Some(t)).unwrap();
    }

    /// How an untrusted copy is run here: in the sandbox, or not at all and why.
    fn untrusted_runs(c: &registry::Claim, config: Option<&Path>) {
        match (super::super::sandbox::ready(), Program::of_in(c, config)) {
            (Ok(()), Ok(p)) => assert!(p.sandboxed()),
            (Err(why), Err(e)) if super::super::sandbox::HAS => assert_eq!(e, crate::t!("plugins.no_sandbox_here", "name" => "Sample program", "why" => why)),
            (ready, got) => panic!("{ready:?} {:?}", got.map(|p| p.sandboxed())),
        }
    }

    /// Trusted: the copy runs, unsandboxed.
    fn trusted_runs(c: &registry::Claim, config: &Path) -> bool {
        Program::of_in(c, Some(config)).is_ok_and(|p| !p.sandboxed())
    }

    #[test]
    fn a_program_runs_unsandboxed_only_once_it_is_trusted() {
        if !super::super::sandbox::HAS {
            return;
        }
        let (_root, c, config) = copy("untrusted");
        untrusted_runs(&c, None);
        untrusted_runs(&c, Some(&config));
        trust(&c, &config, "");
        assert!(trusted_runs(&c, &config));
        // The trust is the copy's: its id and the hashes of its entry and manifest, in a table
        // beside the other keys of `[plugins]`, which stay as they were.
        let before = "# mine\n[plugins]\noff = [\"foo/bar\"]\n\n[search]\nmeaning = false\n";
        trust(&c, &config, before);
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(text.starts_with("# mine\n[plugins]\noff = [\"foo/bar\"]\n"), "{text}");
        assert!(text.contains("[search]\nmeaning = false"), "{text}");
        assert!(text.contains("trusted = [{ id = \"sample-program\", program = \""), "{text}");
        assert!(trusted_runs(&c, &config));
        let cfg = crate::config::Config::lenient(&text);
        assert!(registry::trusts(&cfg.plugins.trusted, &c.manifest, &c.dir));
        // Taken back: not trusted, and the other keys still there.
        registry::set_trusted(&config, &c.manifest.id, None).unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(!text.contains("trusted") && text.contains("off = [\"foo/bar\"]") && text.contains("meaning = false"), "{text}");
        untrusted_runs(&c, Some(&config));
    }

    /// #1703: on a system without a sandbox for programs none runs, trusted or not, and what is
    /// said is why.
    #[test]
    fn without_a_sandbox_no_program_runs_even_trusted() {
        if super::super::sandbox::HAS {
            return;
        }
        let (_root, c, config) = copy("refused");
        trust(&c, &config, "");
        let why = crate::t!("plugins.untrusted", "name" => "Sample program");
        for config in [None, Some(&*config)] {
            assert_eq!(Program::of_in(&c, config).unwrap_err(), why);
        }
        assert_eq!(Program::new(&c.manifest, &c.dir).unwrap_err(), why);
        assert_eq!(super::super::install::not_here(&c.manifest), Some(why));
        assert!(!registry::trusts(&registry::trusted_in(Some(&config)), &c.manifest, &c.dir));
    }

    /// #1932: where a program is run by its path, one put in its place after it was hashed is
    /// not started.
    #[cfg(any(target_os = "macos", target_os = "openbsd", target_os = "netbsd"))]
    #[test]
    fn a_program_swapped_after_it_was_hashed_does_not_start() {
        for sandboxed in [false, true] {
            if sandboxed && !super::super::sandbox::HAS {
                return;
            }
            let own = Own::new(&format!("swap-{sandboxed}"), sandboxed);
            let f = file("x\n");
            let start = || own.p.start(Files::path(&f.0), &Limits::default()).map(|_| ());
            start().unwrap();
            let other = own.p.dir.join("other");
            std::fs::copy(&own.p.entry, &other).unwrap();
            std::fs::rename(&other, &own.p.entry).unwrap();
            match start() {
                Err(Error::Load(e)) => assert!(e.contains("changed since it was checked"), "{e}"),
                got => panic!("{got:?}"),
            }
        }
    }

    /// The memory a sandboxed program may have, however it asks for it (#1826, #1930, #1703):
    /// what is past `MEMORY`, or kept where nothing counts it, is refused (it ends, exit code 4)
    /// or the program is stopped. Its deadline only guards against a hang. One kind after the
    /// other, as each may take a GiB for real.
    #[test]
    fn a_sandboxed_program_gets_no_more_memory_than_its_cap() {
        if super::super::sandbox::ready().is_err() {
            return;
        }
        let mut kinds = vec!["private"];
        if cfg!(all(unix, not(target_os = "macos"))) {
            kinds.push("shared");
        }
        if cfg!(target_os = "openbsd") {
            kinds.push("filemap");
        }
        if cfg!(target_os = "freebsd") {
            kinds.extend(["shm-handle", "shm-window", "shm-private", "shm-sent", "shm-sent-alone", "shm-sent-bare", "shm-locks", "shm-untraced"]);
        }
        if cfg!(unix) {
            kinds.push("threads");
        }
        let own = Own::new("memory", true);
        let limits = Limits { deadline: crate::test_limit(Duration::from_secs(60)), ..Limits::default() };
        let mut wrong = Vec::new();
        for kind in kinds {
            let f = file("x\n");
            let got = Live::start(&own.p, &claim(kind), Files::path(&f.0), &Offer::terminal("en-GB", 80, 24), None, &limits, None).map(|_| ());
            eprintln!("{kind}: {got:?}");
            // What only Coxswain's look sees: stopped, not refused.
            let seen = kind == "threads" || kind.starts_with("shm-") && !matches!(kind, "shm-locks" | "shm-untraced");
            match got {
                Err(PE::Capped(m)) if m == Error::OutOfMemory.to_string() => {}
                Err(PE::Capped(m)) if !seen && m.contains(": 4)") => {}
                got => wrong.push((kind, got)),
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// OpenBSD lets a sandboxed program signal its process group (`kill(0, …)`): that is its own,
    /// not Coxswain's, so what it stops is itself.
    #[cfg(target_os = "openbsd")]
    #[test]
    fn a_sandboxed_program_can_signal_no_group_but_its_own() {
        let own = Own::new("group", true);
        let f = file("x\n");
        let mut p = own.p.start(Files::path(&f.0), &Limits::default()).unwrap();
        let pid = p.child.lock().unwrap().id() as libc::pid_t;
        // SAFETY: plain calls.
        let (its, ours) = unsafe { (libc::getpgid(pid), libc::getpgrp()) };
        // Before it is asked to: were it in this one's group, that would end the tests.
        assert_eq!(its, pid);
        assert_ne!(its, ours);
        match p.call::<()>(true, &Call::OpenText { kind: "killgroup" }) {
            Err(Error::Trap(m)) => assert!(m.contains("signal: 9"), "{m}"),
            got => panic!("{got:?}"),
        }
    }

    /// #1930: a sandboxed program that never rests between calls is stopped once it has taken
    /// `IDLE_CALLS` deadlines of processor time; a trusted one is let be.
    #[test]
    fn a_sandboxed_program_that_never_rests_between_calls_is_stopped() {
        if super::super::sandbox::ready().is_err() {
            return;
        }
        let own = Own::new("spin", true);
        let f = file("x\n");
        let mut p = own.p.start(Files::path(&f.0), &Limits { deadline: crate::test_limit(Duration::from_secs(10)), ..Limits::default() }).unwrap();
        p.call::<()>(true, &Call::OpenText { kind: "spin" }).unwrap().unwrap();
        p.deadline(Duration::from_millis(100));
        let until = Instant::now() + crate::test_limit(Duration::from_secs(60));
        while p.child.lock().unwrap().try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "still running");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(p.call::<()>(false, &Call::Text { cursor: 0 }), Err(Error::TimedOut)));
    }

    #[test]
    fn a_program_swapped_or_with_a_changed_manifest_is_not_trusted() {
        if !super::super::sandbox::HAS {
            return;
        }
        let (_root, c, config) = copy("swapped");
        trust(&c, &config, "");
        let entry = c.dir.join(&c.manifest.entry);
        let toml = c.dir.join("plugin.toml");
        let (was, manifest_was) = (std::fs::read(&entry).unwrap(), std::fs::read(&toml).unwrap());
        let trusted = || crate::config::Config::lenient(&std::fs::read_to_string(&config).unwrap()).plugins.trusted;
        assert!(trusted_runs(&c, &config) && registry::trusts(&trusted(), &c.manifest, &c.dir));
        // Another program under the same name: not trusted, and its trust warning is back.
        let mut other = was.clone();
        other.extend_from_slice(b"\0");
        std::fs::write(&entry, &other).unwrap();
        untrusted_runs(&c, Some(&config));
        assert!(!registry::trusts(&trusted(), &c.manifest, &c.dir));
        std::fs::write(&entry, &was).unwrap();
        assert!(trusted_runs(&c, &config));
        // Its manifest changed (one more read, a new name): not trusted either.
        std::fs::write(&toml, [&manifest_was[..], b"# changed\n"].concat()).unwrap();
        assert!(!trusted_runs(&c, &config));
        assert!(!registry::trusts(&trusted(), &c.manifest, &c.dir));
        std::fs::write(&toml, &manifest_was).unwrap();
        assert!(trusted_runs(&c, &config));
        // Changed in place right after it ran, one byte, its length and its time put back: no
        // answer kept a moment ago stands for it (#1933).
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&entry).unwrap();
        let time = f.metadata().unwrap().modified().unwrap();
        let mut other = was.clone();
        *other.last_mut().unwrap() ^= 1;
        std::io::Write::write_all(&mut &f, &other).unwrap();
        f.set_modified(time).unwrap();
        drop(f);
        assert!(!trusted_runs(&c, &config));
        assert!(!registry::trusts(&trusted(), &c.manifest, &c.dir));
    }

    /// #1933: a write through a shared mapping moves a file's change time only at a page's first
    /// write since it was written back. Changed through a mapping written to before it was hashed,
    /// a program is not trusted all the same.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn a_program_changed_through_a_mapping_is_not_trusted() {
        use std::os::fd::AsRawFd as _;
        let (_root, c, config) = copy("mapped");
        let f = std::fs::OpenOptions::new().read(true).write(true).open(c.dir.join(&c.manifest.entry)).unwrap();
        let len = f.metadata().unwrap().len() as usize;
        // SAFETY: a shared mapping of a whole file of the test's own, used only within `len`.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, f.as_raw_fd(), 0) };
        assert_ne!(at, libc::MAP_FAILED);
        // SAFETY: the file's last byte.
        let last = unsafe { at.cast::<u8>().add(len - 1) };
        // SAFETY: as above; the page is made dirty and nothing in it changes.
        let was = unsafe { last.read_volatile() };
        unsafe { last.write_volatile(was) };
        trust(&c, &config, "");
        assert!(trusted_runs(&c, &config));
        // SAFETY: as above.
        unsafe { last.write_volatile(was ^ 1) };
        assert!(!trusted_runs(&c, &config));
        // SAFETY: the mapping made above, not used after.
        unsafe { libc::munmap(at, len) };
        assert!(!trusted_runs(&c, &config));
    }

    /// A program someone holds open for writing: the bytes hashed are the old ones, the rest of the
    /// write is still to come. It does not start as it was hashed, and the next start, the write
    /// done, hashes the new bytes. On Windows it is not even opened.
    /// illumos starts such a file, and of macOS it is not known. NetBSD starts no program (it has no
    /// sandbox); should it one day, its execvp tries such a file again for ever: call execve there.
    #[cfg(any(windows, target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
    #[test]
    fn a_program_being_written_as_it_is_hashed_does_not_start_as_it_was() {
        if !super::super::sandbox::HAS {
            return;
        }
        let (_root, c, config) = copy("writing");
        trust(&c, &config, "");
        let entry = c.dir.join(&c.manifest.entry);
        let was = std::fs::read(&entry).unwrap();
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(&entry).unwrap();
        let time = f.metadata().unwrap().modified().unwrap();
        // The write has begun, and its first bytes are what they were.
        std::io::Write::write_all(&mut f, &was[..was.len() / 2]).unwrap();
        #[cfg(windows)]
        {
            const ERROR_SHARING_VIOLATION: i32 = 32;
            let e = Program::open(entry.clone(), c.dir.clone(), false).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(ERROR_SHARING_VIOLATION));
            assert!(!trusted_runs(&c, &config));
        }
        #[cfg(not(windows))]
        {
            let p = Program::of_in(&c, Some(&config)).unwrap();
            assert!(!p.sandboxed(), "hashed as it still is");
            let e = p.spawn().map(|(mut child, ..)| {
                let _ = child.kill();
                child.wait()
            });
            assert_eq!(e.unwrap_err().raw_os_error(), Some(libc::ETXTBSY));
        }
        let mut rest = was[was.len() / 2..].to_vec();
        *rest.last_mut().unwrap() ^= 1;
        std::io::Write::write_all(&mut f, &rest).unwrap();
        f.set_modified(time).unwrap();
        drop(f);
        assert!(!trusted_runs(&c, &config));
    }

    /// A program nobody trusted is not hashed, and only a hash taken at this start leads out of the
    /// sandbox, whatever else is missing, unreadable or wrong.
    #[test]
    fn a_program_is_hashed_only_when_trusted_and_unsandboxed_only_when_hashed() {
        if !super::super::sandbox::HAS {
            return;
        }
        let (_root, c, config) = copy("unhashed");
        let of = |config: Option<&Path>| {
            let before = registry::HASHED.with(|n| n.get());
            let unsandboxed = Program::of_in(&c, config).is_ok_and(|p| !p.sandboxed());
            let hashed = registry::HASHED.with(|n| n.get()) - before;
            assert!(!unsandboxed || hashed > 0, "unsandboxed, and not hashed");
            (unsandboxed, hashed > 0)
        };
        // No config.toml, an empty one, another program's trust: not hashed.
        assert_eq!(of(None), (false, false));
        assert_eq!(of(Some(&config)), (false, false));
        std::fs::write(&config, "").unwrap();
        assert_eq!(of(Some(&config)), (false, false));
        trust(&c, &config, "");
        let ok = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, ok.replace(&c.manifest.id, "another-program")).unwrap();
        assert_eq!(of(Some(&config)), (false, false));
        // Trusted: hashed at each start.
        std::fs::write(&config, &ok).unwrap();
        assert_eq!(of(Some(&config)), (true, true));
        assert_eq!(of(Some(&config)), (true, true));
        // Each of its hashes wrong or empty, or a mistake in the file: never unsandboxed.
        let t = crate::config::Config::lenient(&ok).plugins.trusted.remove(0);
        for h in [&t.program, &t.manifest, &t.web] {
            for wrong in ["", "0"] {
                std::fs::write(&config, ok.replacen(h.as_str(), wrong, 1)).unwrap();
                assert!(!of(Some(&config)).0, "{h} as {wrong:?}");
            }
        }
        std::fs::write(&config, format!("{ok}\nno such line")).unwrap();
        assert_eq!(of(Some(&config)), (false, false));
        // Its manifest, then its entry, gone: neither trusted nor run.
        std::fs::write(&config, &ok).unwrap();
        for f in ["plugin.toml", c.manifest.entry.as_str()] {
            std::fs::remove_file(c.dir.join(f)).unwrap();
            assert!(Program::of_in(&c, Some(&config)).is_err(), "{f}");
        }
    }

    /// What a start costs by the program's size: `COXSWAIN_MEASURE_START=1 cargo test --release -p
    /// coxswain-core --lib measure_a_start -- --ignored --nocapture`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "a measurement: COXSWAIN_MEASURE_START"]
    fn measure_a_start() {
        if std::env::var_os("COXSWAIN_MEASURE_START").is_none() {
            return;
        }
        use std::os::fd::AsRawFd as _;
        for size in [0, 5_000_000, 100_000_000u64] {
            let (_root, c, config) = copy("measure");
            let entry = c.dir.join(&c.manifest.entry);
            let f = std::fs::OpenOptions::new().append(true).open(&entry).unwrap();
            // Bytes no file system packs or shares; an ELF file may be followed by any.
            let mut x = 0x9E37_79B9_7F4A_7C15u64;
            let more = size.saturating_sub(f.metadata().unwrap().len()) / 8;
            let pad: Vec<u8> = (0..more).flat_map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x.to_le_bytes() }).collect();
            std::io::Write::write_all(&mut &f, &pad).unwrap();
            f.sync_all().unwrap();
            drop(f);
            trust(&c, &config, "");
            for cold in [true, false] {
                let mut took: Vec<[Duration; 2]> = (0..15)
                    .map(|_| {
                        let f = std::fs::File::open(&entry).unwrap();
                        // SAFETY: advice for the file's own descriptor.
                        if cold { assert_eq!(unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) }, 0) }
                        drop(f);
                        let t = Instant::now();
                        let p = Program::of_in(&c, Some(&config)).unwrap();
                        assert!(!p.sandboxed());
                        let checked = t.elapsed();
                        let (mut child, stdin, ..) = p.spawn().unwrap();
                        let all = t.elapsed();
                        drop(stdin);
                        child.wait().unwrap();
                        [checked, all]
                    })
                    .collect();
                took.sort();
                let len = std::fs::metadata(&entry).unwrap().len();
                println!("{len} bytes, {}: check median {:?} (least {:?}), with the start {:?}", if cold { "cold" } else { "warm" }, took[7][0], took[0][0], took[7][1]);
            }
        }
    }

    #[test]
    fn a_config_that_cannot_be_read_cleanly_trusts_nothing() {
        if !super::super::sandbox::HAS {
            return;
        }
        let (_root, c, config) = copy("unreadable");
        trust(&c, &config, "");
        let good = std::fs::read_to_string(&config).unwrap();
        assert!(trusted_runs(&c, &config));
        // A mistake anywhere in the file (one being edited): nothing is trusted, not what was
        // read before.
        std::fs::write(&config, format!("{good}\n[search\nmeaning = 3\n")).unwrap();
        untrusted_runs(&c, Some(&config));
        assert!(registry::trusted_in(Some(&config)).is_empty());
        // A config.toml that is a folder, or not there.
        std::fs::remove_file(&config).unwrap();
        std::fs::create_dir(&config).unwrap();
        untrusted_runs(&c, Some(&config));
        std::fs::remove_dir(&config).unwrap();
        untrusted_runs(&c, Some(&config));
    }

    /// Only what is hashed may sit beside the program: another file there (a library it would
    /// load) keeps it from being trusted or started; its `web/` is hashed with it.
    #[test]
    fn a_program_with_an_unhashed_file_beside_it_or_a_changed_web_folder_is_not_trusted() {
        if !super::super::sandbox::HAS {
            return;
        }
        let (_root, c, config) = copy("beside");
        let trusted = || crate::config::Config::lenient(&std::fs::read_to_string(&config).unwrap()).plugins.trusted;
        // Trusted: it runs, unsandboxed. Not trusted: in the sandbox, where there is one.
        let unsandboxed = || Program::of_in(&c, Some(&config)).is_ok_and(|p| !p.sandboxed());
        let lib = c.dir.join("libhelper.so");
        std::fs::write(&lib, b"not hashed").unwrap();
        let f = registry::open_entry(&c.dir.join(&c.manifest.entry)).unwrap();
        assert!(registry::fingerprint(&c.manifest, &c.dir, &f).is_err(), "not trusted with it there");
        std::fs::remove_file(&lib).unwrap();
        trust(&c, &config, "");
        assert!(unsandboxed());
        std::fs::write(&lib, b"dropped in after").unwrap();
        let stray = crate::t!("plugins.stray", "name" => "Sample program", "file" => "libhelper.so");
        assert_eq!(Program::of_in(&c, Some(&config)).unwrap_err(), stray, "the file is named");
        assert!(!registry::trusts(&trusted(), &c.manifest, &c.dir));
        std::fs::remove_file(&lib).unwrap();
        assert!(unsandboxed());
        // A web/ folder that was not there, then one changed after it was trusted.
        let web = c.dir.join("web");
        std::fs::create_dir_all(web.join("js")).unwrap();
        std::fs::write(web.join("js/app.js"), b"one").unwrap();
        assert!(!unsandboxed(), "web/ added");
        trust(&c, &config, "");
        assert!(unsandboxed());
        std::fs::write(web.join("js/app.js"), b"two").unwrap();
        assert!(!unsandboxed(), "web/ changed");
        std::fs::write(web.join("js/app.js"), b"one").unwrap();
        assert!(unsandboxed());
        std::fs::rename(web.join("js/app.js"), web.join("js/other.js")).unwrap();
        assert!(!unsandboxed(), "a file renamed in web/");
    }

    /// The entry is a plain file, never a link or a folder; on Windows an `.exe`, as anything
    /// else would let `<entry>.exe` run in its place.
    #[test]
    fn an_entry_is_a_plain_file_and_on_windows_an_exe() {
        let (_root, c, _config) = copy("plain");
        let entry = c.dir.join(&c.manifest.entry);
        std::fs::remove_file(&entry).unwrap();
        std::fs::create_dir(&entry).unwrap();
        assert!(Program::new(&c.manifest, &c.dir).is_err(), "a folder");
        std::fs::remove_dir(&entry).unwrap();
        #[cfg(unix)]
        {
            let real = c.dir.parent().unwrap().join("real");
            std::fs::copy(&sample().entry, &real).unwrap();
            std::os::unix::fs::symlink(&real, &entry).unwrap();
            assert!(Program::new(&c.manifest, &c.dir).is_err(), "a link");
            assert!(registry::open_entry(&entry).is_err());
        }
        assert!(registry::runnable("tool.exe", true) && registry::runnable("TOOL.EXE", true));
        assert!(!registry::runnable("tool", true) && !registry::runnable("tool.bat", true) && !registry::runnable(".exe", true));
        assert!(registry::runnable("tool", false));
        // `plugin_program` beside `plugin_program.exe`: refused before anything is opened.
        #[cfg(windows)]
        {
            std::fs::copy(&sample().entry, c.dir.join("plugin_program.exe")).unwrap();
            let mut m = c.manifest.clone();
            m.entry = "plugin_program".into();
            assert!(Program::new(&m, &c.dir).is_err());
        }
    }

    /// The twin of the sealed plugins' fuel store (`tests.rs`): after the longer open, a
    /// program's store of call time holds `TANK_CALLS` calls of its session's deadline, not of
    /// the open's, and only the user's input fills it again.
    #[test]
    fn a_programs_store_holds_as_many_calls_as_a_sealed_plugins() {
        let (_f, l) = open("lines", "x\n", &Limits::default());
        let mut l = l.unwrap();
        let (call, store) = l.fuel();
        assert_eq!(call, 2_000_000_000, "a call's deadline after the open, in nanoseconds");
        assert!(store <= call * u64::from(TANK_CALLS), "{store} ns of store for {call} ns calls");
        // Ticks take from it, at least a twentieth of a call each; a key fills it again.
        l.event(Event::Tick).unwrap();
        let after = l.fuel().1;
        assert!(after <= store - call / 20, "{store} then {after}");
        l.event(Event::Press("count", None)).unwrap();
        assert!(l.fuel().1 >= call * u64::from(TANK_CALLS) - call, "{}", l.fuel().1);
    }
}
