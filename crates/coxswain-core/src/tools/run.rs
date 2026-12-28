//! One way to run a child program to its end: in a process group of its own, so a stop or a
//! time limit ends what it started too; its output bounded, read while it runs so it is never
//! held up writing; its lines handed over as they come; a stop flag, a time budget and the
//! container to end with it.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A line longer than this is dropped: a program that never breaks its lines costs no memory.
const LINE_MAX: usize = 64 << 10;
/// What `Errs::Tail` keeps of the complaints.
const TAIL_MAX: u64 = 64 << 10;

/// Which of the two outputs a line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Out,
    Err,
}

/// What is done with the standard output.
#[derive(Clone, Copy, Debug)]
enum Outs {
    Null,
    /// The first `max` bytes are kept. Past them the rest is read and thrown away, or (`end`)
    /// the program is ended there.
    Keep { max: u64, end: bool },
    Lines,
}

/// What is done with the standard error.
#[derive(Clone, Copy, Debug)]
enum Errs {
    Null,
    /// The last 64 KiB are kept.
    Tail,
    Lines,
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
    /// The last 64 KiB of the complaints (`Run::tail_err`).
    pub err: String,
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
    out: Outs,
    err: Errs,
    stop: Option<&'a AtomicBool>,
    timeout: Option<Duration>,
    container: Option<(PathBuf, String)>,
}

impl<'a> Run<'a> {
    /// `c` with no input, its output and complaints thrown away, in a process group of its own.
    pub fn new(mut c: Command) -> Run<'a> {
        super::own_group(&mut c);
        Run { c, stdin: None, out: Outs::Null, err: Errs::Null, stop: None, timeout: None, container: None }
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

    /// Keep the first `max` bytes of the output; the rest is read and thrown away, so the
    /// program is never held up writing it. `Finished::more` says there was more.
    pub fn keep(mut self, max: u64) -> Run<'a> {
        self.out = Outs::Keep { max, end: false };
        self
    }

    /// Keep the first `max` bytes of the output; the program is ended once it prints more
    /// (`End::Cut`), when it is `Finished::more`.
    pub fn keep_until(mut self, max: u64) -> Run<'a> {
        self.out = Outs::Keep { max, end: true };
        self
    }

    /// Hand the output's lines to the callback of `run_lines` (`Side::Out`).
    pub fn out_lines(mut self) -> Run<'a> {
        self.out = Outs::Lines;
        self
    }

    /// Keep the last 64 KiB of the complaints.
    pub fn tail_err(mut self) -> Run<'a> {
        self.err = Errs::Tail;
        self
    }

    /// Hand the complaints' lines to the callback of `run_lines` (`Side::Err`).
    pub fn err_lines(mut self) -> Run<'a> {
        self.err = Errs::Lines;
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
    pub fn run(self) -> std::io::Result<Finished> {
        self.run_lines(|_, _| {})
    }

    /// Run it to its end, `lines` getting each line of the sides asked for (`out_lines`,
    /// `err_lines`) as it comes, on this thread. A line ends at a line feed or a carriage
    /// return (progress bars redraw with it); blank lines are not handed over.
    pub fn run_lines(mut self, mut lines: impl FnMut(Side, &str)) -> std::io::Result<Finished> {
        self.c.stdin(self.stdin.take().map_or_else(Stdio::null, Stdio::from));
        self.c.stdout(if matches!(self.out, Outs::Null) { Stdio::null() } else { Stdio::piped() });
        self.c.stderr(if matches!(self.err, Errs::Null) { Stdio::null() } else { Stdio::piped() });
        let mut child = self.c.spawn()?;
        let (tx, rx) = mpsc::channel::<(Side, String)>();
        let enough = std::sync::Arc::new(AtomicBool::new(false));
        let kept = child.stdout.take().filter(|_| matches!(self.out, Outs::Keep { .. })).map(|o| {
            let Outs::Keep { max, end } = self.out else { unreachable!() };
            let enough = enough.clone();
            std::thread::spawn(move || keep(o, max, end.then_some(enough)))
        });
        if let Some(o) = child.stdout.take().filter(|_| matches!(self.out, Outs::Lines)) {
            spawn_lines(o, Side::Out, tx.clone());
        }
        let complaints = child.stderr.take().filter(|_| matches!(self.err, Errs::Tail)).map(|e| std::thread::spawn(move || super::tail(e.take(u64::MAX))));
        if let Some(e) = child.stderr.take().filter(|_| matches!(self.err, Errs::Lines)) {
            spawn_lines(e, Side::Err, tx.clone());
        }
        drop(tx);
        let (start, mut nap) = (Instant::now(), Duration::from_millis(1));
        let end = loop {
            while let Ok((side, l)) = rx.try_recv() {
                lines(side, &l);
            }
            let ended = if self.stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
                Some(End::Stopped)
            } else if self.timeout.is_some_and(|t| start.elapsed() > t) {
                super::note_too_long();
                Some(End::TimedOut)
            } else if enough.load(Ordering::SeqCst) {
                Some(End::Cut)
            } else {
                None
            };
            if let Some(end) = ended {
                super::kill_tree(&mut child);
                self.stop_container();
                break end;
            }
            match child.try_wait() {
                Ok(Some(s)) => break End::Exited(s),
                Ok(None) => {}
                Err(e) => {
                    super::kill_tree(&mut child);
                    self.stop_container();
                    return Err(e);
                }
            }
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(20));
        };
        let over = matches!(end, End::TimedOut | End::Stopped);
        if !over {
            // What it wrote last: the readers end with the pipes, which what it started may
            // still hold, so a line not yet in is waited for only a while.
            while let Ok((side, l)) = rx.recv_timeout(Duration::from_millis(500)) {
                lines(side, &l);
            }
        }
        let (out, more) = if over { (vec![], false) } else { kept.and_then(|k| k.join().ok()).unwrap_or_default() };
        let err = if over { String::new() } else { complaints.and_then(|c| c.join().ok()).unwrap_or_default() };
        Ok(Finished { end, out, more, err })
    }

    fn stop_container(&self) {
        if let Some((rt, name)) = &self.container {
            crate::images::stop(rt, name);
        }
    }
}

/// The first `max` bytes of `r`, and whether there were more. Past them the rest is read and
/// dropped, or (`end`) `enough` is set and the read stops.
fn keep(mut r: impl Read, max: u64, end: Option<std::sync::Arc<AtomicBool>>) -> (Vec<u8>, bool) {
    let mut v = vec![];
    let _ = (&mut r).take(max.saturating_add(1)).read_to_end(&mut v);
    let more = v.len() as u64 > max;
    v.truncate(max as usize);
    if more && let Some(enough) = end {
        enough.store(true, Ordering::SeqCst);
        return (v, true);
    }
    // Read and dropped, so the program is never held up writing it.
    let _ = std::io::copy(&mut r, &mut std::io::sink());
    (v, more)
}

/// The lines of `r`, split at `\n` and `\r`, trimmed, none blank, sent as they come. A
/// closed receiver does not stop the reading: a closed pipe would stop the program.
fn spawn_lines(mut r: impl Read + Send + 'static, side: Side, tx: mpsc::Sender<(Side, String)>) {
    std::thread::spawn(move || {
        let (mut buf, mut acc) = ([0u8; 8192], Vec::<u8>::new());
        let mut send = |bytes: &[u8]| {
            let l = String::from_utf8_lossy(bytes);
            let l = l.trim();
            if !l.is_empty() {
                let _ = tx.send((side, l.to_string()));
            }
        };
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            acc.extend_from_slice(&buf[..n]);
            while let Some(i) = acc.iter().position(|&b| b == b'\n' || b == b'\r') {
                send(&acc[..i]);
                acc.drain(..=i);
            }
            if acc.len() > LINE_MAX {
                acc.clear();
            }
        }
        send(&acc);
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = super::super::command("sh");
        c.args(["-c", script]);
        c
    }

    /// Lines come as they are written, split at `\r` too; its output and complaints are kept.
    #[test]
    fn lines_and_what_is_kept() {
        let mut seen = vec![];
        let f = Run::new(sh("echo one; printf 'two\\rthree\\n\\n'; echo err >&2; echo out2"))
            .out_lines()
            .err_lines()
            .run_lines(|s, l| seen.push((s, l.to_string())))
            .unwrap();
        assert!(f.status().unwrap().success());
        seen.sort_by_key(|(s, _)| *s as u8);
        let outs: Vec<_> = seen.iter().filter(|(s, _)| *s == Side::Out).map(|(_, l)| l.as_str()).collect();
        assert_eq!(outs, ["one", "two", "three", "out2"]);
        assert!(seen.contains(&(Side::Err, "err".to_string())));
        let f = Run::new(sh("echo hi; echo bad >&2; exit 3")).keep(100).tail_err().run().unwrap();
        assert_eq!((f.out.as_slice(), f.err.as_str(), f.more), (&b"hi\n"[..], "bad\n", false));
        assert_eq!(f.status().and_then(|s| s.code()), Some(3));
    }

    /// Output past the limit is read and dropped (the program finishes), or ends the program.
    #[test]
    fn output_past_the_limit() {
        let f = Run::new(sh("head -c 1000000 /dev/zero; echo done >&2")).keep(10).tail_err().run().unwrap();
        assert_eq!((f.out.len(), f.more, f.err.as_str()), (10, true, "done\n"));
        assert!(f.status().unwrap().success(), "never held up by a full pipe");
        let f = Run::new(sh("yes")).keep_until(10).run().unwrap();
        assert!(matches!(f.end, End::Cut) && f.more && f.out == b"y\ny\ny\ny\ny\n");
    }

    /// A stop and a time budget end the program and what it started.
    #[test]
    fn stop_and_timeout_end_the_group() {
        let dir = std::env::temp_dir().join(format!("coxswain-run-group-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = format!("sleep 100000 & echo $! > {}/pid; wait", dir.display());
        let f = Run::new(sh(&script)).within(Duration::from_millis(300)).run().unwrap();
        assert!(matches!(f.end, End::TimedOut));
        assert!(super::super::took_too_long());
        let pid: i32 = std::fs::read_to_string(dir.join("pid")).unwrap().trim().parse().unwrap();
        // Ended with the program: a signal 0 finds nothing (the zombie is init's to reap).
        let limit = Instant::now() + crate::test_limit(Duration::from_secs(10));
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "what it started is gone");
        let stop = AtomicBool::new(true);
        let f = Run::new(sh("sleep 100000")).stop(&stop).run().unwrap();
        assert!(matches!(f.end, End::Stopped));
        let _ = std::fs::remove_dir_all(dir);
    }
}
