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
use std::sync::{Arc, Condvar, Mutex, OnceLock};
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
/// Seconds that what seems another program's may pass for one the helper's own program started,
/// which only a few systems tell.
const PROGRAMS_OWN: f64 = 30.0;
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
    /// count as its own, so what looks like others' may be its own. `container`: one works for
    /// it, which cannot hold still, so nothing else does for long.
    fn look(&mut self, o: &Others, unclear: bool, container: bool) {
        if self.idle && unclear {
            self.unclear += o.secs;
            self.hold_still |= self.unclear >= if o.busy() { LOOK_SOONER } else { LOOK_AFTER };
            self.hold_still &= !container || self.unclear < PROGRAMS_OWN;
            return;
        }
        // Kept over a busy look, which takes a second one to be believed.
        if !o.busy() || !self.idle {
            self.unclear = 0.0;
        }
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

/// Wakes the helper's threads that wait for something to do, so none looks again and again.
#[derive(Debug, Default)]
pub(crate) struct Bell(Mutex<u64>, Condvar);

impl Bell {
    pub(crate) fn ring(&self) {
        *self.0.lock().unwrap() += 1;
        self.1.notify_all();
    }

    /// How often it rang, for `wait`: asked before looking at what the ring is about.
    pub(crate) fn heard(&self) -> u64 {
        *self.0.lock().unwrap()
    }

    /// Until it rings, or rang since `heard`; `most` at the longest.
    pub(crate) fn wait(&self, heard: u64, most: Duration) {
        drop(self.1.wait_timeout_while(self.0.lock().unwrap(), most, |n| *n == heard));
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
    /// The machine could not be looked at for a while.
    unseen: AtomicBool,
    /// The machine is looked at, so either may change at any time.
    watched: AtomicBool,
    /// Paused by hand (`pause`): nothing is read, whatever else is said here.
    by_hand: AtomicBool,
    /// *Read now*: neither waits nor rests until the backlog is done.
    pub hurry: AtomicBool,
    /// How often *Read now* was asked for: one asked while a scan ran is not done with by it.
    demands: AtomicU64,
    /// The same for the recordings that wait, which take longer than all else.
    hurry_speech: AtomicBool,
    /// Answers of the built-in chat model under way (`answering`).
    answers: AtomicUsize,
    /// Rung when the store has something to do.
    pub(crate) bell: Bell,
}

impl Gate {
    /// The backlog waits now.
    pub fn waits(&self) -> bool {
        self.by_hand() || (self.wait.load(Ordering::Relaxed) || self.answers()) && !self.hurry.load(Ordering::Relaxed)
    }

    /// The built-in chat model answers until this is dropped, and the backlog waits: the answer's
    /// processor time is the helper's own, which `Judge` does not count, and reading beside it
    /// slows it down. Not with `Background::Full`, nor after *Read now*.
    pub(crate) fn answering(self: &Arc<Gate>) -> Answering {
        self.answers.fetch_add(1, Ordering::Relaxed);
        Answering(self.clone())
    }

    fn answers(&self) -> bool {
        self.answers.load(Ordering::Relaxed) > 0 && !self.full()
    }

    pub(crate) fn read_now(&self) {
        self.demands.fetch_add(1, Ordering::SeqCst);
        self.hurry.store(true, Ordering::SeqCst);
        self.hurry_speech.store(true, Ordering::Relaxed);
        self.bell.ring();
    }

    /// The last *Read now* asked for, for `served`.
    pub(crate) fn demand(&self) -> u64 {
        self.demands.load(Ordering::SeqCst)
    }

    /// All that waited at the time of `demand` is read: *Read now* is over, unless it was asked
    /// for again since.
    pub(crate) fn served(&self, demand: u64) {
        self.hurry.store(false, Ordering::SeqCst);
        if self.demand() != demand {
            self.hurry.store(true, Ordering::SeqCst);
        }
    }

    /// Whether recordings wait to be transcribed.
    pub(crate) fn speech_waits(&self) -> bool {
        self.by_hand() || (self.wait.load(Ordering::Relaxed) || self.answers()) && !self.hurry_speech.load(Ordering::Relaxed)
    }

    /// No recording is left.
    pub(crate) fn speech_done(&self) {
        self.hurry_speech.store(false, Ordering::Relaxed);
    }

    pub fn by_hand(&self) -> bool {
        self.by_hand.load(Ordering::Relaxed)
    }

    pub(crate) fn holds_still(&self) -> bool {
        self.still.load(Ordering::Relaxed) && !self.hurry.load(Ordering::Relaxed)
    }

    /// Whether a long run is to hold off its next part until the machine has been looked at.
    pub(crate) fn unseen(&self) -> bool {
        self.unseen.load(Ordering::Relaxed)
    }

    /// Whether it is paused by hand, looked at again: one small file every two seconds is all a
    /// pause costs.
    pub(crate) fn look_by_hand(&self) {
        self.say(&self.by_hand, pause::now().is_some());
    }

    /// Sets one of its flags; the bell rings when that changes it.
    fn say(&self, flag: &AtomicBool, on: bool) {
        if flag.swap(on, Ordering::Relaxed) != on {
            self.bell.ring();
        }
    }

    pub(crate) fn full(&self) -> bool {
        self.full.load(Ordering::Relaxed)
    }

    pub(crate) fn watched(&self) -> bool {
        self.watched.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn set(&self, wait: bool) {
        self.say(&self.wait, wait);
        self.watched.store(true, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn pause(&self, on: bool) {
        self.say(&self.by_hand, on);
    }
}

/// An answer under way (`Gate::answering`).
pub(crate) struct Answering(Arc<Gate>);

impl Drop for Answering {
    fn drop(&mut self) {
        self.0.answers.fetch_sub(1, Ordering::Relaxed);
        self.0.bell.ring();
    }
}

/// The pause by hand, as the file `reading.paused` in the cache folder: when it ends, in seconds
/// since 1970, or 0 for until it is resumed. The apps and the command line write it, whether a
/// helper runs or not, and a helper that starts finds it.
pub mod pause {
    use std::path::Path;

    const NAME: &str = "reading.paused";

    /// What the menus offer.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum For {
        Hour,
        Tomorrow,
        Resumed,
    }

    impl For {
        pub const ALL: [For; 3] = [For::Hour, For::Tomorrow, For::Resumed];

        pub fn label(self) -> String {
            crate::t!(match self {
                For::Hour => "reading.pause_hour",
                For::Tomorrow => "reading.pause_tomorrow",
                For::Resumed => "reading.pause_resumed",
            })
        }

        /// When it ends, from now.
        pub fn until(self) -> u64 {
            let now = crate::store::now();
            match self {
                For::Hour => now + 3600,
                For::Tomorrow => tomorrow(now, &jiff::tz::TimeZone::system()).unwrap_or(now + 12 * 3600),
                For::Resumed => 0,
            }
        }
    }

    /// Six in the morning: of the next day, or of this one while it is still night.
    fn tomorrow(now: u64, zone: &jiff::tz::TimeZone) -> Option<u64> {
        use jiff::ToSpan;
        let here = jiff::Timestamp::from_second(now as i64).ok()?.to_zoned_datetime(zone.clone()).datetime();
        let day = if here.hour() < 4 { here.date() } else { here.date().checked_add(1.day()).ok()? };
        crate::clock::from_local_in(day.at(6, 0, 0, 0), zone).map(|t| t as u64)
    }

    /// When a pause of `s` (`90m`, `2h`; see `span`) from now ends.
    pub fn after(s: &str) -> Option<u64> {
        Some(crate::store::now() + span(s)?)
    }

    /// `90`, `90m`, `2h` or `1d` as seconds (a bare number is minutes), a year at most.
    fn span(s: &str) -> Option<u64> {
        let digits = s.trim_end_matches(['m', 'h', 'd']);
        let unit = match &s[digits.len()..] {
            "" | "m" => 60,
            "h" => 3600,
            "d" => 86_400,
            _ => return None,
        };
        digits.parse::<u64>().ok()?.checked_mul(unit).filter(|n| (1..=366 * 86_400).contains(n))
    }

    /// Paused until `until` (0: until resumed), or with `None` resumed.
    pub fn set(until: Option<u64>) -> std::io::Result<()> {
        set_in(&crate::helper::folder().ok_or_else(|| std::io::Error::other("no cache folder"))?, until)
    }

    pub(crate) fn set_in(dir: &Path, until: Option<u64>) -> std::io::Result<()> {
        let file = dir.join(NAME);
        let Some(until) = until else {
            return std::fs::remove_file(file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
        };
        std::fs::create_dir_all(dir)?;
        crate::fs::replace(&file, format!("{until}\n").as_bytes(), true)
    }

    /// Whether reading is paused by hand now, and until when (0: until resumed).
    pub fn now() -> Option<u64> {
        now_in(&crate::helper::folder()?)
    }

    pub(crate) fn now_in(dir: &Path) -> Option<u64> {
        in_file(&dir.join(NAME), crate::store::now())
    }

    pub(super) fn in_file(file: &Path, now: u64) -> Option<u64> {
        let until = match std::fs::read_to_string(file) {
            // Not a time: paused all the same, as whoever wrote it meant.
            Ok(s) => s.trim().parse().unwrap_or(0),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => 0,
        };
        (until == 0 || until > now).then_some(until)
    }

    /// *Paused by hand until 14:05*, or until it is resumed; and that an older helper reads on.
    pub fn text(until: u64) -> String {
        let paused = if until == 0 { crate::t!("reading.paused") } else { crate::t!("reading.paused_until", "time" => crate::i18n::date_time(until)) };
        if crate::helper::older_reads() { format!("{paused} {}", crate::t!("reading.older_reads")) } else { paused }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_timed_pause_ends_by_itself() {
            let d = std::env::temp_dir().join(format!("coxswain-pause-{}", std::process::id()));
            let f = d.join(NAME);
            assert_eq!(in_file(&f, 100), None);
            set_in(&d, Some(200)).unwrap();
            assert_eq!((in_file(&f, 199), in_file(&f, 200)), (Some(200), None));
            set_in(&d, Some(0)).unwrap();
            assert_eq!(in_file(&f, u64::MAX), Some(0));
            set_in(&d, None).unwrap();
            set_in(&d, None).unwrap();
            assert_eq!(in_file(&f, 100), None);
            std::fs::write(&f, "soon").unwrap();
            assert_eq!(in_file(&f, 100), Some(0));
            std::fs::remove_dir_all(d).unwrap();
        }

        #[test]
        fn tomorrow_is_six_in_the_morning() {
            let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(1));
            let at = |s: &str| crate::clock::rfc3339(s).unwrap() as u64;
            assert_eq!(tomorrow(at("2026-12-31T14:00:00+01:00"), &zone), Some(at("2027-01-01T06:00:00+01:00")));
            assert_eq!(tomorrow(at("2026-12-31T01:00:00+01:00"), &zone), Some(at("2026-12-31T06:00:00+01:00")));
        }

        #[test]
        fn spans_are_minutes_hours_or_days() {
            assert_eq!(["30", "30m", "2h", "1d"].map(span), [Some(1800), Some(1800), Some(7200), Some(86_400)]);
            assert_eq!(["", "h", "0", "-1h", "2w", "1hh", "9999999999999999999h", "400d"].map(span), [None; 8]);
        }
    }
}

/// The helper's gate, for what it does besides the store: the name index's hourly rebuild.
static HELPER: OnceLock<Arc<Gate>> = OnceLock::new();

/// Whether this is the helper, and its backlog waits for the machine to be idle.
pub(crate) fn helper_waits() -> bool {
    HELPER.get().is_some_and(|g| g.waits())
}

/// Whether this is the helper, paused by hand.
pub(crate) fn helper_paused() -> bool {
    HELPER.get().is_some_and(|g| g.by_hand())
}

/// `gate` kept as `background` asks, until the process ends, and as a pause by hand has it. With *idle* the machine is looked at
/// every few seconds, and it waits from the start until that has shown an idle machine. Where the
/// system does not say how busy it is, it never waits: gently.
pub(crate) fn keep(gate: &Arc<Gate>, background: Background) {
    let _ = HELPER.set(gate.clone());
    gate.full.store(background == Background::Full, Ordering::Relaxed);
    // Before anything is read, not a moment later.
    gate.look_by_hand();
    gate.wait.store(background == Background::Idle, Ordering::Relaxed);
    gate.watched.store(true, Ordering::Relaxed);
    let watched = gate.clone();
    if std::thread::Builder::new().name("coxswain-idle".into()).spawn(move || watch(&watched, background)).is_err() {
        gate.wait.store(false, Ordering::Relaxed);
    }
}

fn watch(gate: &Gate, background: Background) {
    if background == Background::Idle {
        watch_machine(gate);
    }
    loop {
        std::thread::sleep(STEP);
        gate.look_by_hand();
    }
}

/// Returns where the system does not say how busy it is.
fn watch_machine(gate: &Gate) {
    let first = crate::busy::Source::new().and_then(|mut s| s.now().map(|c| (s, c)));
    let Some((mut source, mut before)) = first else {
        gate.wait.store(false, Ordering::Relaxed);
        crate::helper::note(format_args!("this system does not say how busy it is: the backlog is read gently, all the time"));
        return;
    };
    let (mut at, mut judge, mut ran) = (Instant::now(), Judge::default(), PROGRAMS.seen());
    let (mut elsewhere, mut contained) = (ELSEWHERE.seen(), CONTAINERS.seen());
    loop {
        let step = if judge.idle { STEP } else { STEP_WAITING };
        let until = Instant::now() + step;
        while Instant::now() < until {
            std::thread::sleep(STEP.min(until.saturating_duration_since(Instant::now())));
            gate.look_by_hand();
        }
        // Not read this once: the next look is over a longer time.
        let Some(now) = source.now() else { continue };
        let (programs, away) = (PROGRAMS.since(&mut ran), ELSEWHERE.since(&mut elsewhere) | CONTAINERS.since(&mut contained));
        if let Some(o) = crate::busy::between(&before, &now, at.elapsed().as_secs_f64(), programs) {
            let unclear = away
                || o.own_disk > OWN_DISK
                // The system's work for the helper's own reading is nobody's, and how much was read is not told.
                || o.busy() && now.own_disk.is_none() && !judge.hold_still
                || o.busy() && programs && now.low.is_none() && judge.unclear < PROGRAMS_OWN;
            judge.look(&o, unclear, CONTAINERS.now.load(Ordering::Relaxed) > 0);
        }
        (before, at) = (now, Instant::now());
        gate.say(&gate.wait, !judge.idle);
        gate.say(&gate.still, judge.hold_still);
        gate.unseen.store(judge.idle && judge.unclear >= LOOK_AFTER, Ordering::Relaxed);
    }
}

/// Work under way that is not in the helper's own processor time.
struct Runs {
    now: AtomicUsize,
    /// How many began and ended.
    turns: AtomicU64,
}

/// Programs the helper started, at a lowered priority.
static PROGRAMS: Runs = Runs { now: AtomicUsize::new(0), turns: AtomicU64::new(0) };
/// What a server on this machine does for the helper.
static ELSEWHERE: Runs = Runs { now: AtomicUsize::new(0), turns: AtomicU64::new(0) };
/// Containers that are not among its programs (`container_works`).
static CONTAINERS: Runs = Runs { now: AtomicUsize::new(0), turns: AtomicU64::new(0) };

impl Runs {
    fn begin(&'static self) -> Run {
        self.turns.fetch_add(1, Ordering::Relaxed);
        self.now.fetch_add(1, Ordering::Relaxed);
        Run(self, None)
    }

    fn seen(&self) -> u64 {
        self.turns.load(Ordering::Relaxed)
    }

    /// Whether any ran since `seen`, which is now.
    fn since(&self, seen: &mut u64) -> bool {
        let before = std::mem::replace(seen, self.seen());
        before != *seen || self.now.load(Ordering::Relaxed) > 0
    }
}

/// Counts as under way until it is dropped.
pub(crate) struct Run(&'static Runs, Option<u32>);

impl Drop for Run {
    fn drop(&mut self) {
        self.0.now.fetch_sub(1, Ordering::Relaxed);
        self.0.turns.fetch_add(1, Ordering::Relaxed);
        if let Some(pid) = self.1 {
            let mut children = CHILDREN.lock().unwrap();
            children.0.retain(|p| *p != pid);
            // Unix counts them itself once they ended.
            #[cfg(windows)]
            {
                children.1 += crate::busy::child(pid).map_or(0.0, |c| c.0);
            }
        }
    }
}

/// The programs under way, and the seconds of processor time of those that ended, where the
/// system does not keep them.
static CHILDREN: Mutex<(Vec<u32>, f64)> = Mutex::new((Vec::new(), 0.0));

/// (seconds of processor time, bytes to and from the disks) of the helper's programs, as far as
/// `busy::child` and this know.
pub(crate) fn children() -> (f64, f64) {
    let children = CHILDREN.lock().unwrap();
    children.0.iter().filter_map(|p| crate::busy::child(*p)).fold((children.1, 0.0), |a, c| (a.0 + c.0, a.1 + c.1))
}

/// The program `pid`, a child not waited for yet, works for this process: in the helper at the
/// lowest priority from now on.
pub(crate) fn program_runs(pid: u32) -> Run {
    if crate::helper::SERVING.load(Ordering::Relaxed) {
        #[cfg(unix)]
        // SAFETY: takes plain numbers; the child is not waited for yet, so its number is its own.
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS as _, pid as _, 19);
        }
        #[cfg(windows)]
        // SAFETY: the number is the child's own while its handle is open; ours is closed once.
        unsafe {
            use windows_sys::Win32::System::Threading::{IDLE_PRIORITY_CLASS, OpenProcess, PROCESS_SET_INFORMATION, SetPriorityClass};
            let process = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
            if !process.is_null() {
                SetPriorityClass(process, IDLE_PRIORITY_CLASS);
                windows_sys::Win32::Foundation::CloseHandle(process);
            }
        }
    }
    CHILDREN.lock().unwrap().0.push(pid);
    let mut run = PROGRAMS.begin();
    run.1 = Some(pid);
    run
}

pub(crate) fn server_works() -> Run {
    ELSEWHERE.begin()
}

/// A container of `runtime` works for the helper: docker's, and all in a virtual machine, are
/// not among its own programs.
pub(crate) fn container_works(runtime: &std::path::Path) -> Option<Run> {
    let own = cfg!(target_os = "linux") && !runtime.to_string_lossy().contains("docker");
    (!own).then(|| CONTAINERS.begin())
}

thread_local! {
    /// The gate the work on this thread gives way to, and whether only to a pause by hand.
    static WORK: RefCell<Option<(Arc<Gate>, bool)>> = const { RefCell::new(None) };
    static CUT: Cell<bool> = const { Cell::new(false) };
}

/// `f` as work of the backlog, which gives way when `gate` says wait: a program
/// `tools::Run` runs is ended (`cut_short`), a checksum holds on where it is (`give_way`).
pub(crate) fn backlog<T>(gate: &Arc<Gate>, f: impl FnOnce() -> T) -> T {
    yielding(gate, false, f)
}

/// Puts back the work this thread had before.
struct Reset(Option<(Arc<Gate>, bool)>);

impl Drop for Reset {
    fn drop(&mut self) {
        WORK.with(|w| *w.borrow_mut() = self.0.take());
    }
}

/// `backlog`, or for what was just saved, giving way only to a pause by hand.
pub(crate) fn yielding<T>(gate: &Arc<Gate>, only_by_hand: bool, f: impl FnOnce() -> T) -> T {
    let _reset = Reset(WORK.with(|w| w.borrow_mut().replace((gate.clone(), only_by_hand))));
    f()
}

/// `f` apart from the work of this thread, so what it runs is never ended to give way: a short
/// program that stops a container, or whose answer is kept for as long as the helper runs.
pub(crate) fn aside<T>(f: impl FnOnce() -> T) -> T {
    let _reset = Reset(WORK.with(|w| w.borrow_mut().take()));
    f()
}

/// Whether the program this thread waits for is to end now: the machine is no longer idle.
/// Noted, for `was_cut_short`.
pub(crate) fn cut_short() -> bool {
    let cut = WORK.with(|w| w.borrow().as_ref().is_some_and(|(g, hand)| if *hand { g.by_hand() } else { g.waits() }));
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
    let Some((gate, hand)) = WORK.with(|w| w.borrow().clone()) else { return };
    while (gate.by_hand() || !hand && (gate.waits() || gate.holds_still())) && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// `f` in `low` when this thread's work is the backlog's, which it then is there too.
pub(crate) fn low_backlog<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    match WORK.with(|w| w.borrow().clone()) {
        Some((gate, by_hand)) => low(|| yielding(&gate, by_hand, f)),
        None => f(),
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

    #[test]
    fn a_read_now_asked_for_meanwhile_is_not_done_with() {
        let g = Gate::default();
        g.read_now();
        let first = g.demand();
        g.read_now();
        g.served(first);
        assert!(g.hurry.load(Ordering::Relaxed), "the second still stands");
        g.served(g.demand());
        assert!(!g.hurry.load(Ordering::Relaxed));
    }

    #[test]
    fn the_backlog_waits_for_an_answer() {
        let g = Arc::new(Gate::default());
        assert!(!g.waits() && !g.speech_waits(), "the machine is idle");
        let (heard, one, two) = (g.bell.heard(), g.answering(), g.answering());
        assert!(g.waits() && g.speech_waits());
        drop(one);
        assert!(g.waits(), "another still answers");
        g.read_now();
        assert!(!g.waits() && !g.speech_waits(), "Read now was asked for");
        g.served(g.demand());
        g.full.store(true, Ordering::Relaxed);
        assert!(!g.waits(), "full waits for nothing");
        g.full.store(false, Ordering::Relaxed);
        assert!(g.waits());
        drop(two);
        assert!(!g.waits() && g.bell.heard() > heard, "and the threads that wait are told");
    }

    fn look(processors: f64) -> Others {
        Others { secs: 5.0, processors, of: 32.0, ..Others::default() }
    }

    fn idle() -> Judge {
        let mut j = Judge::default();
        for _ in 0..36 {
            assert!(!j.idle, "a few minutes first");
            j.look(&look(0.2), false, false);
        }
        assert!(j.idle);
        j
    }

    #[test]
    fn one_busy_processor_of_many_is_not_idle() {
        let mut j = idle();
        j.look(&look(1.0), false, false);
        assert!(j.idle, "a moment's burst pauses nothing");
        j.look(&look(1.0), false, false);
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
            j.look(&look(if i % 30 < 6 { 1.0 } else { 0.1 }), false, false);
            assert!(!j.idle, "look {i}");
        }
        // Busy for one look now and then: the few minutes begin again each time.
        for i in 0..300 {
            j.look(&look(if i % 20 == 0 { 1.0 } else { 0.1 }), false, false);
            assert!(!j.idle, "look {i}");
        }
    }

    #[test]
    fn work_that_cannot_be_told_apart_asks_for_a_clear_look() {
        // The helper's own work through a server looks like another program's: it does not pause
        // for minutes over itself, but holds still for one clear look.
        let mut j = idle();
        for _ in 0..10 {
            j.look(&look(8.0), true, false);
            assert!(j.idle && j.hold_still);
        }
        j.look(&look(0.1), false, false);
        assert!(j.idle && !j.hold_still, "it was its own");
        // Quiet as it seems, a look is had now and then.
        j.look(&look(0.0), true, false);
        assert!(!j.hold_still);
        (0..2).for_each(|_| j.look(&look(0.0), true, false));
        assert!(j.hold_still);
        // It was not: the look that finds others takes one more to be sure, still held.
        j.look(&look(1.0), false, false);
        assert!(j.idle && j.hold_still);
        j.look(&look(1.0), false, false);
        assert!(!j.idle && !j.hold_still);
    }

    #[test]
    fn nothing_waits_long_for_a_container_that_cannot_hold_still() {
        let mut j = idle();
        (0..5).for_each(|_| j.look(&look(8.0), true, true));
        assert!(j.hold_still);
        (0..100).for_each(|_| j.look(&look(8.0), true, true));
        assert!(j.idle && !j.hold_still && j.unclear > LOOK_AFTER);
        // It ended: now a clear look can be had.
        j.look(&look(8.0), true, false);
        assert!(j.hold_still);
    }

    #[test]
    fn a_run_is_seen_by_the_look_after_its_end() {
        static RUNS: Runs = Runs { now: AtomicUsize::new(0), turns: AtomicU64::new(0) };
        let mut seen = RUNS.seen();
        let run = RUNS.begin();
        assert!(RUNS.since(&mut seen));
        drop(run);
        assert!(RUNS.since(&mut seen) && !RUNS.since(&mut seen));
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
