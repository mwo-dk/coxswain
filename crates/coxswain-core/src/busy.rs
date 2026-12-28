//! How busy the machine is with other programs' work, for the search helper (`gentle`): each
//! system's own counters read twice, less what the helper itself used in between. Reading them
//! costs a few system calls and starts no program.

/// Counters that only grow, as they are at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Counters {
    /// What all processors did, in the system's own unit: the time they worked, of that the time
    /// programs with a lowered priority had (where the system counts it), and all time.
    pub busy: f64,
    pub low: Option<f64>,
    pub all: f64,
    pub processors: f64,
    /// Seconds of processor time this process had, of that at a lowered priority, and what its
    /// programs had, those that ended and those under way: all of it, or where `low` is counted
    /// only the system's part.
    pub own: f64,
    pub own_low: f64,
    pub programs: f64,
    /// Bytes the disks moved, and the milliseconds the busiest was at work.
    pub disk: Option<f64>,
    pub disk_ms: Option<f64>,
    /// What this process moved: bytes where the system says, else how many times it had to go to a disk.
    pub own_disk: Option<f64>,
    pub own_trips: f64,
    /// The graphics card's use now, in percent.
    pub graphics: Option<f64>,
}

/// What other programs used between two looks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Others {
    /// How long the look was, in seconds.
    pub secs: f64,
    /// Processors kept at work.
    pub processors: f64,
    /// How many the machine has.
    pub of: f64,
    /// Bytes a second to and from the disks; none where it cannot be told from the helper's.
    pub disk: Option<f64>,
    /// How much of the time the busiest disk worked, 0 to 1, for others alone.
    pub disk_busy: f64,
    pub graphics: f64,
    /// Bytes a second the helper itself moved: many of them cost the system processor time that
    /// is nobody's (encryption, checksums).
    pub own_disk: f64,
}

/// Disk trips a second that make the helper's own share of the disks too large to pass over,
/// where the system does not say how many bytes they were.
const TRIPS: f64 = 50.0;

/// What others used from `a` to `b`, `secs` later. `programs`: the helper ran programs
/// meanwhile, at a lowered priority. `None` when the counters went back or stood still.
pub(crate) fn between(a: &Counters, b: &Counters, secs: f64, programs: bool) -> Option<Others> {
    let all = b.all - a.all;
    if all <= 0.0 || b.busy < a.busy || secs <= 0.0 {
        return None;
    }
    // In processors: the shares of all time, times how many there are.
    let of = b.processors;
    let share = |d: f64| d / all * of;
    let mut used = share(b.busy - a.busy) - (b.own - a.own) / secs;
    if programs {
        // Its programs are counted only once they end, but the time of everything at a lowered
        // priority shows at once: theirs, and the helper's own such threads, taken off already.
        let low = b.low.unwrap_or(0.0) - a.low.unwrap_or(0.0);
        // A thread or a program that ended takes its time along.
        used -= (share(low) - (b.own_low - a.own_low).max(0.0) / secs).max(0.0) + ((b.programs - a.programs) / secs).max(0.0);
    }
    let trips = (b.own_trips - a.own_trips) / secs;
    let moved = b.disk.zip(a.disk).map(|(b, a)| ((b - a) / secs).max(0.0));
    let own_disk = b.own_disk.zip(a.own_disk).map(|(b, a)| ((b - a) / secs).max(0.0));
    let disk = match own_disk {
        Some(own) => moved.map(|m| (m - own).max(0.0)),
        None => moved.filter(|_| trips < TRIPS && !programs),
    };
    let worked = b.disk_ms.zip(a.disk_ms).map_or(0.0, |(b, a)| ((b - a) / (secs * 1000.0)).clamp(0.0, 1.0));
    Some(Others {
        secs,
        processors: used.max(0.0),
        of,
        disk,
        // How long a disk worked cannot be shared out: others' when most of the bytes were.
        disk_busy: if disk.zip(moved).is_some_and(|(others, all)| others * 2.0 > all) { worked } else { 0.0 },
        graphics: b.graphics.unwrap_or(0.0),
        own_disk: own_disk.unwrap_or(0.0),
    })
}

/// The processor time and disk trips of this process, from getrusage(2).
#[cfg(unix)]
fn own(c: &mut Counters) {
    let of = |who| {
        // SAFETY: a zeroed `rusage` is valid, and getrusage fills it.
        let mut r: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(who, &mut r) };
        r
    };
    let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    let me = of(libc::RUSAGE_SELF);
    c.own = secs(me.ru_utime) + secs(me.ru_stime);
    c.own_trips = me.ru_inblock as f64 + me.ru_oublock as f64;
    let ended = of(libc::RUSAGE_CHILDREN);
    c.programs = secs(ended.ru_stime) + crate::gentle::children().0;
    if c.low.is_none() {
        c.programs += secs(ended.ru_utime);
    }
}

#[cfg(unix)]
fn processors() -> f64 {
    // SAFETY: takes and gives a number.
    (unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }).max(1) as f64
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod system {
    use super::Counters;

    /// The time each disk had worked, and the most any did from look to look, added up.
    #[derive(Default)]
    pub struct Source(std::collections::HashMap<String, f64>, f64);

    impl Source {
        pub fn new() -> Option<Source> {
            Some(Source::default())
        }

        /// None on Android, which keeps `/proc/stat` from apps.
        pub fn now(&mut self) -> Option<Counters> {
            let read = |p: &str| std::fs::read_to_string(p).ok();
            let mut c = Counters { processors: super::processors(), ..Counters::default() };
            (c.busy, c.low, c.all) = stat(&read("/proc/stat")?)?;
            super::own(&mut c);
            // SAFETY: takes and gives a number.
            let tick = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
            for task in std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten() {
                c.own_low += std::fs::read_to_string(task.path().join("stat")).ok().and_then(|s| low_ticks(&s)).unwrap_or(0.0) / tick;
            }
            // A disk of its own has a `device`; partitions, loops, mapped and compressed ones are
            // on one that is counted already.
            let whole = |name: &str| std::path::Path::new("/sys/block").join(name).join("device").exists();
            if let Some(disks) = read("/proc/diskstats").map(|s| diskstats(&s, whole)) {
                c.disk = Some(disks.iter().map(|d| d.1).sum());
                self.1 += disks.iter().map(|(name, _, ms)| ms - self.0.get(name).unwrap_or(ms)).fold(0.0, f64::max);
                self.0 = disks.into_iter().map(|(name, _, ms)| (name, ms)).collect();
                c.disk_ms = Some(self.1);
                // Those of ended programs are in this process's own.
                c.own_disk = read("/proc/self/io").map(|s| io(&s) + crate::gentle::children().1);
            }
            // AMD's driver says it for the cost of reading a file; the others only by a program.
            c.graphics = std::fs::read_dir("/sys/class/drm")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| std::fs::read_to_string(e.path().join("device/gpu_busy_percent")).ok()?.trim().parse().ok())
                .reduce(f64::max);
            Some(c)
        }
    }

    /// The first line of `/proc/stat`: (at work, of that niced, all).
    fn stat(s: &str) -> Option<(f64, Option<f64>, f64)> {
        let v: Vec<f64> = s.lines().next()?.strip_prefix("cpu ")?.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        // user nice system idle iowait irq softirq steal; guests are in user already.
        let [user, nice, system, idle, wait, irq, soft, steal] = *v.first_chunk::<8>()?;
        let busy = user + nice + system + irq + soft;
        Some((busy, Some(nice), busy + idle + wait + steal))
    }

    /// The ticks a thread had outside the system, from its `stat`, when its nice value is above 0.
    fn low_ticks(s: &str) -> Option<f64> {
        // The name, in brackets, may hold anything.
        let f: Vec<&str> = s.rsplit_once(')')?.1.split_whitespace().collect();
        let nice: i32 = f.get(16)?.parse().ok()?;
        if nice > 0 { f.get(11)?.parse().ok() } else { None }
    }

    /// `/proc/diskstats`: the disks `whole` names, with the bytes each moved and the time it worked.
    fn diskstats(s: &str, whole: impl Fn(&str) -> bool) -> Vec<(String, f64, f64)> {
        s.lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                let n = |i: usize| f.get(i).and_then(|n| n.parse::<f64>().ok()).unwrap_or(0.0);
                (f.len() >= 13 && whole(f[2])).then(|| (f[2].to_string(), (n(5) + n(9)) * 512.0, n(12)))
            })
            .collect()
    }

    /// A program under way: its time in the system (the rest is niced, `Counters::low`), and
    /// what it moved to and from the disks.
    pub fn child(pid: u32) -> Option<(f64, f64)> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // SAFETY: takes and gives a number.
        let tick = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
        let system: f64 = s.rsplit_once(')')?.1.split_whitespace().nth(12)?.parse().ok()?;
        Some((system / tick, std::fs::read_to_string(format!("/proc/{pid}/io")).map_or(0.0, |s| io(&s))))
    }

    /// `/proc/<pid>/io`: what a process and its ended programs had read and written.
    fn io(s: &str) -> f64 {
        s.lines()
            .filter_map(|l| l.strip_prefix("read_bytes: ").or_else(|| l.strip_prefix("write_bytes: ")))
            .filter_map(|n| n.parse::<f64>().ok())
            .sum()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn busy_reads_what_linux_prints() {
            assert_eq!(stat("cpu  100 20 30 1000 40 5 6 7 8 9\ncpu0 1 1 1\n"), Some((161.0, Some(20.0), 1208.0)));
            assert_eq!(stat("intr 5"), None);
            let task = |nice: i32| format!("12 (a ) b) S 1 1 1 0 -1 4194304 1 0 0 0 250 30 0 0 39 {nice} 5 0 1");
            assert_eq!((low_ticks(&task(19)), low_ticks(&task(0))), (Some(250.0), None));
            let disks = " 259 0 nvme0n1 10 0 2000 5 20 0 4000 6 0 700 11 0 0 0 0 0 0\n 259 1 nvme0n1p1 10 0 2000 5 20 0 4000 6 0 700 11\n 8 0 sda 1 0 8 1 0 0 0 0 0 900 1\n";
            assert_eq!(diskstats(disks, |n| !n.ends_with("p1")), [("nvme0n1".into(), 6000.0 * 512.0, 700.0), ("sda".into(), 8.0 * 512.0, 900.0)]);
            assert_eq!(io("rchar: 9\nread_bytes: 4096\nwrite_bytes: 512\ncancelled_write_bytes: 7\n"), 4608.0);
        }
    }
}

#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
mod system {
    use super::Counters;

    pub struct Source;

    /// A sysctl's value by its name's numbers, no longer than `most` bytes.
    fn numbered(mib: &[libc::c_int], most: usize) -> Option<Vec<u8>> {
        let (mut v, mut len) = (vec![0u8; most], most);
        // SAFETY: `len` is the room `v` has; the kernel writes no more and says how much it did.
        let r = unsafe { libc::sysctl(mib.as_ptr(), mib.len() as _, v.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
        (r == 0).then(|| {
            v.truncate(len);
            v
        })
    }

    #[cfg(not(target_os = "openbsd"))]
    fn named(name: &std::ffi::CStr, most: usize) -> Option<Vec<u8>> {
        let (mut v, mut len) = (vec![0u8; most], most);
        // SAFETY: as in `numbered`.
        let r = unsafe { libc::sysctlbyname(name.as_ptr(), v.as_mut_ptr().cast(), &mut len, std::ptr::null(), 0) };
        (r == 0).then(|| {
            v.truncate(len);
            v
        })
    }

    fn u64_at(v: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_ne_bytes(v.get(at..at + 8)?.try_into().ok()?))
    }

    /// The states of all processors together: user, nice, system, interrupt, (spin,) idle.
    fn states() -> Option<Vec<f64>> {
        #[cfg(target_os = "freebsd")]
        let v = named(c"kern.cp_time", 5 * size_of::<libc::c_long>())?;
        #[cfg(target_os = "netbsd")]
        let v = numbered(&[libc::CTL_KERN, libc::KERN_CP_TIME], 5 * 8)?;
        #[cfg(target_os = "openbsd")]
        let v = numbered(&[libc::CTL_KERN, 40], 6 * size_of::<libc::c_long>())?;
        // `long`, but NetBSD's 64 bits everywhere.
        if cfg!(target_os = "netbsd") || size_of::<libc::c_long>() == 8 {
            Some(v.chunks_exact(8).map(|c| u64::from_ne_bytes(c.try_into().unwrap()) as f64).collect())
        } else {
            Some(v.chunks_exact(4).map(|c| u32::from_ne_bytes(c.try_into().unwrap()) as f64).collect())
        }
    }

    /// Bytes the disks moved. FreeBSD: `kern.devstat.all`, a generation, then a `struct devstat`
    /// (sys/devicestat.h) per device, whose `bytes` (none, read, written, freed) are at 64.
    #[cfg(target_os = "freebsd")]
    fn disks() -> Option<f64> {
        if size_of::<usize>() != 8 {
            return None;
        }
        let n = named(c"kern.devstat.numdevs", 4).map(|v| i32::from_ne_bytes(v.try_into().unwrap_or_default()))?;
        let v = named(c"kern.devstat.all", 64 << 10)?;
        let one = v.len().checked_sub(8)?.checked_div(usize::try_from(n).ok()?)?;
        if one < 128 {
            return None;
        }
        Some(v[8..].chunks_exact(one).filter_map(|d| Some((u64_at(d, 72)? + u64_at(d, 80)?) as f64)).sum())
    }

    /// NetBSD: `hw.iostats`, asked for with the size of a record, a `struct io_sysctl`
    /// (sys/iostat.h) per device, of which the bytes moved are at 40.
    #[cfg(target_os = "netbsd")]
    fn disks() -> Option<f64> {
        const HW_IOSTATS: libc::c_int = 9;
        const ONE: usize = 48;
        let v = numbered(&[libc::CTL_HW, HW_IOSTATS, ONE as _], 64 << 10)?;
        Some(v.chunks_exact(ONE).filter_map(|d| Some(u64_at(d, 40)? as f64)).sum())
    }

    /// OpenBSD: `hw.diskstats`, a `struct diskstats` (sys/disk.h) per disk, of which the bytes
    /// read and written are at 48 and 56.
    #[cfg(target_os = "openbsd")]
    fn disks() -> Option<f64> {
        const HW_DISKSTATS: libc::c_int = 9;
        const ONE: usize = 112;
        if size_of::<usize>() != 8 {
            return None;
        }
        let v = numbered(&[libc::CTL_HW, HW_DISKSTATS], 64 << 10)?;
        Some(v.chunks_exact(ONE).filter_map(|d| Some((u64_at(d, 48)? + u64_at(d, 56)?) as f64)).sum())
    }

    /// Not asked: only a program that ended says what it had in the system.
    pub fn child(_: u32) -> Option<(f64, f64)> {
        None
    }

    impl Source {
        pub fn new() -> Option<Source> {
            Some(Source)
        }

        pub fn now(&mut self) -> Option<Counters> {
            let s = states()?;
            let (idle, busy) = s.split_last()?;
            let mut c = Counters {
                busy: busy.iter().sum(),
                low: s.get(1).copied(),
                all: busy.iter().sum::<f64>() + idle,
                processors: super::processors(),
                disk: disks(),
                ..Counters::default()
            };
            super::own(&mut c);
            Some(c)
        }
    }
}

#[cfg(target_os = "illumos")]
mod system {
    use super::Counters;
    use std::ffi::{CStr, c_char, c_int, c_uint, c_void};

    /// kstat(3KSTAT)'s handle and records, as kstat.h and sys/kstat.h have them.
    #[repr(C)]
    struct Ctl {
        id: c_int,
        chain: *mut Kstat,
        kd: c_int,
    }
    #[repr(C)]
    struct Kstat {
        created: i64,
        next: *mut Kstat,
        id: c_int,
        module: [c_char; 31],
        reserved: u8,
        instance: c_int,
        name: [c_char; 31],
        kind: u8,
        class: [c_char; 31],
        flags: u8,
        data: *mut c_void,
        records: c_uint,
        size: usize,
    }
    const KSTAT_TYPE_IO: u8 = 3;

    #[link(name = "kstat")]
    unsafe extern "C" {
        fn kstat_open() -> *mut Ctl;
        fn kstat_close(ctl: *mut Ctl) -> c_int;
        fn kstat_chain_update(ctl: *mut Ctl) -> c_int;
        fn kstat_read(ctl: *mut Ctl, k: *mut Kstat, to: *mut c_void) -> c_int;
        fn kstat_data_lookup(k: *mut Kstat, name: *const c_char) -> *mut c_void;
    }

    /// The processor time of a program under way, from the `prusage_t` (sys/procfs.h) of
    /// /proc, where the times in the program and in the system are at 72 and 88.
    pub fn child(pid: u32) -> Option<(f64, f64)> {
        let b = std::fs::read(format!("/proc/{pid}/usage")).ok()?;
        let secs = |at: usize| {
            let n = |at: usize| Some(i64::from_ne_bytes(b.get(at..at + 8)?.try_into().ok()?) as f64);
            Some(n(at)? + n(at + 8)? / 1e9)
        };
        Some((secs(72)? + secs(88)?, 0.0))
    }

    pub struct Source(*mut Ctl);

    impl Source {
        pub fn new() -> Option<Source> {
            // SAFETY: gives a handle or null.
            let ctl = unsafe { kstat_open() };
            (!ctl.is_null()).then_some(Source(ctl))
        }

        pub fn now(&mut self) -> Option<Counters> {
            let mut c = Counters { processors: super::processors(), ..Counters::default() };
            let mut moved = 0.0;
            // SAFETY: the handle is open until `drop`; the chain's records live until the next
            // update, and a record's data until it is read again. Names end in a 0. A named value
            // (`kstat_named_t`) holds its 64 bits at 32, an I/O record (`kstat_io_t`) starts with
            // the bytes read and written.
            unsafe {
                kstat_chain_update(self.0);
                let mut k = (*self.0).chain;
                while !k.is_null() {
                    let is = |s: &[c_char; 31], w: &CStr| CStr::from_ptr(s.as_ptr()) == w;
                    if is(&(*k).module, c"cpu") && is(&(*k).name, c"sys") && kstat_read(self.0, k, std::ptr::null_mut()) != -1 {
                        let value = |name: &CStr| {
                            let v = kstat_data_lookup(k, name.as_ptr());
                            if v.is_null() { 0.0 } else { v.cast::<u8>().add(32).cast::<u64>().read_unaligned() as f64 }
                        };
                        let busy = value(c"cpu_nsec_user") + value(c"cpu_nsec_kernel");
                        c.busy += busy;
                        c.all += busy + value(c"cpu_nsec_idle");
                    } else if (*k).kind == KSTAT_TYPE_IO && is(&(*k).class, c"disk") && kstat_read(self.0, k, std::ptr::null_mut()) != -1 && !(*k).data.is_null() {
                        let v = (*k).data.cast::<u64>();
                        moved += v.read_unaligned() as f64 + v.add(1).read_unaligned() as f64;
                    }
                    k = (*k).next;
                }
            }
            c.disk = Some(moved);
            super::own(&mut c);
            (c.all > 0.0).then_some(c)
        }
    }

    impl Drop for Source {
        fn drop(&mut self) {
            // SAFETY: open until now, and not used after.
            unsafe { kstat_close(self.0) };
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::Counters;

    unsafe extern "C" {
        fn mach_host_self() -> u32;
        /// host_statistics(HOST_CPU_LOAD_INFO): the ticks in user, system, idle and nice.
        fn host_statistics(host: u32, flavor: i32, info: *mut u32, count: *mut u32) -> i32;
        /// How many nanoseconds a tick of the process times is, as a fraction.
        fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
    }

    /// The processor time of a program under way.
    pub fn child(pid: u32) -> Option<(f64, f64)> {
        let size = size_of::<libc::proc_taskinfo>() as i32;
        // SAFETY: a zeroed `proc_taskinfo` is valid, and `size` is the room it has.
        let (info, got) = unsafe {
            let mut info: libc::proc_taskinfo = std::mem::zeroed();
            let got = libc::proc_pidinfo(pid as _, libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size);
            (info, got)
        };
        let mut base = [1u32; 2];
        // SAFETY: two numbers, as `mach_timebase_info_data_t` has them.
        let ok = got == size && unsafe { mach_timebase_info(&mut base) } == 0;
        ok.then(|| ((info.pti_total_user + info.pti_total_system) as f64 * base[0] as f64 / base[1].max(1) as f64 / 1e9, 0.0))
    }

    pub struct Source {
        host: u32,
        /// The ticks as last read: 32 bits that start again from 0 within weeks.
        last: Option<[u32; 4]>,
        sum: [f64; 4],
    }

    impl Source {
        pub fn new() -> Option<Source> {
            // SAFETY: gives a port name; asked for once, as each call adds a reference.
            Some(Source { host: unsafe { mach_host_self() }, last: None, sum: [0.0; 4] })
        }

        pub fn now(&mut self) -> Option<Counters> {
            const HOST_CPU_LOAD_INFO: i32 = 3;
            let (mut ticks, mut n) = ([0u32; 4], 4u32);
            // SAFETY: `n` is the room `ticks` has.
            if unsafe { host_statistics(self.host, HOST_CPU_LOAD_INFO, ticks.as_mut_ptr(), &mut n) } != 0 {
                return None;
            }
            for (i, last) in self.last.unwrap_or(ticks).into_iter().enumerate() {
                self.sum[i] += ticks[i].wrapping_sub(last) as f64;
            }
            self.last = Some(ticks);
            let [user, system, idle, nice] = self.sum;
            let busy = user + system + nice;
            let mut c = Counters { busy, all: busy + idle, processors: super::processors(), ..Counters::default() };
            super::own(&mut c);
            Some(c)
        }
    }
}

#[cfg(windows)]
mod system {
    use super::Counters;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    /// In 100 nanoseconds.
    fn secs(t: FILETIME) -> f64 {
        (((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64) as f64 / 1e7
    }

    /// The processor time of a program under way, or ended while its handle is still open.
    pub fn child(pid: u32) -> Option<(f64, f64)> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut born, mut died, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: each time has its room, and the handle is this function's own to close.
        let ok = unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let ok = GetProcessTimes(h, &mut born, &mut died, &mut kernel, &mut user) != 0;
            CloseHandle(h);
            ok
        };
        ok.then(|| (secs(kernel) + secs(user), 0.0))
    }

    pub struct Source;

    impl Source {
        pub fn new() -> Option<Source> {
            Some(Source)
        }

        pub fn now(&mut self) -> Option<Counters> {
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut idle, mut kernel, mut user) = (zero, zero, zero);
            let (mut born, mut died, mut my_kernel, mut my_user) = (zero, zero, zero, zero);
            // SAFETY: each writes the times it is given room for; this process's own handle needs
            // no closing.
            let ok = unsafe {
                GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0
                    && GetProcessTimes(GetCurrentProcess(), &mut born, &mut died, &mut my_kernel, &mut my_user) != 0
            };
            // The kernel's time holds the idle time.
            let all = secs(kernel) + secs(user);
            ok.then(|| Counters {
                busy: all - secs(idle),
                all,
                processors: std::thread::available_parallelism().map_or(1, usize::from) as f64,
                own: secs(my_kernel) + secs(my_user),
                programs: crate::gentle::children().0,
                ..Counters::default()
            })
        }
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "illumos",
    target_os = "macos",
    windows
)))]
mod system {
    /// A system nobody asked how busy it is.
    pub struct Source;

    pub fn child(_: u32) -> Option<(f64, f64)> {
        None
    }

    impl Source {
        pub fn new() -> Option<Source> {
            None
        }

        pub fn now(&mut self) -> Option<super::Counters> {
            None
        }
    }
}

pub(crate) use system::{Source, child};

#[cfg(test)]
mod tests {
    use super::*;

    /// 32 processors, 100 ticks a second each, over ten seconds.
    fn after(busy: f64, low: f64, own: f64, own_low: f64) -> Counters {
        Counters { busy, low: Some(low), all: 32_000.0, processors: 32.0, own, own_low, ..Counters::default() }
    }

    #[test]
    fn busy_leaves_out_what_the_helper_uses() {
        let zero = after(0.0, 0.0, 0.0, 0.0);
        let zero = Counters { all: 0.0, ..zero };
        let used = |c: Counters, programs| between(&zero, &c, 10.0, programs).unwrap().processors;
        // One processor of 32 kept at work by another program.
        assert_eq!(used(after(1000.0, 0.0, 0.0, 0.0), false), 1.0);
        // The same work, the helper's own.
        assert_eq!(used(after(1000.0, 1000.0, 10.0, 10.0), false), 0.0);
        // A program it started, not ended yet, shows only as time at a low priority; its own low
        // threads are not taken off twice.
        assert_eq!(used(after(2000.0, 2000.0, 10.0, 10.0), true), 0.0);
        assert_eq!(used(after(3000.0, 2000.0, 10.0, 10.0), true), 1.0);
        // A low thread that ended takes its time along: it is not another program's.
        assert_eq!(used(after(1000.0, 1000.0, 0.0, -5.0), true), 0.0);
        // Another's low program counts while none of the helper's runs.
        assert_eq!(used(after(1000.0, 1000.0, 0.0, 0.0), false), 1.0);
        assert_eq!(between(&zero, &zero, 10.0, false), None, "a clock that stood still says nothing");
    }

    #[test]
    fn busy_disks_are_told_from_the_helpers_own() {
        let zero = Counters { disk: Some(0.0), disk_ms: Some(0.0), own_disk: Some(0.0), processors: 8.0, ..Counters::default() };
        let b = Counters { all: 8000.0, disk: Some(1e9), disk_ms: Some(9000.0), own_disk: Some(9e8), ..zero };
        let o = between(&zero, &b, 10.0, false).unwrap();
        assert_eq!((o.disk, o.disk_busy, o.own_disk), (Some(1e7), 0.0, 9e7));
        let o = between(&zero, &Counters { own_disk: Some(0.0), ..b }, 10.0, false).unwrap();
        assert_eq!((o.disk, o.disk_busy), (Some(1e8), 0.9));
        // Where only the helper's trips are counted: not told while it makes many.
        let trips = Counters { own_disk: None, own_trips: 10_000.0, ..b };
        assert_eq!(between(&zero, &trips, 10.0, false).unwrap().disk, None);
        assert_eq!(between(&zero, &Counters { own_trips: 10.0, ..trips }, 10.0, false).unwrap().disk, Some(1e8));
    }

    /// A program under way is seen working, where only that tells its time from others'.
    #[cfg(any(target_os = "illumos", target_os = "macos", windows))]
    #[test]
    fn busy_sees_a_program_under_way() {
        #[cfg(unix)]
        let mut c = std::process::Command::new("sh").args(["-c", "while :; do :; done"]).spawn().unwrap();
        #[cfg(windows)]
        let mut c = std::process::Command::new("cmd").args(["/d", "/c", "for /L %i in (1,0,2) do @rem"]).spawn().unwrap();
        let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(20));
        let seen = loop {
            let secs = child(c.id()).map(|c| c.0);
            if secs.is_some_and(|s| s > 0.05) || std::time::Instant::now() > until {
                break secs;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let _ = c.kill();
        let _ = c.wait();
        assert!(seen.is_some_and(|s| s > 0.05 && s < 1000.0), "{seen:?}");
    }

    /// The counters of this very machine: they are there where the docs say so, and grow.
    #[test]
    fn busy_asks_this_system() {
        let Some(mut s) = Source::new() else { return };
        let Some(a) = s.now() else {
            assert!(cfg!(target_os = "android"), "this system says how busy it is");
            return;
        };
        let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(20));
        let b = loop {
            // Work of its own, until the system's clock has counted some.
            std::hint::black_box((0..1_000_000u64).sum::<u64>());
            let b = s.now().unwrap();
            if b.all > a.all && b.busy > a.busy && b.own > a.own {
                break b;
            }
            assert!(std::time::Instant::now() < until, "{a:?} {b:?}");
        };
        assert!(b.processors >= 1.0 && b.busy <= b.all, "{b:?}");
        if cfg!(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "illumos")) {
            assert!(b.disk.is_some_and(|d| d > 0.0), "the disks are found: {b:?}");
        }
    }
}
