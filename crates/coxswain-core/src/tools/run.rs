//! One way to run a child program to its end: in a process group of its own, so a stop or a
//! time limit ends what it started too; its output bounded, read while it runs so it is never
//! held up writing; its lines handed over as they come; a stop flag, a time budget and the
//! container to end with it. In the search helper a program runs at the lowest priority, and one
//! that works for its backlog is ended when the machine is wanted (`gentle`).
//!
//! Not run here: what is streamed with the reader holding the program back, and what is started
//! or ended in a way of its own (`history::records_within`, `wc::run_server`, `remote::tool`'s
//! session without a terminal, `images::pull_until`'s SIGTERM, `run_stoppable`, a chess engine
//! and a plugin's program, which are talked to, and the app's own children whose memory is
//! watched: a query, an SVG, a plugin compiled). They end their program with `tools::end`.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A line longer than this is left out: a program that never breaks its lines costs no memory.
const LINE_MAX: usize = 64 << 10;
/// The most lines that wait to be handed over; the program waits past them.
const QUEUE: usize = 1024;

/// What is done with one of the outputs.
#[derive(Clone, Copy, Debug)]
enum Take {
    Null,
    /// The first `max` bytes are kept. Past them the rest is read and thrown away, or (`end`)
    /// the program is ended there.
    Keep { max: u64, end: bool },
    /// The last 64 KiB are kept (`tools::tail`).
    Tail,
    Lines(Cut),
}

/// How an output is cut into lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    /// At a line feed only; every line as its bytes are, blank ones too.
    Raw,
    /// At a line feed or a carriage return (progress bars redraw with it), trimmed, none blank.
    Shown,
}

/// How a run ended.
#[derive(Debug)]
pub enum End {
    /// By itself.
    Exited(ExitStatus),
    /// The time budget passed: it and what it started were ended.
    TimedOut,
    /// The stop flag was set: it and what it started were ended.
    Stopped,
    /// The output was past the limit of `Run::keep_until`: it was ended there.
    Cut,
}

/// What a run left. `out` and `err` are empty after `TimedOut` and `Stopped`.
#[derive(Debug)]
pub struct Finished {
    pub end: End,
    /// The output kept (`Run::keep`, `Run::keep_until`).
    pub out: Vec<u8>,
    /// The output was longer than the limit.
    pub more: bool,
    /// The complaints kept (`Run::keep_err`, `Run::tail_err`).
    pub err: Vec<u8>,
}

impl Finished {
    /// The exit status of a program that ended by itself.
    pub fn status(&self) -> Option<ExitStatus> {
        match self.end {
            End::Exited(s) => Some(s),
            _ => None,
        }
    }
}

/// A child program to run. Build it, then `run` or `run_lines`.
pub struct Run<'a> {
    c: Command,
    stdin: Option<std::fs::File>,
    input: Option<Vec<u8>>,
    out: Take,
    err: Take,
    stop: Option<&'a AtomicBool>,
    timeout: Option<Duration>,
    container: Option<(PathBuf, String)>,
}

impl<'a> Run<'a> {
    /// `c` with no input, its output and complaints thrown away, in a process group of its own.
    pub fn new(mut c: Command) -> Run<'a> {
        super::own_group(&mut c);
        Run { c, stdin: None, input: None, out: Take::Null, err: Take::Null, stop: None, timeout: None, container: None }
    }

    /// As `new`, for a program that may run on the host (`tools::hosted`).
    pub fn hosted(c: Command) -> Run<'a> {
        Run::new(super::hosted(c))
    }

    /// `file` is the program's input, as it is, never in memory.
    pub fn stdin(mut self, file: std::fs::File) -> Run<'a> {
        self.stdin = Some(file);
        self
    }

    /// `bytes` are written to the program's input, while its output is read.
    pub fn input(mut self, bytes: Vec<u8>) -> Run<'a> {
        self.input = Some(bytes);
        self
    }

    /// Keep the first `max` bytes of the output; the rest is read and thrown away, so the
    /// program is never held up writing it. `Finished::more` says there was more.
    pub fn keep(mut self, max: u64) -> Run<'a> {
        self.out = Take::Keep { max, end: false };
        self
    }

    /// Keep the first `max` bytes of the output; the program is ended once it prints more
    /// (`End::Cut`), when it is `Finished::more`.
    pub fn keep_until(mut self, max: u64) -> Run<'a> {
        self.out = Take::Keep { max, end: true };
        self
    }

    /// Hand the output's lines to the callback of `run_lines`, byte for byte: cut at line feeds
    /// only, not trimmed, blank ones too, so a file's name in one stays the name it is.
    pub fn out_lines_raw(mut self) -> Run<'a> {
        self.out = Take::Lines(Cut::Raw);
        self
    }

    /// Keep the first `max` bytes of the complaints; the rest is read and thrown away.
    pub fn keep_err(mut self, max: u64) -> Run<'a> {
        self.err = Take::Keep { max, end: false };
        self
    }

    /// Keep the last 64 KiB of the complaints.
    pub fn tail_err(mut self) -> Run<'a> {
        self.err = Take::Tail;
        self
    }

    /// Hand the complaints' lines to the callback of `run_lines`, to be shown: cut at line feeds
    /// and carriage returns, trimmed, none blank.
    pub fn err_lines(mut self) -> Run<'a> {
        self.err = Take::Lines(Cut::Shown);
        self
    }

    /// End it when `stop` is set.
    pub fn stop(mut self, stop: &'a AtomicBool) -> Run<'a> {
        self.stop = Some(stop);
        self
    }

    /// End it when it has run for `timeout`.
    pub fn within(mut self, timeout: Duration) -> Run<'a> {
        self.timeout = Some(timeout);
        self
    }

    /// The container `name` of the runtime `rt`, ended whenever the run is ended before it
    /// is over.
    pub fn container(mut self, rt: impl Into<PathBuf>, name: impl Into<String>) -> Run<'a> {
        self.container = Some((rt.into(), name.into()));
        self
    }

    /// Run it to its end.
    pub fn run(self) -> io::Result<Finished> {
        self.run_lines(|_| {})
    }

    /// Run it to its end, `line` getting each line asked for (`out_lines_raw`, `err_lines`) as
    /// it comes, on this thread. It has ended once what is kept of its outputs is read to their
    /// end too: a program it left behind that holds one open counts against the time budget and
    /// is ended with it, never waited for without a limit where there is one. An
    /// `ErrorKind::Interrupted` when it worked for the search helper's backlog and that gave way
    /// (`gentle::backlog`): it and what it started were ended, and it did not run too long.
    pub fn run_lines(mut self, mut line: impl FnMut(&[u8])) -> io::Result<Finished> {
        let piped = |t: Take| if matches!(t, Take::Null) { Stdio::null() } else { Stdio::piped() };
        self.c.stdin(match (self.stdin.take(), &self.input) {
            (Some(f), _) => Stdio::from(f),
            (None, Some(_)) => Stdio::piped(),
            (None, None) => Stdio::null(),
        });
        self.c.stdout(piped(self.out)).stderr(piped(self.err));
        let mut child = self.c.spawn()?;
        let _runs = (crate::gentle::program_runs(child.id()), self.container.as_ref().and_then(|(rt, _)| crate::gentle::container_works(rt)));
        if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), self.input.take()) {
            std::thread::spawn(move || {
                let _ = pipe.write_all(&bytes);
            });
        }
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(QUEUE);
        let enough = Arc::new(AtomicBool::new(false));
        let out = child.stdout.take().and_then(|r| read(r, self.out, &tx, &enough));
        let err = child.stderr.take().and_then(|r| read(r, self.err, &tx, &enough));
        drop(tx);
        let (start, mut nap) = (Instant::now(), Duration::from_millis(1));
        let stopped = || self.stop.is_some_and(|s| s.load(Ordering::Relaxed));
        let end = loop {
            // No more at a time than fit: a program that never stops talking is stopped too.
            rx.try_iter().take(QUEUE).for_each(|l| line(&l));
            if stopped() {
                break End::Stopped;
            }
            // The backlog's, on a machine that is no longer idle: its file waits, unread.
            if crate::gentle::cut_short() {
                self.end(&mut child);
                return Err(io::ErrorKind::Interrupted.into());
            }
            if enough.load(Ordering::SeqCst) {
                break End::Cut;
            }
            // Asked only then: asking reaps it, and its group could not be ended any more.
            if [&out, &err].into_iter().flatten().all(|k| k.is_finished()) {
                match child.try_wait() {
                    Ok(Some(s)) => break End::Exited(s),
                    Ok(None) => {}
                    Err(e) => {
                        // On Unix it was reaped elsewhere: its id may be another program's by now.
                        #[cfg(not(unix))]
                        super::kill_tree(&mut child);
                        self.stop_container();
                        return Err(e);
                    }
                }
            }
            if self.timeout.is_some_and(|t| start.elapsed() > t) {
                break End::TimedOut;
            }
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(20));
        };
        if !matches!(end, End::Exited(_)) {
            self.end(&mut child);
        }
        if matches!(end, End::TimedOut | End::Stopped) {
            return Ok(Finished { end, out: vec![], more: false, err: vec![] });
        }
        // The lines it wrote last: their reader ends with the pipe, which what it started may
        // still hold and write to, so they are waited for only a while.
        let ended = Instant::now();
        while ended.elapsed() < Duration::from_secs(5) {
            let Ok(l) = rx.recv_timeout(Duration::from_millis(500)) else { break };
            line(&l);
            if stopped() {
                return Ok(Finished { end: End::Stopped, out: vec![], more: false, err: vec![] });
            }
        }
        // Read to the end already, unless it was ended for having printed enough: then what it
        // complained is not waited for.
        let whole = |k: Option<Kept>| match k {
            Some(k) if k.is_finished() => k.join().unwrap_or_else(|_| Err(io::Error::other("reader"))),
            _ => Ok((vec![], false)),
        };
        // `enough` is set just before the reader ends.
        let (out, more) = match (&end, out) {
            (End::Cut, Some(k)) => k.join().unwrap_or_else(|_| Err(io::Error::other("reader")))?,
            (_, k) => whole(k)?,
        };
        let (err, _) = whole(err)?;
        // It ended by itself just as its output passed the limit.
        let end = if enough.load(Ordering::SeqCst) { End::Cut } else { end };
        Ok(Finished { end, out, more, err })
    }

    /// `child`, which has not been reaped, and what it started, ended, and its container.
    fn end(&self, child: &mut Child) {
        // Its group was made for it at the start. `kill_tree` would ask, which the BSDs and macOS do
        // not answer for a program that has ended and is not reaped.
        #[cfg(unix)]
        super::end(child, true);
        #[cfg(not(unix))]
        super::kill_tree(child);
        self.stop_container();
    }

    fn stop_container(&self) {
        if let Some((rt, name)) = &self.container {
            crate::images::stop(rt, name);
        }
    }
}

/// What was kept of an output, and whether there was more.
type Kept = JoinHandle<io::Result<(Vec<u8>, bool)>>;

/// Reads `r` on a thread of its own as `how` says: what is kept is the thread's result, lines go
/// to `tx`.
fn read(r: impl Read + Send + 'static, how: Take, tx: &mpsc::SyncSender<Vec<u8>>, enough: &Arc<AtomicBool>) -> Option<Kept> {
    match how {
        Take::Null => None,
        Take::Keep { max, end } => {
            let enough = end.then(|| enough.clone());
            Some(std::thread::spawn(move || keep(r, max, enough)))
        }
        Take::Tail => Some(std::thread::spawn(move || Ok((super::tail(r).into_bytes(), false)))),
        Take::Lines(cut) => {
            let tx = tx.clone();
            std::thread::spawn(move || lines(r, cut, |l| tx.send(l).is_ok()));
            None
        }
    }
}

/// The first `max` bytes of `r`, and whether there were more. Past them the rest is read and
/// dropped, or `enough` is set and the read stops. A read that fails is an error, so a part is
/// never taken for the whole.
fn keep(mut r: impl Read, max: u64, enough: Option<Arc<AtomicBool>>) -> io::Result<(Vec<u8>, bool)> {
    let mut v = vec![];
    (&mut r).take(max.saturating_add(1)).read_to_end(&mut v)?;
    let more = v.len() as u64 > max;
    v.truncate(max as usize);
    match enough {
        Some(enough) if more => enough.store(true, Ordering::SeqCst),
        // Read and dropped, so the program is never held up writing it.
        _ => drop(io::copy(&mut r, &mut io::sink())),
    }
    Ok((v, more))
}

/// The lines of `r` as they come, to be shown (`Run::err_lines`), for a program whose output goes
/// somewhere of its own while it runs (`ebook`, `export`).
pub(crate) fn shown_lines(r: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || lines(r, Cut::Shown, |l| tx.send(String::from_utf8_lossy(&l).into_owned()).is_ok()));
    rx
}

/// The lines of `r`, cut as `cut` says, to `send` as they come. One longer than `LINE_MAX` is
/// left out whole. Once `send` says nobody takes them the reading ends: the run is over then, and
/// what it left behind ends at its next write.
fn lines(mut r: impl Read, cut: Cut, mut send: impl FnMut(Vec<u8>) -> bool) {
    let (mut buf, mut acc, mut long) = ([0u8; 8192], Vec::<u8>::new(), false);
    let mut give = |l: &[u8]| match cut {
        Cut::Raw => send(l.to_vec()),
        Cut::Shown => {
            let l = String::from_utf8_lossy(l);
            l.trim().is_empty() || send(l.trim().as_bytes().to_vec())
        }
    };
    loop {
        let mut rest = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => &buf[..n],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        while let Some(i) = rest.iter().position(|&b| b == b'\n' || (cut == Cut::Shown && b == b'\r')) {
            acc.extend_from_slice(&rest[..i]);
            if !long && acc.len() <= LINE_MAX && !give(&acc) {
                return;
            }
            (long, rest) = (false, &rest[i + 1..]);
            acc.clear();
        }
        acc.extend_from_slice(rest);
        if acc.len() > LINE_MAX {
            long = true;
            acc.clear();
        }
    }
    if !long && !acc.is_empty() {
        give(&acc);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = super::super::command("sh");
        c.args(["-c", script]);
        c
    }

    /// Every output asked for as lines is handed over as lines, whatever is done with the other.
    #[test]
    fn lines_of_either_side() {
        let gather = |run: Run| {
            let mut seen = vec![];
            let f = run.run_lines(|l| seen.push(l.to_vec())).unwrap();
            assert!(f.status().unwrap().success());
            (seen, f)
        };
        let script = r"printf ' a\351\r\n\nb '; printf 'one\rtwo \n\nthree' >&2";
        let (seen, f) = gather(Run::new(sh(script)).out_lines_raw().keep_err(100));
        assert_eq!(seen, [&b" a\xe9\r"[..], b"", b"b "], "byte for byte, cut at line feeds only");
        assert_eq!(f.err, b"one\rtwo \n\nthree");
        let (seen, f) = gather(Run::new(sh(script)).keep(100).err_lines());
        assert_eq!(seen, [&b"one"[..], b"two", b"three"]);
        assert_eq!(f.out, b" a\xe9\r\n\nb ");
    }

    /// A line past the limit is left out whole: its end is not taken for a line.
    #[test]
    fn a_line_too_long_is_left_out() {
        let mut text = b"first\n".to_vec();
        text.extend(std::iter::repeat_n(b'x', 3 * LINE_MAX));
        text.extend(b": OK\nlast");
        for cut in [Cut::Raw, Cut::Shown] {
            let mut seen = vec![];
            lines(&text[..], cut, |l| {
                seen.push(l);
                true
            });
            assert_eq!(seen, [&b"first"[..], b"last"]);
        }
    }

    /// Output past the limit is read and dropped (the program finishes), or ends the program.
    #[test]
    fn output_past_the_limit() {
        let f = Run::new(sh("dd if=/dev/zero bs=1000 count=1000 2>/dev/null; echo done >&2; exit 3")).keep(10).tail_err().run().unwrap();
        assert_eq!((f.out.len(), f.more, f.err.as_slice()), (10, true, &b"done\n"[..]));
        assert_eq!(f.status().and_then(|s| s.code()), Some(3), "never held up by a full pipe");
        let f = Run::new(sh("yes")).keep_until(10).tail_err().run().unwrap();
        assert!(matches!(f.end, End::Cut) && f.more && f.out == b"y\ny\ny\ny\ny\n");
    }

    /// What is written to it comes back, more than a pipe holds.
    #[test]
    fn its_input() {
        let bytes = vec![b'z'; 1 << 20];
        let f = Run::new(sh("cat")).input(bytes.clone()).keep(2 << 20).run().unwrap();
        assert!(f.out == bytes && !f.more);
    }

    /// Runs `script`, which writes the PID of what it starts to `$0`, and says how it ended once
    /// that program is gone. `stop` is set when the PID is there.
    fn ends_what_it_started(name: &str, script: &str, stop: bool) -> End {
        let limit = || Instant::now() + crate::test_limit(Duration::from_secs(10));
        let file = std::env::temp_dir().join(format!("coxswain-run-group-{name}-{}", std::process::id()));
        let mut c = sh(script);
        c.arg(&file);
        let flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let stopped = flag.clone();
        std::thread::spawn(move || {
            let run = Run::new(c).keep(100).stop(&stopped);
            tx.send(if stop { run } else { run.within(Duration::from_secs(2)) }.run().unwrap().end)
        });
        let until = limit();
        let pid: i32 = loop {
            match std::fs::read_to_string(&file) {
                Ok(s) if s.ends_with('\n') => break s.trim().parse().unwrap(),
                _ => assert!(Instant::now() < until, "never started"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        flag.store(stop, Ordering::Relaxed);
        let end = rx.recv_timeout(crate::test_limit(Duration::from_secs(10))).expect("waited for what it started");
        // A signal 0 finds nothing once init has reaped it.
        let until = limit();
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < until, "what it started still runs");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_file(file);
        end
    }

    /// A stop and a time budget end the program and what it started, also when the program has
    /// ended and what it left behind holds its output.
    #[test]
    fn stop_and_timeout_end_the_group() {
        let (waits, leaves) = ("sleep 100000 & echo $! > \"$0\"; wait", "sleep 100000 & echo $! > \"$0\"");
        assert!(matches!(ends_what_it_started("stop", waits, true), End::Stopped));
        assert!(matches!(ends_what_it_started("stop-left", leaves, true), End::Stopped));
        assert!(matches!(ends_what_it_started("late", waits, false), End::TimedOut));
        assert!(matches!(ends_what_it_started("late-left", leaves, false), End::TimedOut));
    }

    /// A program that never stops talking, or left one behind that does not, is still stopped,
    /// and its lines wait in no more memory than `QUEUE` of them.
    #[test]
    fn endless_lines_are_stopped() {
        for script in ["yes", "yes & exit 0"] {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut n = 0;
                let run = Run::new(sh(script)).out_lines_raw().stop(&stop).run_lines(|_| {
                    n += 1;
                    stop.store(n > 5000, Ordering::Relaxed);
                });
                tx.send(run.is_ok())
            });
            assert!(rx.recv_timeout(crate::test_limit(Duration::from_secs(10))).expect("stopped"));
        }
    }
}
