//! The child processes the plugin host starts itself (the compiler, `cache`; the SVG drawer,
//! `svg`), fed and watched one way; and the limits such a child sets on itself, shared with SQL's
//! child (`crate::process_limits`).

pub(super) use crate::process_limits::limit_process;
use std::io::{Read, Write};
use std::process::{ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How a child came to its end.
pub(super) enum Ended {
    Itself(ExitStatus),
    /// Stopped past its memory, where the system does not enforce it (macOS).
    Large,
    /// Stopped when it was no longer waited for.
    Late,
}

/// What a child did: how it ended, its PID, and the start of what it wrote.
pub(super) struct Ran {
    pub ended: Ended,
    /// For the compiler's files (`cache`).
    #[cfg_attr(not(wasmtime), allow(dead_code))]
    pub pid: u32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

/// What of a child's stderr is kept.
const KEEP_ERR: u64 = 4096;

/// Runs `c` with `input` on its stdin, waited for while `keep_waiting(its PID, time waited)` and
/// within `memory`, then stopped by its own PID. Up to `out` bytes of its stdout and one more are
/// kept (none: it has no stdout). An error when it cannot be started.
pub(super) fn run(mut c: Command, input: &[u8], out: Option<u64>, memory: u64, keep_waiting: &dyn Fn(u32, Duration) -> bool) -> std::io::Result<Ran> {
    c.stdin(Stdio::piped()).stdout(if out.is_some() { Stdio::piped() } else { Stdio::null() }).stderr(Stdio::piped());
    // CREATE_NO_WINDOW: the desktop app's child flashes no console.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let mut child = c.spawn()?;
    let pid = child.id();
    // A child that stops reading cannot hold the write, nor one that writes much the reads: each
    // on a thread of its own.
    let feed = |mut stdin: ChildStdin| {
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    };
    let feeder = child.stdin.take().map(feed);
    let stdout = child.stdout.take().zip(out).map(|(r, cap)| kept(r, cap));
    let stderr = child.stderr.take().map(|r| kept(r, KEEP_ERR));
    let started = Instant::now();
    let ended = loop {
        let large = over(pid, memory);
        match child.try_wait() {
            Ok(Some(s)) => break Ended::Itself(s),
            Ok(None) if !large && keep_waiting(pid, started.elapsed()) => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                crate::tools::end(&mut child, false);
                let got = child.wait().ok();
                if !large {
                    break Ended::Late;
                }
                // Stopped for its footprint, which a child that has just ended no longer has: one
                // that ended by itself first keeps its own status.
                break crate::process_limits::ended_by_itself(got).map_or(Ended::Large, Ended::Itself);
            }
        }
    };
    if let Some(f) = feeder {
        let _ = f.join();
    }
    let read = |t: Option<std::thread::JoinHandle<Vec<u8>>>| t.and_then(|t| t.join().ok()).unwrap_or_default();
    Ok(Ran { ended, pid, out: read(stdout), err: read(stderr) })
}

/// The first `cap` bytes of `r` and one more; the rest is read and dropped, so the child never
/// blocks on a full pipe.
fn kept(mut r: impl Read + Send + 'static, cap: u64) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = (&mut r).take(cap + 1).read_to_end(&mut b);
        let _ = std::io::copy(&mut r, &mut std::io::sink());
        b
    })
}

/// Whether the child is past `cap`, where its own limit is not enforced (macOS).
fn over(_pid: u32, _cap: u64) -> bool {
    #[cfg(target_os = "macos")]
    return crate::process_limits::past(crate::process_limits::resident(_pid), _cap);
    #[cfg(not(target_os = "macos"))]
    false
}
