//! Disk health, for Space in both apps: the state of the file system a folder is on, read only
//! from what the system gives without root, and beside each state what to do and when, with the
//! line to copy. Coxswain never runs a scrub, a balance, a TRIM or a repair itself: they need
//! root and load the disks, so the user runs them, or has the system schedule them.
//!
//! Read: ZFS from `zpool status` and `zpool get` (FreeBSD, the other BSDs, illumos, Linux);
//! btrfs from `/sys/fs/btrfs` and `btrfs scrub status`; ext4's error count, an SSD and its TRIM
//! from `/sys` and the mount's options (Linux); free space everywhere. `facts` gathers, run when
//! Space opens and never in the background; `assess` turns what was gathered into rows.

use jiff::civil::DateTime;
use serde::Serialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::settings::human;
use crate::t;

/// How long one program may take.
const BUDGET: Duration = Duration::from_secs(4);
/// A scrub older than this is due: FreeBSD's periodic(8) scrubs every 35 days.
const SCRUB_DAYS: i64 = 35;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    /// Something to do soon: a scrub not run for a month, TRIM off.
    Due,
    /// Something is wrong: a degraded pool, errors, a nearly full disk.
    Warn,
}

/// One thing read, and what to do about it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub level: Level,
    /// What it is about: *Scrub*, *Pool zroot*.
    pub title: String,
    /// What was read: *Last on 2026-12-13, no errors*.
    pub state: String,
    /// What the step does, when it is due, how long it takes.
    pub advice: String,
    /// The line to run it now, to copy.
    pub command: Option<String>,
    /// The line that has the system run it by itself, where it can.
    pub schedule: Option<String>,
    /// What names this problem for good (a pool's state word, a scrub's errors and date), for the
    /// notice's id: a new one is a new notice. None for counts that change at every read (free
    /// bytes, a percentage): that notice is said once a mount.
    #[serde(skip)]
    pub lasting: Option<String>,
}

/// The state of the file system a folder is on.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Health {
    /// As the system names it: `zfs`, `btrfs`, `ext4`, `ufs`, `apfs`, `ntfs`.
    pub fs: String,
    pub mount: PathBuf,
    pub rows: Vec<Row>,
    /// Programs it would read more with that are not installed.
    pub missing: Vec<String>,
    /// What it could not read without root (*the disk's SMART record*).
    pub root: Vec<String>,
}

impl Health {
    pub fn worst(&self) -> Level {
        self.rows.iter().map(|r| r.level).max().unwrap_or(Level::Ok)
    }
}

/// The system, for the commands: how it gets root, how it schedules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    FreeBsd,
    NetBsd,
    OpenBsd,
    Illumos,
    Linux,
    Other,
}

impl Os {
    pub fn here() -> Os {
        if cfg!(target_os = "freebsd") {
            Os::FreeBsd
        } else if cfg!(target_os = "netbsd") {
            Os::NetBsd
        } else if cfg!(target_os = "openbsd") {
            Os::OpenBsd
        } else if cfg!(any(target_os = "illumos", target_os = "solaris")) {
            Os::Illumos
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Other
        }
    }

    fn root(self) -> &'static str {
        match self {
            Os::OpenBsd => "doas",
            Os::Illumos => "pfexec",
            _ => "sudo",
        }
    }
}

/// What a program said: its text, or why there is none.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Text(String),
    /// It ran and refused: it needs root.
    Root,
    Missing,
    /// It ran and failed otherwise, or took too long.
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Zfs {
    pub pool: String,
    pub dataset: String,
    /// The `zpool` program, for a crontab line.
    pub zpool: PathBuf,
    /// `zpool status <pool>`.
    pub status: Said,
    /// `zpool get -Hp -o property,value capacity,autotrim <pool>`.
    pub props: String,
    /// The dataset's `usedbysnapshots`, in bytes.
    pub snapshots: Option<u64>,
}

/// A btrfs file system as `/sys/fs/btrfs/<uuid>` tells it, in bytes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BtrfsSys {
    pub size: u64,
    /// Given to chunks of data, metadata and system, on the disks (copies counted).
    pub allocated: u64,
    /// Each disk's error counts (`devid 1`, [(`read_io_errs`, 3)]), only those not 0.
    pub errors: Vec<(String, Vec<(String, u64)>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Btrfs {
    pub sys: Option<BtrfsSys>,
    /// `btrfs scrub status <mount>`.
    pub scrub: Said,
    /// btrfs-progs installed `btrfs-scrub@.timer` (Arch does; Debian, Fedora and openSUSE not).
    pub timer: bool,
}

/// The disk under a Linux file system, from `/sys/class/block`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    /// The whole disk: `nvme0n1`, `sda`.
    pub name: String,
    pub ssd: bool,
    /// It takes TRIM.
    pub discard: bool,
    /// `fstrim.timer` is enabled.
    pub timer: bool,
    pub smartctl: bool,
}

/// Everything read about the file system a folder is on.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub os: Os,
    pub fs: String,
    pub mount: PathBuf,
    pub total: u64,
    pub free: u64,
    /// The file system's options (Linux): `discard` in them means it trims as it deletes.
    pub options: String,
    pub zfs: Option<Zfs>,
    pub btrfs: Option<Btrfs>,
    /// ext4's `errors_count`.
    pub ext4_errors: Option<u64>,
    pub disk: Option<Disk>,
    pub now: DateTime,
}

// ---------------------------------------------------------------- reading the texts

/// A scrub, as `zpool status` or `btrfs scrub status` says it.
#[derive(Clone, Debug, PartialEq)]
pub enum Scan {
    Never,
    Running,
    Done { at: DateTime, errors: u64 },
    /// A resilver, a scrub cancelled or stopped: no finished scrub to tell of.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pool {
    pub state: String,
    /// The `status:` paragraph, joined into one line: why the state is not ONLINE.
    pub status: String,
    /// The `errors:` line: `No known data errors`.
    pub errors: String,
    pub scan: Scan,
    /// Read, write and checksum errors counted on the pool's disks.
    pub device_errors: u64,
}

/// A date as asctime writes it, `Sun Dec 13 00:24:01 2026` (`Sun Nov  1 …` with two spaces).
pub fn parse_asctime(s: &str) -> Option<DateTime> {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    jiff::fmt::strtime::parse("%a %b %d %H:%M:%S %Y", &s).ok()?.to_datetime().ok()
}

/// `zpool status <pool>`'s text, in the C locale.
pub fn parse_zpool_status(text: &str) -> Option<Pool> {
    let mut pool = Pool { state: String::new(), status: String::new(), errors: String::new(), scan: Scan::Unknown, device_errors: 0 };
    let mut field = "";
    let mut in_config = false;
    for line in text.lines() {
        let t = line.trim();
        // `  pool: x`, ` state: ONLINE`: a field's name, right-aligned; a line that goes on
        // is indented with a tab and has no name.
        let named = t.split_once(':').filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase()) && !line.starts_with('\t'));
        if let Some((k, v)) = named {
            field = k;
            in_config = k == "config";
            let v = v.trim();
            match k {
                "state" => pool.state = v.to_string(),
                "status" => pool.status = v.to_string(),
                "errors" => pool.errors = v.to_string(),
                "scan" => pool.scan = parse_scan(v),
                _ => {}
            }
            continue;
        }
        if field == "status" && !t.is_empty() {
            pool.status = format!("{} {t}", pool.status);
        } else if in_config {
            // `NAME STATE READ WRITE CKSUM` and a row per disk; counts may be `1.2K`.
            let w: Vec<&str> = t.split_whitespace().collect();
            if w.len() >= 5 && w[0] != "NAME" {
                // The largest row's: a vdev's row may repeat its disks' counts.
                pool.device_errors = pool.device_errors.max(w[2..5].iter().map(|n| count(n)).sum::<u64>());
            }
        }
    }
    (!pool.state.is_empty()).then_some(pool)
}

/// `0`, `12`, `1.2K`, `3M` as a number.
fn count(n: &str) -> u64 {
    let (num, mul) = match n.chars().last() {
        Some('K') => (&n[..n.len() - 1], 1e3),
        Some('M') => (&n[..n.len() - 1], 1e6),
        Some('G') => (&n[..n.len() - 1], 1e9),
        _ => (n, 1.0),
    };
    num.parse::<f64>().map_or(0, |v| (v * mul) as u64)
}

/// The value of `scan:`: `scrub repaired 0B in 00:00:05 with 0 errors on Sun Dec 13 …`.
fn parse_scan(v: &str) -> Scan {
    if v.starts_with("none requested") {
        return Scan::Never;
    }
    if v.starts_with("scrub in progress") {
        return Scan::Running;
    }
    if let Some(rest) = v.strip_prefix("scrub repaired") {
        let errors = rest.split_once(" with ").and_then(|(_, e)| e.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(0);
        if let Some(at) = rest.split_once(" errors on ").and_then(|(_, d)| parse_asctime(d)) {
            return Scan::Done { at, errors };
        }
    }
    Scan::Unknown
}

/// `zpool get -Hp -o property,value …`'s value of `prop`.
fn prop<'a>(text: &'a str, prop: &str) -> Option<&'a str> {
    text.lines().filter_map(|l| l.split_once('\t')).find(|(k, _)| k.trim() == prop).map(|(_, v)| v.trim())
}

/// `btrfs scrub status <mount>`'s text, in the C locale.
pub fn parse_btrfs_scrub(text: &str) -> Scan {
    if text.contains("no stats available") {
        return Scan::Never;
    }
    let field = |name: &str| text.lines().find_map(|l| l.trim().strip_prefix(name).map(str::trim));
    match field("Status:") {
        Some("running") => return Scan::Running,
        Some("finished") => {}
        _ => return Scan::Unknown,
    }
    let Some(at) = field("Scrub started:").and_then(parse_asctime) else { return Scan::Unknown };
    let summary = field("Error summary:").unwrap_or("");
    let errors = if summary.starts_with("no errors") {
        0
    } else {
        // `csum=2 read=1`: what each kind of error counted.
        summary.split_whitespace().filter_map(|w| w.split_once('=')).filter_map(|(_, n)| n.parse::<u64>().ok()).sum()
    };
    Scan::Done { at, errors }
}

/// `/sys/fs/btrfs/<uuid>` (`dir`): its size from the disks under `devices`, what its chunks
/// take from `allocation`, and each disk's error counts from `devinfo/<id>/error_stats`.
pub fn read_btrfs_sys(dir: &Path) -> Option<BtrfsSys> {
    let num = |p: PathBuf| std::fs::read_to_string(p).ok().and_then(|s| s.trim().parse::<u64>().ok());
    let mut b = BtrfsSys::default();
    for e in std::fs::read_dir(dir.join("devices")).ok()?.flatten() {
        // In 512-byte sectors, as every block device's `size`.
        b.size += num(e.path().join("size")).unwrap_or(0) * 512;
    }
    for kind in ["data", "metadata", "system"] {
        b.allocated += num(dir.join("allocation").join(kind).join("disk_total")).unwrap_or(0);
    }
    let mut ids: Vec<String> = std::fs::read_dir(dir.join("devinfo")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    ids.sort();
    for id in ids {
        let text = std::fs::read_to_string(dir.join("devinfo").join(&id).join("error_stats")).unwrap_or_default();
        let bad: Vec<(String, u64)> = text
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter_map(|(k, v)| Some((k.to_string(), v.trim().parse::<u64>().ok()?)))
            .filter(|(_, n)| *n > 0)
            .collect();
        if !bad.is_empty() {
            b.errors.push((format!("devid {id}"), bad));
        }
    }
    (b.size > 0).then_some(b)
}

/// The `/sys/fs/btrfs/<uuid>` one of whose disks is `dev` (`nvme0n1p2`, `dm-0`), under `sys`.
pub fn btrfs_dir(sys: &Path, dev: &str) -> Option<PathBuf> {
    std::fs::read_dir(sys.join("fs/btrfs")).ok()?.flatten().map(|e| e.path()).find(|p| p.join("devices").join(dev).exists())
}

/// The disk under the block device `dev` (`nvme0n1p2`, `dm-0`), from `<sys>/class/block`: a
/// partition's disk, an encrypted or LVM volume's first disk under it. `etc` for the timer.
pub fn read_disk(sys: &Path, etc: &Path, dev: &str) -> Option<Disk> {
    let block = sys.join("class/block");
    // A volume that passes no TRIM down (LUKS without allow-discards) says 0 itself.
    let passes = std::fs::read_to_string(block.join(dev).join("queue/discard_max_bytes")).map_or(true, |n| n.trim() != "0");
    let mut name = dev.to_string();
    for _ in 0..4 {
        let at = block.join(&name);
        if at.join("partition").exists() {
            name = std::fs::canonicalize(&at).ok()?.parent()?.file_name()?.to_string_lossy().into_owned();
        } else if let Some(under) = std::fs::read_dir(at.join("slaves")).ok().and_then(|mut d| d.next()).and_then(|e| e.ok()) {
            name = under.file_name().to_string_lossy().into_owned();
        } else {
            break;
        }
    }
    let queue = block.join(&name).join("queue");
    let read = |f: &str| std::fs::read_to_string(queue.join(f)).ok().map(|s| s.trim().to_string());
    let rotational = read("rotational")?;
    Some(Disk {
        ssd: rotational == "0",
        discard: passes && read("discard_max_bytes").is_some_and(|n| n != "0"),
        timer: etc.join("systemd/system/timers.target.wants/fstrim.timer").exists(),
        smartctl: false,
        name,
    })
}

// ---------------------------------------------------------------- what it means

fn row(level: Level, title: String, state: String, advice: String) -> Row {
    Row { level, title, state, advice, command: None, schedule: None, lasting: None }
}

/// `dt` as a local date, in the language's digits.
fn shown(dt: DateTime) -> String {
    crate::clock::from_local(dt).map(|secs| crate::i18n::date(secs.max(0) as u64)).unwrap_or_else(|| dt.date().to_string())
}

/// `s` as one word for a POSIX shell: as it is when it holds only safe characters, else in single
/// quotes (a `'` in it as `'\''`). Every value the system gives (a pool, a path, a device) goes
/// through this before it is put in a line the user runs, with root. `None` when it holds a
/// control character (C0, DEL, C1): a pasted newline or ^C would cut the line, so none is offered.
fn sh(s: &str) -> Option<String> {
    if s.chars().any(char::is_control) {
        None
    } else if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./+,:@=".contains(c)) {
        Some(s.to_string())
    } else {
        Some(format!("'{}'", s.replace('\'', "'\\''")))
    }
}

/// A path as a shell word, or `None` when it is not UTF-8 or holds a control character: a line
/// naming another path would be wrong, so none is offered.
fn word(p: &Path) -> Option<String> {
    p.to_str().and_then(sh)
}

/// Where a system keeps `zpool` itself: the only places root's crontab may name it from.
const SYSTEM_BIN: &[&str] = &["/sbin", "/usr/sbin", "/usr/local/sbin", "/usr/local/zfs/bin"];

/// systemd's escaping of a unit instance (`systemd-escape`, with `path` `-p`), byte by byte:
/// `[A-Za-z0-9:_.]` kept (a leading `.` escaped), `/` as `-` in a path, every other byte `\xNN`.
/// A path loses its outer and doubled slashes first; `/` is `-`. `/mnt/data` is `mnt-data`.
fn systemd_escape(bytes: &[u8], path: bool) -> String {
    let joined: Vec<&[u8]>;
    let bytes: Vec<u8> = if path {
        joined = bytes.split(|&b| b == b'/').filter(|p| !p.is_empty()).collect();
        if joined.is_empty() {
            return "-".into();
        }
        joined.join(&b'/')
    } else {
        bytes.to_vec()
    };
    let mut out = String::new();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'/' if path => out.push('-'),
            b'.' if i == 0 => out.push_str("\\x2e"),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b':' | b'_' | b'.' => out.push(b as char),
            _ => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out
}

/// A unit instance systemd keeps as it is: `[A-Za-z0-9:_.]`, not starting with `.`.
fn plain(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || ":_.".contains(c))
}

/// The unit name `btrfs-scrub@<the mount, escaped>.timer`, as a shell word.
fn unit_path(prefix: &str, mount: &Path) -> Option<String> {
    sh(&format!("{prefix}@{}.timer", systemd_escape(mount.as_os_str().as_encoded_bytes(), true)))
}

fn scrub_row(f: &Facts, scan: &Scan, advice: String) -> Row {
    let (level, state) = match scan {
        Scan::Never => (Level::Due, t!("health.scrub_never")),
        Scan::Running => (Level::Ok, t!("health.scrub_running")),
        Scan::Unknown => (Level::Due, t!("health.scrub_unknown")),
        Scan::Done { at, errors } if *errors > 0 => (Level::Warn, t!("health.scrub_errors", "date" => shown(*at), "n" => errors)),
        Scan::Done { at, .. } => {
            let days = at.date().until(f.now.date()).map_or(0, |s| s.get_days() as i64);
            (if days > SCRUB_DAYS { Level::Due } else { Level::Ok }, t!("health.scrub_clean", "date" => shown(*at)))
        }
    };
    let lasting = matches!(scan, Scan::Done { errors, .. } if *errors > 0).then(|| state.clone());
    Row { lasting, ..row(level, t!("health.scrub"), state, advice) }
}

/// The rows for what was read.
pub fn assess(f: &Facts) -> Health {
    let mut h = Health { fs: f.fs.clone(), mount: f.mount.clone(), ..Health::default() };
    let sudo = f.os.root();
    // `None` when the mount point is not UTF-8: no line names it then.
    let mount = word(&f.mount);
    let pc = |used: u64, of: u64| if of == 0 { 0 } else { used.saturating_mul(100) / of };
    if let Some(z) = &f.zfs {
        // `None` (no line naming it) when it holds a control character.
        let pool = sh(&z.pool);
        let on_pool = |line: &str| pool.as_ref().map(|p| format!("{line} -- {p}"));
        let status = match &z.status {
            Said::Text(t) => parse_zpool_status(t),
            Said::Missing => {
                h.missing.push("zpool".into());
                None
            }
            _ => None,
        };
        let title = t!("health.pool", "pool" => z.pool);
        let mut r = match &status {
            None => row(Level::Due, title, t!("health.pool_unknown"), t!("health.pool_advice")),
            Some(p) if p.state == "ONLINE" && p.errors.starts_with("No known data errors") && p.device_errors == 0 => row(Level::Ok, title, t!("health.pool_ok", "state" => p.state), t!("health.pool_advice")),
            Some(p) => {
                let mut state = if p.status.is_empty() { p.state.clone() } else { format!("{}: {}", p.state, p.status) };
                if p.device_errors > 0 {
                    state = format!("{state} {}", t!("health.pool_device_errors", "n" => p.device_errors));
                }
                if !p.errors.is_empty() && !p.errors.starts_with("No known data errors") {
                    state = format!("{state} {}", p.errors);
                }
                // Its state word only: the counts in the text may change from read to read.
                Row { lasting: Some(p.state.clone()), ..row(Level::Warn, title, state, t!("health.pool_advice")) }
            }
        };
        r.command = on_pool("zpool status -v");
        h.rows.push(r);
        if let Some(p) = &status {
            let mut r = scrub_row(f, &p.scan, t!("health.scrub_advice_zfs"));
            r.command = on_pool(&format!("{sudo} zpool scrub"));
            r.schedule = match f.os {
                Os::FreeBsd => Some(format!("{sudo} sysrc -f /etc/periodic.conf daily_scrub_zfs_enable=YES")),
                // A name systemd would escape (`-`, a space) reaches `zpool scrub` escaped through
                // the unit's `%i`: none offered for it.
                Os::Linux if plain(&z.pool) => Some(format!("{sudo} systemctl enable --now zfs-scrub-monthly@{}.timer", z.pool)),
                Os::Linux => None,
                // Root's crontab (`crontab -e`): the first of the month at three at night. Cron
                // runs it as root, so `zpool` only from the system's own folders (one found on the
                // user's PATH is the user's), and nothing with `%`, which cron reads as a newline.
                _ if pool.as_deref().is_some_and(|p| p.contains('%')) => None,
                _ => {
                    let system = z.zpool.parent().and_then(Path::to_str).is_some_and(|d| SYSTEM_BIN.contains(&d)) && z.zpool.file_name().is_some_and(|n| n == "zpool");
                    let zpool = word(&z.zpool).filter(|w| system && !w.contains('%')).unwrap_or_else(|| "zpool".into());
                    on_pool(&format!("0 3 1 * * {zpool} scrub"))
                }
            };
            h.rows.push(r);
        }
        if let Some(cap) = prop(&z.props, "capacity").and_then(|c| c.parse::<u64>().ok()) {
            let full = cap >= 80;
            let state = if full { t!("health.capacity_full", "pc" => cap) } else { t!("health.capacity_state", "pc" => cap) };
            h.rows.push(row(if full { Level::Warn } else { Level::Ok }, t!("health.capacity"), state, t!("health.free_advice")));
        }
        if let Some(bytes) = z.snapshots.filter(|b| *b > 0) {
            let mut r = row(Level::Ok, t!("health.snapshots"), t!("health.snapshots_state", "size" => human(bytes), "dataset" => z.dataset), t!("health.snapshots_advice"));
            r.command = sh(&z.dataset).map(|d| format!("zfs list -t snapshot -o name,used -s used -r -- {d}"));
            h.rows.push(r);
        }
        if let Some(on) = prop(&z.props, "autotrim") {
            let on = on == "on";
            let mut r = row(Level::Ok, t!("health.trim"), if on { t!("health.autotrim_on") } else { t!("health.autotrim_off") }, t!("health.trim_advice"));
            if !on {
                r.command = on_pool(&format!("{sudo} zpool trim"));
                r.schedule = on_pool(&format!("{sudo} zpool set autotrim=on"));
            }
            h.rows.push(r);
        }
    } else if f.total > 0 {
        let p = pc(f.free, f.total);
        let low = f.free.saturating_mul(10) < f.total;
        let (free, size) = (human(f.free), human(f.total));
        let state = if low { t!("health.free_low", "free" => free, "size" => size, "pc" => p) } else { t!("health.free_state", "free" => free, "size" => size, "pc" => p) };
        h.rows.push(row(if low { Level::Warn } else { Level::Ok }, t!("health.free"), state, t!("health.free_advice")));
    }
    if let Some(b) = &f.btrfs {
        if let Some(s) = &b.sys {
            let (r, mut e) = (s.size.saturating_sub(s.allocated), None);
            // Room for a few more chunks (1 GB each): 5 GB, or a twentieth of a small disk.
            let low = r < (5u64 << 30).min(s.size / 20);
            let (free, size) = (human(r), human(s.size));
            let state = if low { t!("health.unallocated_low", "free" => free, "size" => size) } else { t!("health.unallocated_state", "free" => free, "size" => size) };
            let mut u = row(if low { Level::Warn } else { Level::Ok }, t!("health.unallocated"), state, t!("health.balance_advice"));
            if low {
                u.command = mount.as_ref().map(|m| format!("{sudo} btrfs balance start -dusage=50 -- {m}"));
            }
            h.rows.push(u);
            if !s.errors.is_empty() {
                let said: Vec<String> = s.errors.iter().map(|(d, c)| t!("health.device_errors_some", "device" => d, "counts" => c.iter().map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", "))).collect();
                e = Some(row(Level::Warn, t!("health.device_errors"), said.join("; "), t!("health.device_errors_advice")));
            }
            let mut e = e.unwrap_or_else(|| row(Level::Ok, t!("health.device_errors"), t!("health.device_errors_none"), t!("health.device_errors_advice")));
            e.command = mount.as_ref().map(|m| format!("{sudo} btrfs device stats -- {m}"));
            h.rows.push(e);
        }
        let mut r = match &b.scrub {
            Said::Text(t) => scrub_row(f, &parse_btrfs_scrub(t), t!("health.scrub_advice_btrfs")),
            Said::Root => {
                h.root.push(t!("health.what_scrub"));
                row(Level::Due, t!("health.scrub"), t!("health.scrub_root"), t!("health.scrub_advice_btrfs"))
            }
            Said::Missing => {
                h.missing.push("btrfs".into());
                row(Level::Due, t!("health.scrub"), t!("health.scrub_missing", "program" => "btrfs"), t!("health.scrub_advice_btrfs"))
            }
            Said::Failed => row(Level::Due, t!("health.scrub"), t!("health.scrub_unknown"), t!("health.scrub_advice_btrfs")),
        };
        r.command = mount.as_ref().map(|m| format!("{sudo} btrfs scrub start -- {m}"));
        if f.os == Os::Linux && b.timer {
            r.schedule = unit_path("btrfs-scrub", &f.mount).map(|u| format!("{sudo} systemctl enable --now {u}"));
        }
        h.rows.push(r);
    }
    if let Some(n) = f.ext4_errors.filter(|n| *n > 0) {
        h.rows.push(row(Level::Warn, t!("health.fs_errors"), t!("health.fs_errors_some", "n" => n), t!("health.fs_errors_advice")));
    }
    if let Some(d) = &f.disk {
        // ZFS trims by its pool's autotrim, above; fstrim does not reach it.
        if d.ssd && d.discard && f.zfs.is_none() {
            let by_mount = f.options.split(',').any(|o| o == "discard" || o.starts_with("discard="));
            let (level, state) = match (by_mount, d.timer) {
                (true, _) => (Level::Ok, t!("health.trim_mount")),
                (_, true) => (Level::Ok, t!("health.trim_timer")),
                _ => (Level::Due, t!("health.trim_off")),
            };
            let mut r = row(level, t!("health.trim"), state, t!("health.trim_advice"));
            if level == Level::Due {
                r.command = mount.as_ref().map(|m| format!("{sudo} fstrim -v -- {m}"));
                r.schedule = Some(format!("{sudo} systemctl enable --now fstrim.timer"));
            }
            h.rows.push(r);
        }
        if d.smartctl {
            h.root.push(t!("health.what_smart"));
            let mut r = row(Level::Ok, t!("health.smart"), t!("health.smart_root"), t!("health.smart_advice"));
            r.command = sh(&format!("/dev/{}", d.name)).map(|dev| format!("{sudo} smartctl -H -A {dev}"));
            h.rows.push(r);
        } else {
            h.missing.push("smartctl".into());
        }
    }
    h
}

// ---------------------------------------------------------------- gathering

/// What `program` says to `args`, in the C locale.
fn run<A: AsRef<OsStr>>(program: Option<PathBuf>, args: &[A]) -> Said {
    let Some(program) = program else { return Said::Missing };
    let mut c = crate::tools::command(program);
    c.args(args).env("LC_ALL", "C");
    match crate::tools::capture(c, BUDGET, 1 << 20) {
        Ok(o) if o.status.success() => Said::Text(String::from_utf8_lossy(&o.stdout).into_owned()),
        Ok(o) if needs_root(&String::from_utf8_lossy(&o.stderr)) => Said::Root,
        _ => Said::Failed,
    }
}

/// Whether a program's complaint says it was refused for want of rights (EPERM, EACCES): only
/// those words, so a pool or path named "root" in another error is not taken for one.
fn needs_root(stderr: &str) -> bool {
    let why = stderr.to_lowercase();
    ["permission denied", "operation not permitted", "eperm", "eacces"].iter().any(|w| why.contains(w))
}

/// How long a read may take: at worst four programs (`zpool get` twice, `zfs get`, `zpool
/// status`) of `BUDGET` each, 16 seconds, and the kernel's answer for the folder (a dead network
/// mount can hang it) and the reads of `/sys`. Past it the disk's state is "not known", and a
/// program or a mount that cannot be stopped keeps only its own thread.
const READ_WAIT: Duration = Duration::from_secs(20);

/// Everything there is to read about the file system `d` with its mount `options`: runs
/// `zpool` and `btrfs` (reading only), reads `/sys`. Not on the UI's thread.
fn facts(d: crate::machine::Drive, options: String) -> Facts {
    let fs = d.fstype.to_lowercase();
    let mut f = Facts {
        os: Os::here(),
        fs: fs.clone(),
        mount: d.mount.clone(),
        total: d.total,
        free: d.free,
        options,
        zfs: None,
        btrfs: None,
        ext4_errors: None,
        disk: None,
        now: jiff::ZonedDateTime::now().datetime(),
    };
    if fs == "zfs" {
        let dataset = d.device.clone();
        let pool = dataset.split('/').next().unwrap_or_default().to_string();
        let zpool = crate::zfs::program("zpool");
        // One at a time: an older ZFS without `autotrim` (NetBSD's) refuses the pair whole.
        let props: String = ["capacity", "autotrim"]
            .iter()
            .filter_map(|p| match run(zpool.clone(), &["get", "-Hp", "-o", "property,value", "--", p, &pool]) {
                Said::Text(t) => Some(t),
                _ => None,
            })
            .collect();
        let snapshots = match run(crate::zfs::program("zfs"), &["get", "-Hp", "-o", "value", "--", "usedbysnapshots", &dataset]) {
            Said::Text(t) => t.trim().parse().ok(),
            _ => None,
        };
        let status = run(zpool.clone(), &["status", "--", &pool]);
        f.zfs = Some(Zfs { zpool: zpool.unwrap_or_else(|| "zpool".into()), pool, dataset, status, props, snapshots });
    }
    #[cfg(target_os = "linux")]
    {
        let (sys, etc) = (Path::new("/sys"), Path::new("/etc"));
        // `/dev/mapper/root` is a link to `/dev/dm-0`: /sys knows the latter.
        let dev = d.device.starts_with("/dev/").then(|| std::fs::canonicalize(&d.device).ok()).flatten().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        if let Some(dev) = &dev {
            if fs == "btrfs" {
                let sys = btrfs_dir(sys, dev).and_then(|p| read_btrfs_sys(&p));
                let program = crate::tools::which("btrfs").or_else(|| ["/usr/bin/btrfs", "/usr/sbin/btrfs", "/sbin/btrfs"].iter().map(PathBuf::from).find(|p| p.is_file()));
                let timer = ["/usr/lib/systemd/system/btrfs-scrub@.timer", "/lib/systemd/system/btrfs-scrub@.timer"].iter().any(|p| Path::new(p).exists());
                f.btrfs = Some(Btrfs { sys, scrub: run(program, &[OsStr::new("scrub"), OsStr::new("status"), OsStr::new("--"), d.mount.as_os_str()]), timer });
            }
            if fs == "ext4" {
                f.ext4_errors = std::fs::read_to_string(sys.join("fs/ext4").join(dev).join("errors_count")).ok().and_then(|s| s.trim().parse().ok());
            }
            f.disk = read_disk(sys, etc, dev).map(|mut k| {
                k.smartctl = crate::tools::which("smartctl").is_some() || ["/usr/sbin/smartctl", "/sbin/smartctl"].iter().any(|p| Path::new(p).is_file());
                k
            });
        }
    }
    f
}

/// What a read found worth a notice, kept for `notices` until the app asks.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// (id, *Scrub: Last on …, with errors: 2*, the mount point) of each row that needs attention.
    pub problems: Vec<(String, String, PathBuf)>,
    pub missing: Vec<String>,
    pub root: Vec<String>,
}

static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// What the last read found, for `notices`.
pub fn found() -> Found {
    FOUND.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// A read under way, and its result once it is there.
type Slot = Arc<(Mutex<Option<Option<Health>>>, Condvar)>;

/// The reads under way, by folder.
static RUNNING: Mutex<Vec<(PathBuf, Slot)>> = Mutex::new(Vec::new());

/// `work` for `key` on a thread of its own: its result when it ends within `wait`, else `None`.
/// While one runs for `key`, the next caller waits for that one's result instead of starting
/// another: Ctrl+R during a slow read gets that read, and threads do not stack up behind a
/// program or mount that cannot be stopped.
fn shared(key: &Path, wait: Duration, work: impl FnOnce() -> Option<Health> + Send + 'static) -> Option<Option<Health>> {
    let slot = {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        match running.iter().find(|(k, _)| k == key) {
            Some((_, slot)) => slot.clone(),
            None => {
                let slot = Slot::default();
                running.push((key.to_path_buf(), slot.clone()));
                let (done, key) = (slot.clone(), key.to_path_buf());
                std::thread::spawn(move || {
                    // Gone from the list however the work ends, a panic too.
                    struct Leave(PathBuf);
                    impl Drop for Leave {
                        fn drop(&mut self) {
                            RUNNING.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _)| *k != self.0);
                        }
                    }
                    let _leave = Leave(key);
                    let h = work();
                    *done.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
                    done.1.notify_all();
                });
                slot
            }
        }
    };
    let (result, ready) = &*slot;
    let got = result.lock().unwrap_or_else(|e| e.into_inner());
    let (got, _) = ready.wait_timeout_while(got, wait, |r| r.is_none()).unwrap_or_else(|e| e.into_inner());
    got.clone()
}

/// What is shown when the disk did not answer in time.
fn not_known(mount: PathBuf) -> Health {
    Health { fs: "?".into(), mount, rows: vec![row(Level::Due, t!("health.title"), t!("health.unknown"), String::new())], ..Health::default() }
}

/// The disk health of the file system `dir` is on, as the kernel names it (a tmpfs or network
/// mount itself, not the disk under it), read now (see `facts`), and kept for the notices.
/// `None` when no file system holds it; "not known" when it does not answer in `READ_WAIT`.
pub fn read(dir: &Path) -> Option<Health> {
    let d = dir.to_path_buf();
    let work = move || crate::machine::drive_holding(&d).map(|(drive, options)| assess(&facts(drive, options)));
    let Some(h) = shared(dir, READ_WAIT, work) else {
        return Some(not_known(dir.to_path_buf()));
    };
    let h = h?;
    let problems = h.rows.iter().filter(|r| r.level == Level::Warn).map(|r| {
        let id = format!("disk-health:{}:{}:{}", h.mount.display(), r.title, r.lasting.as_deref().unwrap_or(""));
        (id, format!("{}: {}", r.title, r.state), h.mount.clone())
    });
    // Kept for every disk read this run, so a healthy second one does not hide the first's.
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    let f = found.get_or_insert_default();
    f.problems.retain(|(_, _, m)| *m != h.mount);
    f.problems.extend(problems);
    for (all, new) in [(&mut f.missing, &h.missing), (&mut f.root, &h.root)] {
        for x in new {
            if !all.contains(x) {
                all.push(x.clone());
            }
        }
    }
    drop(found);
    Some(h)
}

#[cfg(test)]
mod tests;
