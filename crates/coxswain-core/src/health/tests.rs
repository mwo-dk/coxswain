//! Disk health against recorded outputs of `zpool` and `btrfs` and a made-up `/sys`: never this
//! machine's own disks, and no program is run.

use super::*;

fn fx(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/health/fixtures").join(name)).unwrap()
}

fn at(s: &str) -> DateTime {
    s.parse().unwrap()
}

fn facts(os: Os, fs: &str, mount: &str) -> Facts {
    Facts {
        os,
        fs: fs.into(),
        mount: mount.into(),
        total: 500 << 30,
        free: 200 << 30,
        options: String::new(),
        zfs: None,
        btrfs: None,
        ext4_errors: None,
        disk: None,
        now: at("2026-12-20T12:00:00"),
    }
}

fn zfs(pool: &str, status: &str, props: &str) -> Zfs {
    Zfs { pool: pool.into(), dataset: format!("{pool}/home"), zpool: "/sbin/zpool".into(), status: Said::Text(status.into()), props: props.into(), snapshots: Some(3 << 30) }
}

fn titled<'a>(h: &'a Health, title: &str) -> &'a Row {
    h.rows.iter().find(|r| r.title == title).unwrap_or_else(|| panic!("no {title} in {h:#?}"))
}

#[test]
fn reads_asctime_with_one_or_two_digit_days() {
    assert_eq!(parse_asctime("Sun Dec 13 03:01:22 2026"), Some(at("2026-12-13T03:01:22")));
    assert_eq!(parse_asctime("Sun Nov  1 03:00:00 2026"), Some(at("2026-11-01T03:00:00")));
    assert_eq!(parse_asctime("yesterday"), None);
}

#[test]
fn reads_zpool_status_from_each_system() {
    let p = parse_zpool_status(&fx("zpool-freebsd-online.txt")).unwrap();
    assert_eq!((p.state.as_str(), p.device_errors, p.status.as_str()), ("ONLINE", 0, ""));
    assert_eq!(p.scan, Scan::Done { at: at("2026-12-13T03:01:22"), errors: 0 });
    assert_eq!(p.errors, "No known data errors");

    let p = parse_zpool_status(&fx("zpool-linux-degraded.txt")).unwrap();
    assert_eq!(p.state, "DEGRADED");
    assert!(p.status.starts_with("One or more devices could not be used") && p.status.ends_with("degraded state."), "{}", p.status);
    assert_eq!(p.scan, Scan::Done { at: at("2026-11-01T03:00:00"), errors: 0 });

    // illumos writes the scrub's time as 0h3m; a disk counts checksum errors.
    let p = parse_zpool_status(&fx("zpool-illumos-errors.txt")).unwrap();
    assert_eq!(p.scan, Scan::Done { at: at("2026-12-05T02:10:09"), errors: 2 });
    assert_eq!(p.device_errors, 3);

    assert_eq!(parse_zpool_status(&fx("zpool-never.txt")).unwrap().scan, Scan::Never);
    assert_eq!(parse_zpool_status("cannot open 'x': no such pool"), None);
    assert_eq!(count("1.2K"), 1200);
}

#[test]
fn freebsd_zfs_healthy_pool_with_its_scrub_schedule() {
    let mut f = facts(Os::FreeBsd, "zfs", "/home");
    f.zfs = Some(zfs("zroot", &fx("zpool-freebsd-online.txt"), "capacity\t45\nautotrim\ton\n"));
    let h = assess(&f);
    assert_eq!(h.worst(), Level::Ok, "{h:#?}");
    let scrub = titled(&h, &t!("health.scrub"));
    assert_eq!(scrub.command.as_deref(), Some("sudo zpool scrub -- zroot"));
    assert_eq!(scrub.schedule.as_deref(), Some("sudo sysrc -f /etc/periodic.conf daily_scrub_zfs_enable=YES"));
    assert_eq!(titled(&h, &t!("health.pool", "pool" => "zroot")).command.as_deref(), Some("zpool status -v -- zroot"));
    // Snapshots: the space they hold, and how to list them.
    assert!(titled(&h, &t!("health.snapshots")).command.as_deref().unwrap().ends_with("-r -- zroot/home"));
    // Free space is the pool's, not statvfs's.
    assert!(h.rows.iter().all(|r| r.title != t!("health.free")));
}

#[test]
fn a_degraded_pool_a_full_pool_and_an_old_scrub_need_attention() {
    let mut f = facts(Os::Linux, "zfs", "/tank");
    f.zfs = Some(zfs("tank", &fx("zpool-linux-degraded.txt"), &fx("zpool-get.txt")));
    let h = assess(&f);
    let pool = titled(&h, &t!("health.pool", "pool" => "tank"));
    assert_eq!(pool.level, Level::Warn);
    assert!(pool.state.starts_with("DEGRADED: One or more devices"), "{}", pool.state);
    let scrub = titled(&h, &t!("health.scrub"));
    assert_eq!(scrub.level, Level::Due, "49 days since the last");
    assert_eq!(scrub.schedule.as_deref(), Some("sudo systemctl enable --now zfs-scrub-monthly@tank.timer"));
    assert_eq!(titled(&h, &t!("health.capacity")).level, Level::Warn, "86 %");
    let trim = titled(&h, &t!("health.trim"));
    assert_eq!(trim.schedule.as_deref(), Some("sudo zpool set autotrim=on -- tank"));
}

#[test]
fn illumos_scrub_errors_and_a_crontab_line_with_pfexec() {
    let mut f = facts(Os::Illumos, "zfs", "/export/home");
    f.zfs = Some(Zfs { zpool: "/usr/sbin/zpool".into(), ..zfs("rpool", &fx("zpool-illumos-errors.txt"), "") });
    let h = assess(&f);
    let scrub = titled(&h, &t!("health.scrub"));
    assert_eq!(scrub.level, Level::Warn);
    assert_eq!(scrub.command.as_deref(), Some("pfexec zpool scrub -- rpool"));
    assert_eq!(scrub.schedule.as_deref(), Some("0 3 1 * * /usr/sbin/zpool scrub -- rpool"));
    assert_eq!(titled(&h, &t!("health.pool", "pool" => "rpool")).level, Level::Warn, "3 checksum errors");
}

#[test]
fn never_scrubbed_is_due_and_no_zpool_is_said() {
    let mut f = facts(Os::NetBsd, "zfs", "/data");
    f.zfs = Some(zfs("data", &fx("zpool-never.txt"), ""));
    assert_eq!(titled(&assess(&f), &t!("health.scrub")).level, Level::Due);
    f.zfs = Some(Zfs { status: Said::Missing, ..zfs("data", "", "") });
    let h = assess(&f);
    assert_eq!(h.missing, ["zpool"]);
    assert_eq!(titled(&h, &t!("health.pool", "pool" => "data")).level, Level::Due);
}

#[test]
fn reads_btrfs_scrub_status() {
    assert_eq!(parse_btrfs_scrub(&fx("btrfs-scrub-clean.txt")), Scan::Done { at: at("2026-12-13T00:00:01"), errors: 0 });
    assert_eq!(parse_btrfs_scrub(&fx("btrfs-scrub-errors.txt")), Scan::Done { at: at("2026-12-01T00:00:01"), errors: 3 });
    assert_eq!(parse_btrfs_scrub(&fx("btrfs-scrub-never.txt")), Scan::Never);
    assert_eq!(parse_btrfs_scrub("UUID: x\nStatus: running\n"), Scan::Running);
}

/// A made-up /sys: one btrfs on an NVMe partition, and the disk's queue.
fn sys(dir: &Path, unallocated_gb: u64, read_errs: u64) {
    let w = |p: &str, s: String| {
        let p = dir.join(p);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    let fsd = "fs/btrfs/6c1f9a4e";
    // 500 GB, in sectors.
    w(&format!("{fsd}/devices/nvme0n1p2/size"), format!("{}\n", (500u64 << 30) / 512));
    w(&format!("{fsd}/allocation/data/disk_total"), format!("{}\n", (490 - unallocated_gb) << 30));
    w(&format!("{fsd}/allocation/metadata/disk_total"), format!("{}\n", 8u64 << 30));
    w(&format!("{fsd}/allocation/system/disk_total"), format!("{}\n", 2u64 << 30));
    w(&format!("{fsd}/devinfo/1/error_stats"), format!("write_io_errs 0\nread_io_errs {read_errs}\nflush_io_errs 0\ncorruption_errs 0\ngeneration_errs 0\n"));
    w("devices/pci0/nvme/nvme0n1/queue/rotational", "0\n".into());
    w("devices/pci0/nvme/nvme0n1/queue/discard_max_bytes", "2199023255040\n".into());
    w("devices/pci0/nvme/nvme0n1/nvme0n1p2/partition", "2\n".into());
    std::fs::create_dir_all(dir.join("class/block")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.join("devices/pci0/nvme/nvme0n1/nvme0n1p2"), dir.join("class/block/nvme0n1p2")).unwrap();
        std::os::unix::fs::symlink(dir.join("devices/pci0/nvme/nvme0n1"), dir.join("class/block/nvme0n1")).unwrap();
    }
}

#[test]
fn btrfs_on_linux_from_sys_and_scrub_status() {
    let d = std::env::temp_dir().join(format!("coxswain-health-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let (sysd, etc) = (d.join("sys"), d.join("etc"));
    sys(&sysd, 2, 3);
    let fsd = btrfs_dir(&sysd, "nvme0n1p2").unwrap();
    let b = read_btrfs_sys(&fsd).unwrap();
    assert_eq!((b.size, b.allocated), (500 << 30, 498 << 30));
    assert_eq!(b.errors, [("devid 1".to_string(), vec![("read_io_errs".to_string(), 3)])]);

    let mut f = facts(Os::Linux, "btrfs", "/");
    f.btrfs = Some(Btrfs { sys: Some(b), scrub: Said::Text(fx("btrfs-scrub-clean.txt")), timer: true });
    #[cfg(unix)]
    {
        let disk = read_disk(&sysd, &etc, "nvme0n1p2").unwrap();
        assert_eq!((disk.name.as_str(), disk.ssd, disk.discard, disk.timer), ("nvme0n1", true, true, false));
        f.disk = Some(disk);
    }
    let h = assess(&f);
    let u = titled(&h, &t!("health.unallocated"));
    assert_eq!(u.level, Level::Warn, "2 GB left of 500");
    assert_eq!(u.command.as_deref(), Some("sudo btrfs balance start -dusage=50 -- /"));
    assert_eq!(titled(&h, &t!("health.device_errors")).level, Level::Warn);
    let scrub = titled(&h, &t!("health.scrub"));
    assert_eq!((scrub.level, scrub.command.as_deref()), (Level::Ok, Some("sudo btrfs scrub start -- /")));
    assert_eq!(scrub.schedule.as_deref(), Some("sudo systemctl enable --now btrfs-scrub@-.timer"));
    #[cfg(unix)]
    {
        // No discard option, no timer: TRIM is off, with fstrim and its timer to copy.
        let trim = titled(&h, &t!("health.trim"));
        assert_eq!((trim.level, trim.schedule.as_deref()), (Level::Due, Some("sudo systemctl enable --now fstrim.timer")));
        assert_eq!(h.missing, ["smartctl"]);
        f.options = "rw,relatime,ssd,discard=async,space_cache=v2".into();
        assert_eq!(titled(&assess(&f), &t!("health.trim")).level, Level::Ok);
    }
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn btrfs_with_room_and_a_scrub_that_needs_root() {
    let mut f = facts(Os::Linux, "btrfs", "/home");
    f.btrfs = Some(Btrfs { sys: Some(BtrfsSys { size: 500 << 30, allocated: 300 << 30, errors: vec![] }), scrub: Said::Root, timer: true });
    let h = assess(&f);
    assert_eq!(titled(&h, &t!("health.unallocated")).level, Level::Ok);
    assert_eq!(titled(&h, &t!("health.unallocated")).command, None);
    assert_eq!(titled(&h, &t!("health.device_errors")).level, Level::Ok);
    assert_eq!(titled(&h, &t!("health.scrub")).schedule.as_deref(), Some("sudo systemctl enable --now btrfs-scrub@home.timer"));
    assert_eq!(h.root, [t!("health.what_scrub")]);
    f.btrfs = Some(Btrfs { sys: None, scrub: Said::Text(fx("btrfs-scrub-errors.txt")), timer: false });
    assert_eq!(titled(&assess(&f), &t!("health.scrub")).level, Level::Warn);
}

#[test]
fn nearly_full_ext4_errors_and_openbsd_doas() {
    let mut f = facts(Os::OpenBsd, "ffs", "/home");
    f.free = 20 << 30;
    let h = assess(&f);
    assert_eq!(titled(&h, &t!("health.free")).level, Level::Warn, "4 % free");
    f.free = 200 << 30;
    assert_eq!(assess(&f).worst(), Level::Ok);
    let mut f = facts(Os::Linux, "ext4", "/");
    f.ext4_errors = Some(4);
    assert_eq!(titled(&assess(&f), &t!("health.fs_errors")).level, Level::Warn);
    f.ext4_errors = Some(0);
    assert!(assess(&f).rows.iter().all(|r| r.title != t!("health.fs_errors")));
    assert_eq!(Os::OpenBsd.root(), "doas");
    assert_eq!(unit_path("btrfs-scrub", Path::new("/mnt/data")), Some("btrfs-scrub@mnt-data.timer".into()));
}

/// A line as a POSIX shell splits it into words: blanks between words, `'…'` taken as it is,
/// `\x` as x outside quotes. Enough for what `sh` writes.
fn split(line: &str) -> Vec<String> {
    let (mut out, mut w, mut in_word) = (vec![], String::new(), false);
    let mut c = line.chars();
    while let Some(ch) = c.next() {
        match ch {
            ' ' | '\t' => {
                if in_word {
                    out.push(std::mem::take(&mut w));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                for q in c.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    w.push(q);
                }
            }
            '\\' => {
                in_word = true;
                w.extend(c.next());
            }
            _ => {
                in_word = true;
                w.push(ch);
            }
        }
    }
    if in_word {
        out.push(w);
    }
    out
}

const NASTY: [&str; 5] = ["/mnt/my disk", "/mnt/a;reboot", "/mnt/$(touch x)", "/mnt/it's \"q\"", "/mnt/`id`|x&y"];

#[test]
fn every_line_to_copy_keeps_a_strange_mount_point_one_word() {
    for m in NASTY {
        let mut f = facts(Os::Linux, "btrfs", m);
        f.btrfs = Some(Btrfs { sys: Some(BtrfsSys { size: 500 << 30, allocated: 499 << 30, errors: vec![("devid 1".into(), vec![("read_io_errs".into(), 1)])] }), scrub: Said::Root, timer: true });
        f.disk = Some(Disk { name: "nvme0n1".into(), ssd: true, discard: true, timer: false, smartctl: true });
        let h = assess(&f);
        let lines: Vec<&String> = h.rows.iter().flat_map(|r| r.command.iter().chain(r.schedule.iter())).collect();
        assert!(lines.len() >= 6, "{lines:?}");
        for l in lines {
            let words = split(l);
            assert_eq!(words[0], "sudo", "{l}");
            // The mount point is one word, whole, wherever it is named.
            if l.contains("btrfs ") || l.contains("fstrim -v") {
                assert_eq!(words.last().unwrap(), m, "{l}");
            }
            // A unit name is one word of systemd's escapes only.
            if let Some(unit) = words.iter().find(|w| w.ends_with(".timer")) {
                assert!(unit.chars().all(|c| c.is_ascii_alphanumeric() || "@-:_.\\".contains(c)), "{unit}");
            }
        }
    }
    assert_eq!(systemd_escape(b"/mnt/my disk;x", true), "mnt-my\\x20disk\\x3bx");
    assert_eq!(systemd_escape(b"/.hidden//a/", true), "\\x2ehidden-a");
    assert_eq!(systemd_escape(b"/", true), "-");
}

#[test]
fn a_strange_pool_name_stays_one_word() {
    for pool in ["tank;reboot", "my pool", "$(x)", "it's", "-n"] {
        for os in [Os::FreeBsd, Os::Linux, Os::Illumos] {
            let mut f = facts(os, "zfs", "/tank");
            f.zfs = Some(zfs(pool, &fx("zpool-never.txt"), "capacity\t10\nautotrim\toff\n"));
            let h = assess(&f);
            for l in h.rows.iter().flat_map(|r| r.command.iter().chain(r.schedule.iter())) {
                let words = split(l);
                if l.contains("zpool ") && !l.contains("timer") {
                    assert!(words.iter().any(|w| w == pool), "{l} → {words:?}");
                }
                if l.contains("zfs list") {
                    assert_eq!(words.last().unwrap(), &format!("{pool}/home"), "{l}");
                }
                if let Some(unit) = words.iter().find(|w| w.ends_with(".timer")) {
                    assert!(unit.chars().all(|c| c.is_ascii_alphanumeric() || "@-:_.\\".contains(c)), "{unit}");
                }
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn a_mount_point_not_in_utf8_gets_no_line_naming_it() {
    use std::os::unix::ffi::OsStrExt;
    let m = std::ffi::OsStr::from_bytes(b"/mnt/caf\xe9");
    let mut f = facts(Os::Linux, "btrfs", "/");
    f.mount = m.into();
    f.btrfs = Some(Btrfs { sys: Some(BtrfsSys { size: 500 << 30, allocated: 499 << 30, errors: vec![] }), scrub: Said::Root, timer: true });
    let h = assess(&f);
    let scrub = titled(&h, &t!("health.scrub"));
    assert_eq!(scrub.command, None);
    assert_eq!(scrub.schedule.as_deref(), Some("sudo systemctl enable --now 'btrfs-scrub@mnt-caf\\xe9.timer'"));
    assert_eq!(titled(&h, &t!("health.unallocated")).command, None);
}

#[test]
fn timers_only_where_they_work_and_notices_keyed_by_what_lasts() {
    // A pool name systemd would escape gets no timer line; a plain one does.
    let mut f = facts(Os::Linux, "zfs", "/data");
    f.zfs = Some(zfs("data-1", &fx("zpool-never.txt"), ""));
    assert_eq!(titled(&assess(&f), &t!("health.scrub")).schedule, None);
    // btrfs without btrfs-scrub@.timer: no line that would say "Unit not found".
    let mut f = facts(Os::Linux, "btrfs", "/");
    f.btrfs = Some(Btrfs { sys: None, scrub: Said::Root, timer: false });
    assert_eq!(titled(&assess(&f), &t!("health.scrub")).schedule, None);
    // A pool's notice is its state word; free space's is the same at every read.
    let mut f = facts(Os::Linux, "zfs", "/tank");
    f.zfs = Some(zfs("tank", &fx("zpool-linux-degraded.txt"), "capacity\t86\n"));
    let h = assess(&f);
    assert_eq!(titled(&h, &t!("health.pool", "pool" => "tank")).lasting.as_deref(), Some("DEGRADED"));
    assert_eq!(titled(&h, &t!("health.capacity")).lasting, None);
    // The largest row's errors, not the vdev's and its disk's added.
    assert_eq!(parse_zpool_status(&fx("zpool-illumos-errors.txt")).unwrap().device_errors, 3);
}

#[test]
fn a_name_with_a_control_character_gets_no_line_naming_it() {
    // A pasted newline or ^C would cut the line, so it is not offered at all.
    for bad in ["\x03", "\n", "\x7f", "\u{85}"] {
        let mut f = facts(Os::Linux, "btrfs", &format!("/mnt/a{bad}b"));
        f.btrfs = Some(Btrfs { sys: Some(BtrfsSys { size: 500 << 30, allocated: 499 << 30, errors: vec![] }), scrub: Said::Root, timer: true });
        f.disk = Some(Disk { name: "nvme0n1".into(), ssd: true, discard: true, timer: false, smartctl: true });
        let h = assess(&f);
        for r in &h.rows {
            for l in r.command.iter().chain(r.schedule.iter()) {
                assert!(!l.contains("/mnt/a"), "{l:?}");
                assert!(!l.chars().any(char::is_control), "{l:?}");
            }
        }
        // systemd's escape keeps the timer (no control byte is left in it).
        assert!(titled(&h, &t!("health.scrub")).schedule.is_some());
        for os in [Os::FreeBsd, Os::Linux, Os::Illumos] {
            let mut f = facts(os, "zfs", "/tank");
            f.zfs = Some(zfs(&format!("tank{bad}x"), &fx("zpool-never.txt"), "capacity\t10\nautotrim\toff\n"));
            for r in &assess(&f).rows {
                for l in r.command.iter().chain(r.schedule.iter()) {
                    assert!(!l.contains("tank"), "{os:?}: {l:?}");
                }
            }
        }
    }
}

#[test]
fn the_crontab_names_zpool_only_from_the_systems_own_folders() {
    let line = |zpool: &str, pool: &str| {
        let mut f = facts(Os::Illumos, "zfs", "/export/home");
        f.zfs = Some(Zfs { zpool: zpool.into(), ..zfs(pool, &fx("zpool-never.txt"), "") });
        titled(&assess(&f), &t!("health.scrub")).schedule.clone()
    };
    assert_eq!(line("/usr/sbin/zpool", "rpool").as_deref(), Some("0 3 1 * * /usr/sbin/zpool scrub -- rpool"));
    assert_eq!(line("/sbin/zpool", "rpool").as_deref(), Some("0 3 1 * * /sbin/zpool scrub -- rpool"));
    // One on the user's PATH (theirs to change) is not run by root's cron: plain `zpool`.
    assert_eq!(line("/home/u/bin/zpool", "rpool").as_deref(), Some("0 3 1 * * zpool scrub -- rpool"));
    assert_eq!(line("/usr/sbin/../../home/u/zpool", "rpool").as_deref(), Some("0 3 1 * * zpool scrub -- rpool"));
    // `%` ends a crontab command.
    assert_eq!(line("/usr/sbin/zpool", "a%b"), None);
}

#[test]
fn needs_root_only_by_the_refusal_words() {
    assert!(needs_root("ERROR: cannot read /dev/sda: Permission denied"));
    assert!(needs_root("ioctl: Operation not permitted"));
    assert!(needs_root("open failed: EACCES"));
    assert!(!needs_root("cannot open 'root': no such pool"));
    assert!(!needs_root("ERROR: not a btrfs filesystem: /root"));
}

#[test]
fn a_second_read_waits_for_the_first_and_one_that_hangs_ends_in_time() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let named = |fs: &str| Some(Health { fs: fs.into(), ..Health::default() });
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let key = Path::new("/test/slow");
    // The first does not answer in time: "not known", its thread still reading.
    assert_eq!(shared(key, Duration::from_millis(20), move || wait.recv().ok().and_then(|_| named("first"))), None);
    // A second read of the same folder starts nothing: it waits for the first.
    let ran = std::sync::Arc::new(AtomicBool::new(false));
    let r = ran.clone();
    let second = std::thread::spawn(move || shared(key, crate::test_limit(Duration::from_secs(5)), move || {
        r.store(true, Ordering::SeqCst);
        named("second")
    }));
    // Once it waits (the list, the reading thread and the second each hold the slot), the first ends.
    let slot = RUNNING.lock().unwrap().iter().find(|(k, _)| k == key).map(|(_, s)| s.clone()).unwrap();
    while std::sync::Arc::strong_count(&slot) < 4 {
        std::thread::yield_now();
    }
    drop(slot);
    // Another folder is read meanwhile.
    assert_eq!(shared(Path::new("/test/other"), crate::test_limit(Duration::from_secs(5)), move || named("other")), Some(named("other")));
    go.send(()).unwrap();
    assert_eq!(second.join().unwrap(), Some(named("first")), "the first's result, not \"not known\"");
    assert!(!ran.load(Ordering::SeqCst), "a second read of the same folder while one runs");
}
