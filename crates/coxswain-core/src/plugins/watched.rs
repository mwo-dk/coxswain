//! What the watchdog (`program::Watch`) looks at besides a program's footprint, for one in the
//! sandbox: what no limit of the system's own holds (#1930). Its processor time while no call
//! runs, its threads, on FreeBSD memory it keeps out of its address space, and on OpenBSD its
//! resident memory. A trusted program keeps the user's limits.
//!
//! **FreeBSD.** Capability mode allows `shm_open(SHM_ANON)`. Such memory counts against
//! `RLIMIT_AS` only while it is mapped, and a program may write it through its handle, or through
//! a map it then takes away but for one page, or send the handle to itself over a socket pair and
//! close it. So a sandboxed program may keep none: not a handle, not a map, and no socket pair
//! that has something unread, or whose other end is gone (what is unread then is not told), at
//! two looks in a row. What it frees before the next look goes unseen. A program may also keep
//! others from looking at it (`procctl`, `PROC_TRACE_CTL`), so one that runs and cannot be looked
//! at, at two looks in a row, is stopped as well.
//!
//! **OpenBSD.** A private map of a file is not counted as data when it is made writable later,
//! so its pages, once written, are private memory `RLIMIT_DATA` does not hold.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often it looks; at its processor time also as each call begins and ends.
pub(super) const LOOK: Duration = Duration::from_millis(250);
/// The most threads of a sandboxed program: each holds kernel memory no limit counts and one of
/// the user's tasks. More than a runtime starts for the processors of a large machine.
pub(super) const THREADS: u64 = 512;

/// What was seen of one sandboxed program.
#[derive(Default)]
pub(super) struct Watched {
    /// Its processor time at the last look, when no call ran then.
    resting: Option<Duration>,
    /// The processor time it took while no call ran, since the user's last input.
    idle: Duration,
    /// The last look saw a socket that may hold memory (FreeBSD).
    socket: bool,
    /// The last look was refused (FreeBSD, OpenBSD).
    unread: bool,
    /// When it looked last at more than the processor time.
    looked: Option<Instant>,
}

/// Why a program is to be stopped.
#[derive(Debug, PartialEq)]
pub(super) enum Past {
    Memory,
    Time,
}

/// What a process holds. None where the system does not say, or the process has ended.
#[derive(Debug, Default)]
struct Held {
    threads: Option<u64>,
    /// Resident memory, where the watch has to hold it (OpenBSD).
    memory: Option<u64>,
    /// It keeps shared memory, or a socket that may (FreeBSD).
    shared: bool,
    socket: bool,
    /// It runs, and the system does not say what it holds (FreeBSD, OpenBSD).
    unread: bool,
}

impl Watched {
    /// One look at `child`, whose PID is `pid`: `rests` when no call runs, `input` when the user
    /// did something since the last look, `idle` the processor time it may take between calls.
    pub(super) fn look(&mut self, child: &Mutex<super::program::Child>, pid: u32, rests: bool, input: bool, idle: Duration) -> Option<Past> {
        let time = self.spent(cpu(child, pid), rests, input) > idle;
        if self.looked.is_none_or(|t| t.elapsed() >= LOOK) {
            self.looked = Some(Instant::now());
            if self.holds(held(child, pid)) {
                return Some(Past::Memory);
            }
        }
        time.then_some(Past::Time)
    }

    /// The processor time taken between calls since the user's last input, now that all of it is
    /// `cpu`.
    fn spent(&mut self, cpu: Option<Duration>, rests: bool, input: bool) -> Duration {
        if input {
            self.idle = Duration::ZERO;
        }
        if let (Some(now), Some(then)) = (cpu, self.resting) {
            self.idle += now.saturating_sub(then);
        }
        self.resting = cpu.filter(|_| rests);
        self.idle
    }

    /// Whether it holds more than it may.
    fn holds(&mut self, h: Held) -> bool {
        let socket = std::mem::replace(&mut self.socket, h.socket) && h.socket;
        // Two in a row: one that is just ending is not told either.
        let unread = std::mem::replace(&mut self.unread, h.unread) && h.unread;
        h.shared || socket || unread || h.threads.is_some_and(|n| n > THREADS) || h.memory.is_some_and(|m| m > super::program::MEMORY)
    }
}

/// A field of `/proc/<pid>/stat`, by its number in proc(5), from the third on: those after the
/// name, which may hold anything.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn stat<const N: usize>(pid: u32, fields: [usize; N]) -> Option<[u64; N]> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let mut out = [0; N];
    for (o, n) in out.iter_mut().zip(fields) {
        *o = rest.get(n - 3)?.parse().ok()?;
    }
    Some(out)
}

/// The processor time a program has taken.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn cpu(_: &Mutex<super::program::Child>, pid: u32) -> Option<Duration> {
    let [user, system] = stat(pid, [14, 15])?;
    // SAFETY: a plain call.
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).unwrap_or(100).max(1);
    Some(Duration::from_millis((user + system).saturating_mul(1000) / hz))
}

#[cfg(target_os = "macos")]
fn cpu(_: &Mutex<super::program::Child>, pid: u32) -> Option<Duration> {
    super::sandbox::used(pid).map(|u| u.0)
}

#[cfg(windows)]
fn cpu(child: &Mutex<super::program::Child>, _: u32) -> Option<Duration> {
    child.lock().unwrap_or_else(|e| e.into_inner()).cpu()
}

#[cfg(target_os = "freebsd")]
fn cpu(_: &Mutex<super::program::Child>, pid: u32) -> Option<Duration> {
    Some(Duration::from_micros(process(pid)?.ki_runtime))
}

#[cfg(target_os = "openbsd")]
fn cpu(_: &Mutex<super::program::Child>, pid: u32) -> Option<Duration> {
    let p = process(pid)?.0;
    Some(Duration::from_secs(p.p_rtime_sec.into()) + Duration::from_micros(p.p_rtime_usec.into()))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn held(_: &Mutex<super::program::Child>, pid: u32) -> Held {
    Held { threads: stat(pid, [20]).map(|t| t[0]), ..Held::default() }
}

#[cfg(target_os = "macos")]
fn held(_: &Mutex<super::program::Child>, pid: u32) -> Held {
    Held { threads: super::sandbox::used(pid).map(|u| u.1), ..Held::default() }
}

#[cfg(target_os = "freebsd")]
fn held(child: &Mutex<super::program::Child>, pid: u32) -> Held {
    let ask = |what| sysctl(&[libc::CTL_KERN, libc::KERN_PROC, what, pid as libc::c_int]);
    // Both lists of one that runs have something in them: its code, and its pipes.
    let (Some(maps), Some(files)) = (ask(libc::KERN_PROC_VMMAP).filter(|m| !m.is_empty()), ask(libc::KERN_PROC_FILEDESC).filter(|f| !f.is_empty())) else {
        return Held { unread: runs(child), ..Held::default() };
    };
    Held {
        threads: process(pid).map(|p| p.ki_numthreads.max(0) as u64),
        shared: freebsd::records(&maps).any(freebsd::shared_map) || freebsd::records(&files).any(|f| freebsd::int(f, 4) == libc::KF_TYPE_SHM),
        socket: freebsd::records(&files).any(freebsd::full_socket),
        ..Held::default()
    }
}

#[cfg(target_os = "openbsd")]
fn held(child: &Mutex<super::program::Child>, pid: u32) -> Held {
    let Some((p, threads)) = process(pid) else { return Held { unread: runs(child), ..Held::default() } };
    // SAFETY: a plain call.
    let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
    Held { threads: Some(threads), memory: Some(p.p_vm_rssize.max(0) as u64 * page), ..Held::default() }
}

/// Windows tells a job's processes, not its threads.
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "freebsd", target_os = "openbsd")))]
fn held(_: &Mutex<super::program::Child>, _: u32) -> Held {
    Held::default()
}

/// No program runs on a system without a sandbox.
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "freebsd", target_os = "openbsd", windows)))]
fn cpu(_: &Mutex<super::program::Child>, _: u32) -> Option<Duration> {
    None
}

#[cfg(target_os = "freebsd")]
fn process(pid: u32) -> Option<libc::kinfo_proc> {
    let b = sysctl(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid as libc::c_int])?;
    // SAFETY: numbers, and pointers never followed, which any bytes are; the buffer holds one whole.
    (b.len() >= size_of::<libc::kinfo_proc>()).then(|| unsafe { b.as_ptr().cast::<libc::kinfo_proc>().read_unaligned() })
}

/// The process, and how many threads it has.
#[cfg(target_os = "openbsd")]
fn process(pid: u32) -> Option<(libc::kinfo_proc, u64)> {
    const SIZE: usize = size_of::<libc::kinfo_proc>();
    // The process, then each of its threads.
    let b = sysctl(&[libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID | libc::KERN_PROC_SHOW_THREADS, pid as libc::c_int, SIZE as libc::c_int, 4 * THREADS as libc::c_int])?;
    // SAFETY: plain numbers, which any bytes are; the buffer holds one whole.
    (b.len() >= SIZE).then(|| (unsafe { b.as_ptr().cast::<libc::kinfo_proc>().read_unaligned() }, (b.len() / SIZE) as u64 - 1))
}

/// Whether it has not ended: one that cannot be asked counts as running.
#[cfg(any(target_os = "freebsd", target_os = "openbsd"))]
fn runs(child: &Mutex<super::program::Child>) -> bool {
    !matches!(child.lock().unwrap_or_else(|e| e.into_inner()).try_wait(), Ok(Some(_)))
}

/// What `mib` names, as many bytes as the system gives.
#[cfg(any(target_os = "freebsd", target_os = "openbsd"))]
fn sysctl(mib: &[libc::c_int]) -> Option<Vec<u8>> {
    // The list may grow between the call that asks its size and the one that reads it.
    for _ in 0..4 {
        let mut len = 0usize;
        // SAFETY: a name of our own and its length; no buffer: only the size is asked.
        if unsafe { libc::sysctl(mib.as_ptr(), mib.len() as libc::c_uint, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) } != 0 {
            return None;
        }
        len += len / 4 + 4096;
        let mut buf = vec![0u8; len];
        // SAFETY: as above, with a buffer of the size given.
        if unsafe { libc::sysctl(mib.as_ptr(), mib.len() as libc::c_uint, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } == 0 {
            buf.truncate(len);
            return Some(buf);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) {
            return None;
        }
    }
    None
}

/// `kinfo_vmentry` and `kinfo_file` (`sys/user.h`), read by their offsets, which the system keeps
/// for good: the libc crate names neither the object a map is of nor what is known of a socket.
#[cfg(any(target_os = "freebsd", test))]
#[cfg_attr(not(target_os = "freebsd"), allow(dead_code))]
mod freebsd {
    /// The records of a list, each as long as its first number says.
    pub(super) fn records(mut b: &[u8]) -> impl Iterator<Item = &[u8]> {
        std::iter::from_fn(move || {
            let len = b.first_chunk::<4>().map(|n| i32::from_ne_bytes(*n))?;
            let (one, rest) = b.split_at_checked(usize::try_from(len).ok().filter(|n| *n > 4)?)?;
            b = rest;
            Some(one)
        })
    }

    pub(super) fn int(r: &[u8], at: usize) -> i32 {
        r.get(at..at + 4).map_or(0, |b| i32::from_ne_bytes(b.try_into().unwrap()))
    }

    fn long(r: &[u8], at: usize) -> u64 {
        r.get(at..at + 8).map_or(0, |b| u64::from_ne_bytes(b.try_into().unwrap()))
    }

    /// Whether a `kinfo_vmentry` maps shared memory: `KVME_FLAG_SYSVSHM` or `KVME_FLAG_POSIXSHM`
    /// (FreeBSD 15), and on older systems what they tell apart: swap-backed memory that is no
    /// anonymous object, or a private copy over one (its own pages are told as none, though it
    /// has some, as only an object with nothing under it has them told; a program without
    /// children has no such copy of its anonymous memory).
    pub(super) fn shared_map(m: &[u8]) -> bool {
        const SWAP: i32 = 3;
        let (kind, flags, resident, private, object) = (int(m, 4), int(m, 44), int(m, 48), int(m, 52), long(m, 88));
        flags & 0x180 != 0 || kind == SWAP && (object == 0 || resident > 0 && private == 0)
    }

    /// Whether a `kinfo_file` is a Unix socket with something unread, or whose other end is
    /// gone, when the system does not say what is unread.
    pub(super) fn full_socket(f: &[u8]) -> bool {
        const SOCKET: i32 = 2;
        const UNIX: i32 = 1;
        int(f, 4) == SOCKET && int(f, 36) == UNIX && (long(f, 320) == 0 || int(f, 332) != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn processor_time_between_calls_counts_until_the_users_input() {
        let mut w = Watched::default();
        let mut at = |cpu: u64, rests, input| w.spent(Some(S(cpu)), rests, input);
        assert_eq!(at(50, false, false), S(0));
        // In a call, whatever it takes; then at rest.
        assert_eq!(at(90, true, false), S(0));
        assert_eq!(at(96, true, false), S(6));
        // A call does not start the count again, only the user's input does.
        assert_eq!(at(98, false, false), S(8));
        assert_eq!(at(200, true, false), S(8));
        assert_eq!(at(203, true, true), S(3));
        assert_eq!(at(212, true, false), S(12));
    }

    #[test]
    fn memory_kept_out_of_sight_threads_and_resident_memory_are_past_the_cap() {
        let holds = |h| Watched::default().holds(h);
        assert!(holds(Held { shared: true, ..Held::default() }));
        assert!(!holds(Held { threads: Some(THREADS), ..Held::default() }) && holds(Held { threads: Some(THREADS + 1), ..Held::default() }));
        assert!(holds(Held { memory: Some(super::super::program::MEMORY + 1), ..Held::default() }));
        // A socket with something unread is a moment's work, unless it is still so.
        let mut w = Watched::default();
        assert_eq!([true, false, true, true].map(|socket| w.holds(Held { socket, ..Held::default() })), [false, false, false, true]);
        // The same for one that cannot be looked at.
        let mut w = Watched::default();
        assert_eq!([true, false, true, true].map(|unread| w.holds(Held { unread, ..Held::default() })), [false, false, false, true]);
    }

    #[test]
    fn freebsds_records_are_read_by_their_own_length() {
        let map = |kind: i32, flags: i32, resident: i32, private: i32, object: u64| {
            let mut m = vec![0u8; 136];
            for (at, v) in [(0, 136), (4, kind), (44, flags), (48, resident), (52, private)] {
                m[at..at + 4].copy_from_slice(&v.to_ne_bytes());
            }
            m[88..96].copy_from_slice(&object.to_ne_bytes());
            m
        };
        let of = |m: Vec<u8>| freebsd::shared_map(&m);
        assert!(!of(map(3, 0, 4, 4, 9)) && !of(map(3, 0, 0, 0, 9)), "anonymous memory");
        assert!(!of(map(2, 1, 4, 0, 0)), "a file, privately");
        assert!(of(map(3, 0x100, 0, 0, 9)) && of(map(3, 0, 0, 0, 0)) && of(map(3, 0, 1, 0, 9)));
        let list = [map(2, 0, 0, 0, 0), map(3, 0, 0, 0, 0), vec![1, 0]].concat();
        assert_eq!(freebsd::records(&list).map(|m| freebsd::int(m, 4)).collect::<Vec<_>>(), [2, 3]);
        // A length of nothing, or past the end, ends the list.
        assert_eq!(freebsd::records(&[0; 64]).count() + freebsd::records(&[255; 64]).count() + freebsd::records(&[127; 64]).count(), 0);
    }
}
