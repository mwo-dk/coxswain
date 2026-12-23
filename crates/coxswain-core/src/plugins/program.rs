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
//! the three pipes (on Unix no other handle; on Windows std's spawn passes the handles marked
//! inheritable, which #1204's CreateProcess with a handle list ends). Each call has its deadline (a watchdog stops the process past
//! it), the session a store of call time that only the user's input fills, the process
//! `MEMORY`, and one answer `MAX_ANSWER` of JSON. It is stopped by its own PID only, when the
//! session ends or a cap is passed; never a group.

use super::{Error, Limits, Usage};
use crate::preview::Files;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A program's memory: private memory on Linux and OpenBSD (`RLIMIT_DATA`, so a runtime's
/// reservations do not count), its address space on the other BSDs and illumos (`RLIMIT_AS`), a
/// job's limit on Windows, and its footprint, watched, on macOS, which enforces neither.
pub const MEMORY: u64 = 1 << 30;
/// One answer at most, as JSON: a 32 MiB tile written as numbers fits.
pub const MAX_ANSWER: u64 = 160 * 1024 * 1024;
/// What the program writes to stderr is kept up to this, for `coxswain --plugin test`.
const KEEP_ERR: usize = 64 * 1024;
/// The session's store of call time: this many calls' deadlines, filled again by the user's input.
const TANK_CALLS: u32 = 100;
/// How often the watchdog looks at a program's footprint (macOS).
#[cfg(target_os = "macos")]
const LOOK: Duration = Duration::from_millis(250);
/// How often a running call looks at its Stops (a sealed plugin looks at each tick).
const STOP_TICK: Duration = Duration::from_millis(50);

/// A program plugin, ready to start: its entry, opened, and the folder it runs in. On FreeBSD,
/// illumos, Linux and Android the process runs the very file opened (`fexecve`), so the copy
/// whose hash trust checked is the one that runs, and the program keeps that descriptor, open
/// for reading only, as a `#!` script's interpreter reads it; on Windows the file is open
/// without sharing writes or renames until it has started.
#[derive(Debug, Clone)]
pub struct Program {
    pub entry: PathBuf,
    pub dir: PathBuf,
    file: Arc<std::fs::File>,
}

impl Program {
    /// The program `entry`, opened, to run in `dir`.
    pub fn open(entry: PathBuf, dir: PathBuf) -> std::io::Result<Program> {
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
        Ok(Program { entry, dir, file: Arc::new(file) })
    }

    /// The installed program `m` names in `dir`, trusted or not (`--plugin test` of a folder).
    pub fn new(m: &super::manifest::Manifest, dir: &Path) -> Result<Program, String> {
        if !super::registry::runnable(&m.entry, cfg!(windows)) {
            return Err(crate::t!("plugin.program_exe", "entry" => super::content::plain_error(&m.entry)));
        }
        Program::open(dir.join(&m.entry), dir.to_path_buf()).map_err(|e| format!("{}: {e}", m.entry))
    }

    /// The program of an installed plugin, when it may run: the very copy the user trusted (its
    /// entry and manifest hashed now, from the file that will run), as no system sandboxes
    /// programs yet (#1204). Otherwise why not, for the preview to say.
    pub fn of(c: &super::registry::Claim) -> Result<Program, String> {
        Program::of_in(c, crate::config::Config::path().as_deref())
    }

    /// `of`, with trust read from the config.toml at `config` (none: nothing is trusted).
    fn of_in(c: &super::registry::Claim, config: Option<&Path>) -> Result<Program, String> {
        let untrusted = || crate::t!("plugins.untrusted", "name" => c.manifest.name);
        let trusted = super::registry::trusted_in(config);
        if !trusted.iter().any(|t| t.id == c.manifest.id) {
            return Err(untrusted());
        }
        // Nothing beside it that trust did not hash, named so a stray `.DS_Store` can be found.
        match super::registry::stray(&c.dir, &c.manifest.entry) {
            Ok(None) => {}
            Ok(Some(file)) => return Err(crate::t!("plugins.stray", "name" => c.manifest.name, "file" => super::content::plain_error(&file))),
            Err(_) => return Err(untrusted()),
        }
        // The manifest hashed is the one in use: read once, and the same as the claim's.
        let toml = super::install::read_plain(&c.dir.join("plugin.toml"), super::manifest::MAX_BYTES).map_err(|_| untrusted())?;
        if super::manifest::parse(&toml).ok().as_ref() != Some(&c.manifest) {
            return Err(untrusted());
        }
        let p = Program::new(&c.manifest, &c.dir)?;
        match super::registry::fingerprint_of(&c.manifest, &c.dir, &toml, &p.file) {
            Ok(now) if trusted.contains(&now) => Ok(p),
            _ => Err(untrusted()),
        }
    }

    /// The program started on `files`: its `open` (or `open-text`) and the calls after it share
    /// `limits.deadline` until `Process::deadline` is set.
    pub(super) fn start(&self, files: Files, limits: &Limits) -> Result<Process, Error> {
        self.start_stopped(files, limits, &[])
    }

    /// `start`, its every call stopped, the program with it, within a tick once one of `stops`
    /// is set (a Stop), as a sealed plugin's.
    pub(super) fn start_stopped(&self, files: Files, limits: &Limits, stops: &[Arc<AtomicBool>]) -> Result<Process, Error> {
        let mut c = Command::new(&self.entry);
        c.env_clear().current_dir(&self.dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            // What DLLs need to load, and nothing else.
            if let Some(root) = std::env::var_os("SystemRoot") {
                c.env("SystemRoot", root);
            }
            // CREATE_NO_WINDOW: the desktop app's child flashes no console.
            std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
        }
        #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "illumos"))]
        let (fd, arg0) = {
            use std::os::unix::ffi::OsStrExt as _;
            let name = self.entry.file_name().unwrap_or_default().as_bytes();
            (std::os::fd::AsRawFd::as_raw_fd(&*self.file), std::ffi::CString::new(name).map_err(|e| Error::Load(e.to_string()))?)
        };
        #[cfg(unix)]
        // SAFETY: the closure runs in the child between fork and exec and calls only
        // async-signal-safe functions (setrlimit, fcntl, getrlimit, fexecve), allocating nothing.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut c, move || {
                limit_self();
                close_others();
                // Stopped when Coxswain ends, however it ends (FreeBSD's is the process's, not
                // the spawning thread's as Linux's is).
                #[cfg(target_os = "freebsd")]
                {
                    let sig: libc::c_int = libc::SIGKILL;
                    libc::procctl(libc::P_PID, 0, libc::PROC_PDEATHSIG_CTL, (&raw const sig).cast_mut().cast());
                }
                // The file whose hash was checked, not whatever its path names by now; open in
                // the program, so a `#!` script's interpreter can read it as /dev/fd/n.
                #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "illumos"))]
                {
                    libc::fcntl(fd, libc::F_SETFD, 0);
                    // From its start: FreeBSD's /dev/fd/n shares this offset with a script's
                    // interpreter.
                    libc::lseek(fd, 0, libc::SEEK_SET);
                    let argv = [arg0.as_ptr(), std::ptr::null()];
                    let envp: [*const libc::c_char; 1] = [std::ptr::null()];
                    fexecve(fd, argv.as_ptr(), envp.as_ptr());
                    return Err(std::io::Error::last_os_error());
                }
                #[allow(unreachable_code)]
                Ok(())
            });
        }
        let mut child = c.spawn().map_err(|e| Error::Load(format!("the program cannot be started: {e}")))?;
        #[cfg(windows)]
        let job = match job_for(&child) {
            Some(j) => j,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Load(format!("the program cannot be held to its limits: {}", std::io::Error::last_os_error())));
            }
        };
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Load("the program cannot be started".into()));
        };
        let pid = child.id();
        let err = Arc::new(Mutex::new((Vec::new(), 0u64)));
        // The pipes are read and written by threads of their own, never joined: a child the
        // program started may hold them open after it is gone, and no call waits past its
        // deadline for them. stderr is kept up to `KEEP_ERR`, the rest dropped, so the program
        // never blocks on it.
        let threads = (|| {
            let err = err.clone();
            std::thread::Builder::new().name("plugin-stderr".into()).spawn(move || drain(stderr, &err))?;
            Ok::<_, std::io::Error>((In::new(stdin)?, Out::new(stdout)?))
        })();
        let (stdin, stdout) = match threads {
            Ok(t) => t,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Load(e.to_string()));
            }
        };
        let child = Arc::new(Mutex::new(child));
        let watch = Arc::new(Watch { stops: stops.to_vec(), ..Watch::default() });
        let dog = {
            let (watch, child) = (watch.clone(), child.clone());
            std::thread::Builder::new().name("plugin-watchdog".into()).spawn(move || watch.run(&child, pid))
        };
        let dog = match dog {
            Ok(d) => d,
            Err(e) => {
                let mut c = child.lock().unwrap_or_else(|e| e.into_inner());
                let _ = c.kill();
                let _ = c.wait();
                return Err(Error::Load(e.to_string()));
            }
        };
        Ok(Process {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            files,
            open: Vec::new(),
            watch,
            dog: Some(dog),
            err,
            limits: limits.clone(),
            tank: limits.deadline * TANK_CALLS,
            dead: false,
            floor: Duration::ZERO,
            opening: Some(Instant::now() + limits.deadline),
            usage: Usage::default(),
            #[cfg(windows)]
            _job: job,
        })
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
use libc::fexecve;
// illumos has it (POSIX 2008), the libc crate declares it for Solaris only.
#[cfg(target_os = "illumos")]
unsafe extern "C" {
    fn fexecve(fd: libc::c_int, argv: *const *const libc::c_char, envp: *const *const libc::c_char) -> libc::c_int;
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
}

#[derive(Default)]
struct Watched {
    until: Option<Instant>,
    /// The deadline passed and the program was stopped.
    late: bool,
    /// Its footprint passed `MEMORY` and it was stopped (macOS).
    large: bool,
    done: bool,
}

impl Watch {
    /// Stops the program, by its own PID, when a call's deadline passes (or, on macOS, when its
    /// footprint passes `MEMORY`), until the process is dropped.
    fn run(&self, child: &Mutex<Child>, _pid: u32) {
        let mut w = self.m.lock().unwrap_or_else(|e| e.into_inner());
        while !w.done {
            #[cfg(target_os = "macos")]
            if super::cache::resident(_pid).is_some_and(|r| r > MEMORY) {
                w.large = true;
                let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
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
            #[cfg(target_os = "macos")]
            let wait = Some(wait.map_or(LOOK, |d| d.min(LOOK)));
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
    stdin: In,
    stdout: BufReader<Out>,
    files: Files,
    /// The files it asked for, each opened at its first `size` or `read`, with its size then.
    open: Vec<Option<(crate::preview::Reader, u64)>>,
    watch: Arc<Watch>,
    dog: Option<std::thread::JoinHandle<()>>,
    err: Arc<Mutex<(Vec<u8>, u64)>>,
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
    #[cfg(windows)]
    _job: Job,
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
        // By its own PID, then reaped; never a group.
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = c.kill();
        let _ = c.wait();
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
        // Anything it started goes with it, as the job's limit holds them all.
        #[cfg(windows)]
        // SAFETY: the job's own handle, open while `self` is.
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self._job.0, 1);
        }
        self.kill();
    }

    /// Stopped by its own PID and reaped; never a group.
    fn kill(&self) {
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = c.kill();
        let _ = c.wait();
    }

    /// One call: `input` when it is made for the user (it fills the store again). The answer,
    /// or the program's own refusal; a broken wire, an end or a cap leaves the process dead.
    pub(super) fn call<T: DeserializeOwned>(&mut self, input: bool, call: &Call<'_>) -> Result<Result<T, String>, Error> {
        if self.dead {
            return Err(Error::Trap("the plugin is not running".into()));
        }
        if input {
            self.tank = self.limits.deadline * TANK_CALLS;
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
        self.usage = Usage { fuel: 0, memory: 0, output: kept, output_dropped: dropped };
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
    fn ended(&self) -> Option<String> {
        for _ in 0..50 {
            if let Ok(Some(s)) = self.child.lock().unwrap_or_else(|e| e.into_inner()).try_wait() {
                return Some(format!("the program ended ({s})"));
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
                    let size = self.file(f).map(|f| f.1);
                    self.reply(&serde_json::json!({ "size": size }), &[])?;
                }
                Said::Read(f, offset, length) => {
                    if length > super::limits::MAX_READ {
                        return Err(format!("read of {length} bytes asked for, at most {}", super::limits::MAX_READ));
                    }
                    let bytes = match self.file(f) {
                        Some((r, size)) if offset <= *size => {
                            // Never past the size the program was told, even when the file grows.
                            let take = u64::from(length).min(*size - offset);
                            let mut buf = Vec::new();
                            r.seek(SeekFrom::Start(offset)).and_then(|_| r.take(take).read_to_end(&mut buf)).map_err(|e| e.to_string())?;
                            Some(buf)
                        }
                        _ => None,
                    };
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

    /// File `n`, opened at its first use as the apps open it, a plain file only.
    fn file(&mut self, n: u32) -> Option<&mut (crate::preview::Reader, u64)> {
        let i = n as usize;
        if n >= self.files.len() {
            return None;
        }
        if i >= self.open.len() {
            self.open.resize_with(i + 1, || None);
        }
        if self.open[i].is_none() {
            let f = self.files.open(n).ok()?;
            let meta = f.metadata().ok().filter(|m| m.is_file())?;
            self.open[i] = Some((f, meta.len()));
        }
        self.open[i].as_mut()
    }
}

/// One line from the program, decoded as it streams: at most `MAX_ANSWER` bytes, serde_json's
/// nesting limit, nothing but spaces after the value on its line.
fn read_said<T: DeserializeOwned>(r: &mut BufReader<Out>) -> Result<Said<T>, String> {
    // One byte past the cap: an answer that reaches it is over it.
    let mut capped = Capped { r: &mut *r, left: MAX_ANSWER + 1 };
    let said = {
        let mut de = serde_json::Deserializer::from_reader(&mut capped);
        serde::Deserialize::deserialize(&mut de)
    };
    let over = capped.left == 0;
    let said = match said {
        _ if over => return Err(format!("an answer of more than {} MiB", MAX_ANSWER >> 20)),
        Ok(s) => s,
        Err(e) if e.is_eof() => return Err("the program closed its output".into()),
        Err(e) => return Err(format!("an answer that is not the contract's JSON: {e}")),
    };
    // The rest of its line: spaces only, at most a few.
    let mut rest = Vec::new();
    r.take(64).read_until(b'\n', &mut rest).map_err(|e| e.to_string())?;
    if rest.last() != Some(&b'\n') || !rest.iter().all(|b| b.is_ascii_whitespace()) {
        return Err("an answer that is not one JSON value on its own line".into());
    }
    Ok(said)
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
    fn new(mut out: ChildStdout) -> std::io::Result<Out> {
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
    fn new(mut stdin: ChildStdin) -> std::io::Result<In> {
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

/// A reader that gives at most `left` bytes, then reads as at its end.
struct Capped<'r, R> {
    r: &'r mut R,
    left: u64,
}

impl<R: Read> Read for Capped<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (buf.len() as u64).min(self.left) as usize;
        if n == 0 {
            return Ok(0);
        }
        let got = self.r.read(&mut buf[..n])?;
        self.left -= got as u64;
        Ok(got)
    }
}

/// Reads stderr to its end: the first `KEEP_ERR` bytes since the last call kept, the rest counted.
fn drain(mut e: impl Read, into: &Mutex<(Vec<u8>, u64)>) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = e.read(&mut buf) {
        if n == 0 {
            break;
        }
        let mut k = into.lock().unwrap_or_else(|e| e.into_inner());
        let room = KEEP_ERR.saturating_sub(k.0.len()).min(n);
        k.0.extend_from_slice(&buf[..room]);
        k.1 += (n - room) as u64;
    }
}

/// In the child before exec: no core file, and `MEMORY`.
#[cfg(unix)]
fn limit_self() {
    let set = |what, n: u64| {
        let r = libc::rlimit { rlim_cur: n as libc::rlim_t, rlim_max: n as libc::rlim_t };
        // SAFETY: setrlimit reads the struct it is given.
        unsafe { libc::setrlimit(what, &r) };
    };
    set(libc::RLIMIT_CORE, 0);
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "openbsd"))]
    set(libc::RLIMIT_DATA, MEMORY);
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "openbsd")))]
    set(libc::RLIMIT_AS, MEMORY);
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

/// A job holding the program to `MEMORY`, which stops it (and anything it started) when
/// Coxswain closes the job's handle (`Process`'s drop) or ends.
#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for Job {}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the job's own handle, closed once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

#[cfg(windows)]
/// None when the job could not be made or the program put in it: then it is not run, as it
/// would have no memory cap and nothing to stop what it starts.
fn job_for(child: &Child) -> Option<Job> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    // SAFETY: a job of our own, its limit struct zeroed then filled, for the child's own handle.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let job = Job(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        info.ProcessMemoryLimit = MEMORY as usize;
        if SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const info).cast(), std::mem::size_of_val(&info) as u32) == 0
            || AssignProcessToJobObject(job.0, child.as_raw_handle() as _) == 0
        {
            return None;
        }
        Some(job)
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
        assert!(entry.is_file(), "{} is built by `cargo build -p coxswain-core --features plugins --example plugin_program`", entry.display());
        Program::open(entry.clone(), entry.parent().unwrap().to_path_buf()).unwrap()
    }

    /// The sample's claim, its read `kind` saying what it does.
    fn claim(kind: &str) -> registry::Claim {
        let toml = format!(
            "[plugin]\nid = \"sample-program\"\nname = \"Sample program\"\npublisher = \"Coxswain tests\"\nversion = \"1.0.0\"\ncontract = \"0.2\"\nkind = \"program\"\nentry = \"plugin_program{}\"\narch = [\"{}\"]\n[[reads]]\nid = \"{kind}\"\nname = \"Sample\"\nextensions = [\"txt\"]\n",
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
        let mut capped = Capped { r: &mut &b"{\"ok\":[1,2,3]}"[..], left: 6 };
        let mut de = serde_json::Deserializer::from_reader(&mut capped);
        assert!(<Said<Vec<u8>> as serde::Deserialize>::deserialize(&mut de).is_err(), "cut at 6 bytes");
        let mut capped = Capped { r: &mut &b"{\"read\":[0,10,20]}"[..], left: 100 };
        let mut de = serde_json::Deserializer::from_reader(&mut capped);
        assert!(matches!(<Said<()> as serde::Deserialize>::deserialize(&mut de), Ok(Said::Read(0, 10, 20))));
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
        let root = std::env::temp_dir().join(format!("coxswain-program-trust-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("plugin");
        std::fs::create_dir_all(&dir).unwrap();
        let c = claim("lines");
        std::fs::copy(&sample().entry, dir.join(&c.manifest.entry)).unwrap();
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

    #[test]
    fn a_program_is_not_run_until_it_is_trusted() {
        let (_root, c, config) = copy("untrusted");
        let untrusted = crate::t!("plugins.untrusted", "name" => "Sample program");
        assert_eq!(Program::of_in(&c, None).unwrap_err(), untrusted);
        assert_eq!(Program::of_in(&c, Some(&config)).unwrap_err(), untrusted, "no config.toml");
        trust(&c, &config, "");
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        // The trust is the copy's: its id and the hashes of its entry and manifest, in a table
        // beside the other keys of `[plugins]`, which stay as they were.
        let before = "# mine\n[plugins]\noff = [\"foo/bar\"]\n\n[search]\nmeaning = false\n";
        trust(&c, &config, before);
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(text.starts_with("# mine\n[plugins]\noff = [\"foo/bar\"]\n"), "{text}");
        assert!(text.contains("[search]\nmeaning = false"), "{text}");
        assert!(text.contains("trusted = [{ id = \"sample-program\", program = \""), "{text}");
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        let cfg = crate::config::Config::lenient(&text);
        assert!(registry::trusts(&cfg.plugins.trusted, &c.manifest, &c.dir));
        // Taken back: not trusted, and the other keys still there.
        registry::set_trusted(&config, &c.manifest.id, None).unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(!text.contains("trusted") && text.contains("off = [\"foo/bar\"]") && text.contains("meaning = false"), "{text}");
        assert_eq!(Program::of_in(&c, Some(&config)).unwrap_err(), untrusted);
    }

    #[test]
    fn a_program_swapped_or_with_a_changed_manifest_is_not_trusted() {
        let (_root, c, config) = copy("swapped");
        trust(&c, &config, "");
        let entry = c.dir.join(&c.manifest.entry);
        let toml = c.dir.join("plugin.toml");
        let (was, manifest_was) = (std::fs::read(&entry).unwrap(), std::fs::read(&toml).unwrap());
        let trusted = || crate::config::Config::lenient(&std::fs::read_to_string(&config).unwrap()).plugins.trusted;
        assert!(Program::of_in(&c, Some(&config)).is_ok() && registry::trusts(&trusted(), &c.manifest, &c.dir));
        // Another program under the same name: not trusted, and its trust warning is back.
        let mut other = was.clone();
        other.extend_from_slice(b"\0");
        std::fs::write(&entry, &other).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err());
        assert!(!registry::trusts(&trusted(), &c.manifest, &c.dir));
        std::fs::write(&entry, &was).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        // Its manifest changed (one more read, a new name): not trusted either.
        std::fs::write(&toml, [&manifest_was[..], b"# changed\n"].concat()).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err());
        assert!(!registry::trusts(&trusted(), &c.manifest, &c.dir));
    }

    #[test]
    fn a_config_that_cannot_be_read_cleanly_trusts_nothing() {
        let (_root, c, config) = copy("unreadable");
        trust(&c, &config, "");
        let good = std::fs::read_to_string(&config).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        // A mistake anywhere in the file (one being edited): nothing is trusted, not what was
        // read before.
        std::fs::write(&config, format!("{good}\n[search\nmeaning = 3\n")).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err());
        assert!(registry::trusted_in(Some(&config)).is_empty());
        // A config.toml that is a folder, or not there.
        std::fs::remove_file(&config).unwrap();
        std::fs::create_dir(&config).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err());
        std::fs::remove_dir(&config).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err());
    }

    /// Only what is hashed may sit beside the program: another file there (a library it would
    /// load) keeps it from being trusted or started; its `web/` is hashed with it.
    #[test]
    fn a_program_with_an_unhashed_file_beside_it_or_a_changed_web_folder_is_not_trusted() {
        let (_root, c, config) = copy("beside");
        let trusted = || crate::config::Config::lenient(&std::fs::read_to_string(&config).unwrap()).plugins.trusted;
        let lib = c.dir.join("libhelper.so");
        std::fs::write(&lib, b"not hashed").unwrap();
        let f = registry::open_entry(&c.dir.join(&c.manifest.entry)).unwrap();
        assert!(registry::fingerprint(&c.manifest, &c.dir, &f).is_err(), "not trusted with it there");
        std::fs::remove_file(&lib).unwrap();
        trust(&c, &config, "");
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        std::fs::write(&lib, b"dropped in after").unwrap();
        let stray = crate::t!("plugins.stray", "name" => "Sample program", "file" => "libhelper.so");
        assert_eq!(Program::of_in(&c, Some(&config)).unwrap_err(), stray, "the file is named");
        assert!(!registry::trusts(&trusted(), &c.manifest, &c.dir));
        std::fs::remove_file(&lib).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        // A web/ folder that was not there, then one changed after it was trusted.
        let web = c.dir.join("web");
        std::fs::create_dir_all(web.join("js")).unwrap();
        std::fs::write(web.join("js/app.js"), b"one").unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err(), "web/ added");
        trust(&c, &config, "");
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        std::fs::write(web.join("js/app.js"), b"two").unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err(), "web/ changed");
        std::fs::write(web.join("js/app.js"), b"one").unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_ok());
        std::fs::rename(web.join("js/app.js"), web.join("js/other.js")).unwrap();
        assert!(Program::of_in(&c, Some(&config)).is_err(), "a file renamed in web/");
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
