//! The search helper keeps out of the way of whatever else the machine does: its reading runs at
//! the lowest priority a system has (`low`), and with `[search] background = "idle"`, the
//! default, its backlog waits until other programs have left the machine alone for a while
//! (`Judge`, fed by `watch` with what `busy` measures; `Gate` is what the store asks).
//!
//! Only work that holds no lock runs low. A thread at the lowest priority that is put aside while
//! it holds the store keeps every search waiting for as long as the machine is busy, and on Linux
//! it cannot raise itself again; so the store is read and written at normal priority, and what is
//! long (taking the text out of a file, checksums, vectors) goes to threads that never touch it.

use crate::busy::Others;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// How long others must have left the machine alone, in one go, before it counts as idle: longer
/// than the pause between two runs of a benchmark.
const IDLE_AFTER: f64 = 180.0;
/// The processors others may keep at work on an idle machine, however many it has: one program
/// that keeps a single one busy is disturbed by a neighbour (clock speeds, cache, memory). At
/// most a quarter of a small machine.
const PROCESSORS: f64 = 0.5;
/// Bytes a second others may move to and from the disks, and the share of the time a disk may work for them.
const DISK: f64 = 20e6;
const DISK_BUSY: f64 = 0.5;
/// The graphics card's use, in percent, that a still desktop stays below.
const GRAPHICS: f64 = 50.0;
/// Bytes a second of the helper's own at which the system's work for them (encryption,
/// checksums, counted as nobody's) may pass for another program's.
const OWN_DISK: f64 = 100e6;
/// Looks in a row that find the machine busy before work pauses: a moment's burst is none.
const BUSY_LOOKS: u32 = 2;
/// Seconds of work nobody can be told apart in before the helper holds still for a clear look,
/// and before it does when that work looks like another program's.
const LOOK_AFTER: f64 = 15.0;
const LOOK_SOONER: f64 = 5.0;
/// Between two looks: while the helper may work, and while it waits.
const STEP: Duration = Duration::from_secs(2);
const STEP_WAITING: Duration = Duration::from_secs(5);

impl Others {
    fn busy(&self) -> bool {
        self.processors > PROCESSORS.min(self.of / 4.0)
            || self.disk.is_some_and(|d| d > DISK)
            || self.disk_busy > DISK_BUSY
            || self.graphics > GRAPHICS
    }
}

/// Whether the machine is idle, from one look after another.
#[derive(Debug, Default, PartialEq)]
struct Judge {
    idle: bool,
    /// Seconds others have left the machine alone.
    quiet: f64,
    /// Looks in a row that found it busy.
    busy: u32,
    /// Seconds since a look at which the helper's own work could be told from others'.
    unclear: f64,
    /// The helper is to hold still until such a look has been had.
    hold_still: bool,
}

impl Judge {
    /// One more look. `unclear`: the helper had work done meanwhile that the system does not
    /// count as its own, so what looks like others' may be its own.
    fn look(&mut self, o: &Others, unclear: bool) {
        if self.idle && unclear {
            self.unclear += o.secs;
            self.hold_still |= self.unclear >= if o.busy() { LOOK_SOONER } else { LOOK_AFTER };
            return;
        }
        self.unclear = 0.0;
        if o.busy() {
            self.quiet = 0.0;
            self.busy += 1;
            if self.busy >= BUSY_LOOKS {
                self.idle = false;
                self.hold_still = false;
            }
        } else {
            self.busy = 0;
            self.hold_still = false;
            self.quiet += o.secs;
            self.idle |= self.quiet >= IDLE_AFTER;
        }
    }
}

/// `[search] background`: when the backlog is worked through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Background {
    /// Only while the machine is idle.
    #[default]
    Idle,
    /// All the time, resting as long as it works.
    Gentle,
    /// All the time, without rests.
    Full,
}

impl Background {
    /// Each as it is written in `config.toml`.
    pub const ALL: [(&'static str, Background); 3] = [("idle", Background::Idle), ("gentle", Background::Gentle), ("full", Background::Full)];

    /// Anything else written there is the default.
    pub fn of(cfg: &crate::config::SearchConfig) -> Background {
        Background::ALL.iter().find(|(n, _)| *n == cfg.background).map(|(_, b)| *b).unwrap_or_default()
    }
}

/// What the store asks before it goes on with its backlog.
#[derive(Debug, Default)]
pub struct Gate {
    /// The backlog waits: the machine is not idle.
    wait: AtomicBool,
    /// Hold still for a moment, so the machine can be looked at without the helper's own work.
    still: AtomicBool,
    /// No rests (`Background::Full`).
    full: AtomicBool,
    /// The machine is looked at, so either may change at any time.
    watched: AtomicBool,
}

impl Gate {
    pub fn waits(&self) -> bool {
        self.wait.load(Ordering::Relaxed)
    }

    pub(crate) fn holds_still(&self) -> bool {
        self.still.load(Ordering::Relaxed)
    }

    pub(crate) fn full(&self) -> bool {
        self.full.load(Ordering::Relaxed)
    }

    pub(crate) fn watched(&self) -> bool {
        self.watched.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn set(&self, wait: bool) {
        self.wait.store(wait, Ordering::Relaxed);
        self.watched.store(true, Ordering::Relaxed);
    }
}

/// The helper's gate, for what it does besides the store: the name index's hourly rebuild.
static HELPER: OnceLock<Arc<Gate>> = OnceLock::new();

/// Whether this is the helper, and its backlog waits for the machine to be idle.
pub(crate) fn helper_waits() -> bool {
    HELPER.get().is_some_and(|g| g.waits())
}

/// `gate` kept as `background` asks, until the process ends: with *idle* the machine is looked at
/// every few seconds, and it waits from the start until that has shown an idle machine. Where the
/// system does not say how busy it is, it never waits: gently.
pub(crate) fn keep(gate: &Arc<Gate>, background: Background) {
    let _ = HELPER.set(gate.clone());
    gate.full.store(background == Background::Full, Ordering::Relaxed);
    if background != Background::Idle {
        return;
    }
    let gate = gate.clone();
    gate.wait.store(true, Ordering::Relaxed);
    gate.watched.store(true, Ordering::Relaxed);
    let watched = gate.clone();
    if std::thread::Builder::new().name("coxswain-idle".into()).spawn(move || watch(&watched)).is_err() {
        gate.wait.store(false, Ordering::Relaxed);
    }
}

fn watch(gate: &Gate) {
    let first = crate::busy::Source::new().and_then(|mut s| s.now().map(|c| (s, c)));
    let Some((mut source, mut before)) = first else {
        gate.wait.store(false, Ordering::Relaxed);
        crate::helper::note(format_args!("this system does not say how busy it is: the backlog is read gently, all the time"));
        return;
    };
    let (mut at, mut judge, mut ran) = (Instant::now(), Judge::default(), PROGRAMS.seen());
    let mut elsewhere = ELSEWHERE.seen();
    loop {
        std::thread::sleep(if judge.idle { STEP } else { STEP_WAITING });
        // Not read this once: the next look is over a longer time.
        let Some(now) = source.now() else { continue };
        let (programs, away) = (PROGRAMS.since(&mut ran), ELSEWHERE.since(&mut elsewhere));
        if let Some(o) = crate::busy::between(&before, &now, at.elapsed().as_secs_f64(), programs) {
            judge.look(&o, away || programs && now.low.is_none() || o.own_disk > OWN_DISK);
        }
        (before, at) = (now, Instant::now());
        gate.wait.store(!judge.idle, Ordering::Relaxed);
        gate.still.store(judge.hold_still, Ordering::Relaxed);
    }
}

/// Work under way that is not in the helper's own processor time.
struct Runs {
    now: AtomicUsize,
    began: AtomicU64,
}

/// Programs the helper started, at a lowered priority.
static PROGRAMS: Runs = Runs { now: AtomicUsize::new(0), began: AtomicU64::new(0) };
/// What a server on this machine does for the helper.
static ELSEWHERE: Runs = Runs { now: AtomicUsize::new(0), began: AtomicU64::new(0) };

impl Runs {
    fn begin(&'static self) -> Run {
        self.began.fetch_add(1, Ordering::Relaxed);
        self.now.fetch_add(1, Ordering::Relaxed);
        Run(self)
    }

    fn seen(&self) -> u64 {
        self.began.load(Ordering::Relaxed)
    }

    /// Whether any ran since `seen`, which is now.
    fn since(&self, seen: &mut u64) -> bool {
        let before = std::mem::replace(seen, self.seen());
        before != *seen || self.now.load(Ordering::Relaxed) > 0
    }
}

/// Counts as under way until it is dropped.
pub(crate) struct Run(&'static Runs);

impl Drop for Run {
    fn drop(&mut self) {
        self.0.now.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) fn program_runs() -> Run {
    PROGRAMS.begin()
}

pub(crate) fn server_works() -> Run {
    ELSEWHERE.begin()
}

thread_local! {
    /// The gate the work on this thread gives way to.
    static WORK: RefCell<Option<Arc<Gate>>> = const { RefCell::new(None) };
    static CUT: Cell<bool> = const { Cell::new(false) };
}

/// `f` as work of the backlog, which gives way when `gate` says wait: a program `tools::wait`
/// waits for is ended (`cut_short`), a checksum holds on where it is (`give_way`).
pub(crate) fn backlog<T>(gate: &Arc<Gate>, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<Arc<Gate>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            WORK.with(|w| *w.borrow_mut() = self.0.take());
        }
    }
    let _reset = Reset(WORK.with(|w| w.borrow_mut().replace(gate.clone())));
    f()
}

/// Whether the program this thread waits for is to end now: the machine is no longer idle.
/// Noted, for `was_cut_short`.
pub(crate) fn cut_short() -> bool {
    let cut = WORK.with(|w| w.borrow().as_ref().is_some_and(|g| g.waits()));
    if cut {
        CUT.with(|c| c.set(true));
    }
    cut
}

/// Whether a program was ended by `cut_short` on this thread since the last call.
pub(crate) fn was_cut_short() -> bool {
    CUT.with(|c| c.replace(false))
}

/// Holds this thread's work while its gate says wait, or hold still; not once `stop` is set.
pub(crate) fn give_way(stop: &AtomicBool) {
    let Some(gate) = WORK.with(|w| w.borrow().clone()) else { return };
    while (gate.waits() || gate.holds_still()) && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// `f` at the lowest priority in the helper, waited for; as it is in an app, whose user waits.
/// Never with the store's lock held, nor taking it.
pub(crate) fn low<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    static LOW: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    if !crate::helper::SERVING.load(Ordering::Relaxed) {
        return f();
    }
    // Two: the files a round of vectors needs are read while another reads on.
    match LOW.get_or_init(|| low_pool(2, "coxswain-reading")) {
        Some(p) => p.install(f),
        None => f(),
    }
}

/// `make` run `low`, each part it gives out handled here, at normal priority, by `take`: for
/// long work whose results go into the store as they come. `make` is told `false` once `take`
/// failed, and is to end.
pub(crate) fn low_parts<P: Send, T: Send, E>(
    make: impl FnOnce(&mut dyn FnMut(P) -> bool) -> T + Send,
    mut take: impl FnMut(P) -> Result<(), E>,
) -> Result<T, E> {
    // One part made while the one before it is written, no more held.
    let (tx, rx) = std::sync::mpsc::sync_channel::<P>(0);
    std::thread::scope(|s| {
        let made = s.spawn(move || low(move || make(&mut |p| tx.send(p).is_ok())));
        let mut taken = Ok(());
        for p in &rx {
            taken = take(p);
            if taken.is_err() {
                break;
            }
        }
        drop(rx);
        let made = made.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
        taken.map(|()| made)
    })
}

/// `n` threads at the lowest priority in the helper, as the others in an app.
pub(crate) fn low_pool(n: usize, name: &'static str) -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(n)
        .thread_name(move |i| format!("{name}-{i}"))
        .start_handler(|_| {
            if crate::helper::SERVING.load(Ordering::Relaxed) {
                lower();
            }
        })
        .build()
        .ok()
}

/// This thread at the lowest processor and disk priority, for good. Programs it starts begin
/// there on Linux; `tools::low` starts them there on every system.
///
/// Nothing on FreeBSD, NetBSD and OpenBSD: only a whole process has a priority there, and the
/// helper's would slow down the searches it answers.
fn lower() {
    // Not `SCHED_IDLE`: the memory allocator's locks are shared with the threads that answer, and
    // a thread put aside there comes back five times later than at nice 19.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: both act on the calling thread alone and take plain numbers.
    unsafe {
        const WHO_PROCESS: libc::c_int = 1;
        const CLASS_IDLE: libc::c_int = 3 << 13;
        // Linux keeps a nice value per thread, and 0 is the calling one.
        libc::setpriority(libc::PRIO_PROCESS as _, 0, 19);
        libc::syscall(libc::SYS_ioprio_set, WHO_PROCESS, 0, CLASS_IDLE);
    }
    // Utility, not background: background keeps a thread on the slow cores with its disk reads
    // held back even on an idle Mac, where the backlog barely moved (2.1.2).
    #[cfg(target_os = "macos")]
    // SAFETY: acts on the calling thread alone.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    #[cfg(windows)]
    // SAFETY: the calling thread's own handle, which needs no closing. Lowers its disk and memory
    // priority with the processor's.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
    #[cfg(target_os = "illumos")]
    illumos::lower();
}

#[cfg(target_os = "illumos")]
mod illumos {
    use std::ffi::{c_int, c_long};

    unsafe extern "C" {
        fn priocntl(idtype: c_int, id: libc::id_t, cmd: c_int, ...) -> c_long;
    }

    /// The calling thread's (LWP's) time-sharing priority as low as it goes.
    pub fn lower() {
        const P_LWPID: c_int = 8;
        const P_MYID: libc::id_t = -1;
        const PC_SETXPARMS: c_int = 7;
        const TS_KY_UPRI: c_int = 2;
        // SAFETY: a class name, then key and value pairs ended by 0, as priocntl(2) asks.
        unsafe { priocntl(P_LWPID, P_MYID, PC_SETXPARMS, c"TS".as_ptr(), TS_KY_UPRI, -60 as c_long, 0 as c_int) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(processors: f64) -> Others {
        Others { secs: 5.0, processors, of: 32.0, ..Others::default() }
    }

    fn idle() -> Judge {
        let mut j = Judge::default();
        for _ in 0..36 {
            assert!(!j.idle, "a few minutes first");
            j.look(&look(0.2), false);
        }
        assert!(j.idle);
        j
    }

    #[test]
    fn one_busy_processor_of_many_is_not_idle() {
        let mut j = idle();
        j.look(&look(1.0), false);
        assert!(j.idle, "a moment's burst pauses nothing");
        j.look(&look(1.0), false);
        assert!(!j.idle, "one of 32 kept busy does, at the second look");
        // A machine of one processor: a quarter of it.
        assert!(Others { of: 1.0, ..look(0.4) }.busy() && !Others { of: 1.0, ..look(0.2) }.busy());
        for o in [Others { disk: Some(30e6), ..look(0.0) }, Others { disk_busy: 0.9, ..look(0.0) }, Others { graphics: 90.0, ..look(0.0) }] {
            assert!(o.busy(), "{o:?}");
        }
    }

    #[test]
    fn gaps_between_the_runs_of_a_benchmark_are_not_idle() {
        let mut j = Judge::default();
        // Half a minute of work, two minutes of none, for hours.
        for i in 0..3000 {
            j.look(&look(if i % 30 < 6 { 1.0 } else { 0.1 }), false);
            assert!(!j.idle, "look {i}");
        }
        // Busy for one look now and then: the few minutes begin again each time.
        for i in 0..300 {
            j.look(&look(if i % 20 == 0 { 1.0 } else { 0.1 }), false);
            assert!(!j.idle, "look {i}");
        }
    }

    #[test]
    fn work_that_cannot_be_told_apart_asks_for_a_clear_look() {
        // The helper's own work through a server looks like another program's: it does not pause
        // for minutes over itself, but holds still for one clear look.
        let mut j = idle();
        for _ in 0..10 {
            j.look(&look(8.0), true);
            assert!(j.idle && j.hold_still);
        }
        j.look(&look(0.1), false);
        assert!(j.idle && !j.hold_still, "it was its own");
        // Quiet as it seems, a look is had now and then.
        j.look(&look(0.0), true);
        assert!(!j.hold_still);
        (0..2).for_each(|_| j.look(&look(0.0), true));
        assert!(j.hold_still);
        // It was not: the look that finds others takes one more to be sure, still held.
        j.look(&look(1.0), false);
        assert!(j.idle && j.hold_still);
        j.look(&look(1.0), false);
        assert!(!j.idle && !j.hold_still);
    }

    #[test]
    fn work_gives_way_only_as_the_backlogs() {
        let gate = Arc::new(Gate::default());
        gate.set(true);
        assert!(!cut_short(), "what a user waits for goes on");
        backlog(&gate, || {
            assert!(cut_short());
            give_way(&AtomicBool::new(true));
        });
        assert!(was_cut_short() && !was_cut_short());
        assert!(!cut_short());
        gate.set(false);
        assert!(!backlog(&gate, cut_short) && !was_cut_short());
    }

    #[test]
    fn parts_come_in_order_and_a_failure_ends_the_work() {
        let count = |give: &mut dyn FnMut(u32) -> bool| (0..100).take_while(|&n| give(n)).count();
        let mut got = vec![];
        assert_eq!(low_parts(count, |n| { got.push(n); Ok::<(), ()>(()) }), Ok(100));
        assert_eq!(got, (0..100).collect::<Vec<_>>());
        assert_eq!(low_parts(count, |n| if n < 3 { Ok(()) } else { Err(n) }), Err(3));
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn reading_runs_low_and_the_threads_that_answer_do_not() {
        // SAFETY: asks about the calling thread alone.
        let nice = || unsafe { libc::getpriority(libc::PRIO_PROCESS as _, 0) };
        let before = nice();
        std::thread::spawn(move || {
            lower();
            assert_eq!(nice(), 19);
            // SAFETY: as above.
            assert_eq!(unsafe { libc::syscall(libc::SYS_ioprio_get, 1, 0) } >> 13, 3, "idle disk class");
            let child = std::process::Command::new("nice").output().unwrap();
            assert_eq!(String::from_utf8_lossy(&child.stdout).trim(), "19", "a program it starts");
        })
        .join()
        .unwrap();
        assert_eq!(nice(), before, "only that thread");
    }
}
