//! What the search helper asks of the machine: whether it runs on its battery, and which disk
//! a folder is on, so a removable disk is known again wherever it is mounted.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Whether the machine runs on its battery now. Asked at most every half minute.
pub fn on_battery() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((at, known)) = *last {
        if at.elapsed() < Duration::from_secs(30) {
            return known;
        }
    }
    let now = crate::termux::on_battery().unwrap_or_else(battery_now);
    *last = Some((Instant::now(), now));
    now
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn battery_now() -> bool {
    let read = |p: PathBuf, f: &str| {
        std::fs::read_to_string(p.join(f))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let supplies: Vec<PathBuf> = std::fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    let mains: Vec<&PathBuf> = supplies
        .iter()
        .filter(|p| read(p.to_path_buf(), "type") == "Mains")
        .collect();
    let battery = supplies
        .iter()
        .any(|p| read(p.to_path_buf(), "type") == "Battery");
    if !mains.is_empty() {
        return battery && !mains.iter().any(|p| read(p.to_path_buf(), "online") == "1");
    }
    supplies.iter().any(|p| {
        read(p.to_path_buf(), "type") == "Battery"
            && read(p.to_path_buf(), "status") == "Discharging"
    })
}

#[cfg(target_os = "macos")]
fn battery_now() -> bool {
    crate::tools::command("pmset")
        .args(["-g", "batt"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("'Battery Power'"))
}

/// `hw.acpi.acline` is 1 on mains power and 0 on the battery; machines without ACPI power
/// reporting (desktops, most virtual machines) have no such variable, and sysctl fails.
#[cfg(target_os = "freebsd")]
fn battery_now() -> bool {
    crate::tools::command("sysctl")
        .args(["-n", "hw.acpi.acline"])
        .output()
        .is_ok_and(|o| o.status.success() && sysctl_zero(&o.stdout))
}

/// `hw.power` is 1 on mains power and 0 on the battery; the kernel starts it at 1, so a
/// machine without apm(4) counts as on mains.
#[cfg(target_os = "openbsd")]
fn battery_now() -> bool {
    crate::tools::command("sysctl")
        .args(["-n", "hw.power"])
        .output()
        .is_ok_and(|o| o.status.success() && sysctl_zero(&o.stdout))
}

/// Whether `sysctl -n`'s answer is 0.
#[cfg_attr(
    not(any(target_os = "freebsd", target_os = "openbsd")),
    allow(dead_code)
)]
fn sysctl_zero(out: &[u8]) -> bool {
    out.trim_ascii() == b"0"
}

/// envstat(8)'s AC adapter: `connected: FALSE` is on the battery. A machine without one counts
/// as on mains.
#[cfg(target_os = "netbsd")]
fn battery_now() -> bool {
    crate::tools::command("envstat")
        .output()
        .is_ok_and(|o| ac_unplugged(&String::from_utf8_lossy(&o.stdout)))
}

/// Whether envstat's text has an `acpiacad` adapter that is not connected: `FALSE`, or `OFF`
/// from envstat before NetBSD 5.
#[cfg_attr(not(target_os = "netbsd"), allow(dead_code))]
fn ac_unplugged(envstat: &str) -> bool {
    let mut adapter = false;
    envstat.lines().map(str::trim).any(|l| {
        if l.starts_with('[') {
            adapter = l.starts_with("[acpiacad");
        }
        adapter
            && l.strip_prefix("connected:")
                .is_some_and(|v| matches!(v.trim(), "FALSE" | "OFF"))
    })
}

/// acpi_drv's `power` kstat has a `system power` of `AC` or `battery`; machines without ACPI
/// batteries have none.
#[cfg(any(target_os = "illumos", target_os = "solaris"))]
fn battery_now() -> bool {
    crate::tools::command("kstat")
        .args(["-p", "acpi_drv:0:power"])
        .output()
        .is_ok_and(|o| kstat_on_battery(&String::from_utf8_lossy(&o.stdout)))
}

/// Whether `kstat -p`'s lines say `system power` is `battery`.
#[cfg_attr(
    not(any(target_os = "illumos", target_os = "solaris")),
    allow(dead_code)
)]
fn kstat_on_battery(kstat: &str) -> bool {
    kstat.lines().any(|l| {
        l.split_once(":system power")
            .is_some_and(|(_, v)| v.trim().eq_ignore_ascii_case("battery"))
    })
}

#[cfg(windows)]
fn battery_now() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    // ACLineStatus: 0 offline, 1 online, 255 unknown.
    unsafe { GetSystemPowerStatus(&mut s) != 0 && s.ACLineStatus == 0 }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "illumos",
    target_os = "solaris",
    windows
)))]
fn battery_now() -> bool {
    false
}

// ---------------------------------------------------------------- disks

/// A mounted file system: what is mounted, where, of which type, its size and the space free
/// to the user, in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mounted {
    pub device: String,
    pub mount: PathBuf,
    pub fstype: String,
    pub total: u64,
    pub free: u64,
}

/// Mounts that are not drives to go to, for the sidebar: the system's (`/boot`, the packages
/// under `/snap`, the containers under `/var/lib`, `/run` but for `/run/media` where removable
/// disks go, with the portal's and gvfs's mounts under `/run/user`), a ZFS snapshot mounted when
/// it was looked into, and the FUSE mount an AppImage runs from (`/tmp/.mount_…`).
pub fn hidden_mount(mount: &Path, fstype: &str) -> bool {
    let system = [
        "/boot", "/efi", "/snap", "/var/lib", "/run", "/proc", "/sys",
    ]
    .iter()
    .any(|p| mount.starts_with(p))
        && !mount.starts_with("/run/media");
    system
        || (fstype.starts_with("fuse") && appimage_mount(mount, false))
        || crate::zfs::in_snapshot(mount).is_some()
}

/// Whether `path` is named like the mount an AppImage's runtime makes for itself, `.mount_` and
/// a few letters, and, with `in_temp`, sits right in the temporary folder, where it makes them.
pub fn appimage_mount(path: &Path, in_temp: bool) -> bool {
    path.file_name()
        .is_some_and(|n| n.as_encoded_bytes().starts_with(b".mount_"))
        && (!in_temp
            || path
                .parent()
                .is_some_and(|p| p == Path::new("/tmp") || p == std::env::temp_dir()))
}

/// File systems that are the kernel's, not places to go.
#[cfg_attr(
    not(any(
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "illumos",
        target_os = "solaris"
    )),
    allow(dead_code)
)]
const PSEUDO: &[&str] = &[
    "proc",
    "procfs",
    "kernfs",
    "ptyfs",
    "devfs",
    "tmpfs",
    "mfs",
    "ctfs",
    "objfs",
    "mntfs",
    "fd",
    "sharefs",
    "dev",
    "bootfs",
    "lofs",
    "null",
    "nullfs",
    "autofs",
    "fdescfs",
    "linprocfs",
    "linsysfs",
];

/// The mounted file systems, for the desktop app's sidebar on the systems its disk library does
/// not know or gets wrong: getmntinfo(3) on the BSDs (sysinfo counts FreeBSD's free inodes as
/// free blocks).
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
pub fn mounted() -> Vec<Mounted> {
    use std::ffi::CStr;
    // getmntinfo hands out one buffer of its own, overwritten by the next call.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = std::ptr::null_mut();
    // SAFETY: getmntinfo points `list` at `n` entries it keeps until its next call; MNT_NOWAIT (2)
    // reads what the kernel has without asking each file system (a dead NFS server would hang).
    let n = unsafe { libc::getmntinfo(&mut list, 2) };
    if n <= 0 || list.is_null() {
        return vec![];
    }
    // SAFETY: as above; the names end with a NUL inside their arrays.
    let all = unsafe { std::slice::from_raw_parts(list, n as usize) };
    let text = |a: &[libc::c_char]| {
        unsafe { CStr::from_ptr(a.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    all.iter()
        .map(|f| {
            #[cfg(target_os = "netbsd")]
            let block = f.f_frsize as u64;
            #[cfg(not(target_os = "netbsd"))]
            let block = f.f_bsize as u64;
            Mounted {
                device: text(&f.f_mntfromname),
                mount: PathBuf::from(text(&f.f_mntonname)),
                fstype: text(&f.f_fstypename),
                total: (f.f_blocks as u64).saturating_mul(block),
                free: (f.f_bavail.max(0) as u64).saturating_mul(block),
            }
        })
        .filter(|m| !PSEUDO.contains(&m.fstype.as_str()))
        // What MNT_NOWAIT gives is the kernel's last count, minutes old: a disk on this machine
        // is asked again, a network one keeps that count, and one without blocks (a total of 0)
        // has none to count.
        .map(|mut m| {
            if m.total > 0 && !is_network(&m.fstype) {
                sizes_now(&mut m);
            }
            m
        })
        .collect()
}

/// A file system that may answer from another machine, slowly or not at all: NFS, SMB, the
/// cluster file systems, a virtual machine's host folders, and FUSE (sshfs, rclone, a daemon
/// that may hang; not `fuseblk`, a disk of this machine read by ntfs-3g or exfat).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
pub(crate) fn is_network(fstype: &str) -> bool {
    const FAR: &[&str] = &[
        "cifs", "smb3", "smbfs", "9p", "afs", "ceph", "glusterfs", "lustre", "davfs", "ncpfs", "coda", "sshfs", "virtiofs", "vboxsf", "vboxfs", "ocfs2", "gfs2", "beegfs", "gpfs", "puffs", "perfuse",
    ];
    fstype.starts_with("nfs") || (fstype.starts_with("fuse") && fstype != "fuseblk") || FAR.contains(&fstype)
}

/// `m`'s size and free space as they are now, from statvfs(2), as `df` counts them.
#[cfg(any(
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "illumos",
    target_os = "solaris"
))]
fn sizes_now(m: &mut Mounted) {
    if let Some(sizes) = space_at(&m.mount) {
        (m.total, m.free) = sizes;
    }
}

/// The mounted file systems, from /etc/mnttab, with their sizes from statvfs(2): illumos.
#[cfg(any(target_os = "illumos", target_os = "solaris"))]
pub fn mounted() -> Vec<Mounted> {
    let text = std::fs::read_to_string("/etc/mnttab").unwrap_or_default();
    parse_mnttab(&text)
        .into_iter()
        .filter(|m| !PSEUDO.contains(&m.fstype.as_str()))
        .map(|mut m| {
            sizes_now(&mut m);
            m
        })
        .collect()
}

/// /etc/mnttab's lines: device, mount point, type, options and time, by tabs. Sizes are 0.
#[cfg_attr(
    not(any(target_os = "illumos", target_os = "solaris")),
    allow(dead_code)
)]
pub(crate) fn parse_mnttab(text: &str) -> Vec<Mounted> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (device, mount, fstype) = (f.next()?, f.next()?, f.next()?);
            mount.starts_with('/').then(|| Mounted {
                device: device.into(),
                mount: PathBuf::from(mount),
                fstype: fstype.into(),
                total: 0,
                free: 0,
            })
        })
        .collect()
}

/// A drive to go to, as the desktop app's sidebar lists it under *Drives* and the terminal
/// app's go-to list (Alt+F1, Alt+F2) after *Type a path…*: its name (`C: Windows`, `System`,
/// `USB`), its mount point, size and free space in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub label: String,
    pub device: String,
    pub mount: PathBuf,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
    pub fstype: String,
}

/// The mounted drives, named, the system's own mounts left out.
pub fn drives() -> Vec<Drive> {
    named(mounted_drives(), cfg!(windows))
}

/// The mounted file system `path` is on, as the kernel says: tmpfs and network mounts too, and
/// the one on top where one is mounted over another. Unnamed. With it, on Linux, the file
/// system's own options (`rw,ssd,discard=async`). Only `path` itself is asked, no other mount,
/// but a dead network mount holding it can hang: call it off the UI's thread, with a limit.
#[cfg(target_os = "linux")]
pub fn drive_holding(path: &Path) -> Option<(Drive, String)> {
    let m = mount_holding(&read_mountinfo(), path, mount_id(path))?;
    let (total, free) = space_at(path).unwrap_or_default();
    Some((Drive { label: String::new(), device: m.source, mount: m.point, total, free, removable: false, fstype: m.fstype }, m.options))
}

/// statfs(2) on `path` names the file system holding it, its type and what is mounted.
#[cfg(any(target_os = "freebsd", target_os = "openbsd", target_os = "macos"))]
pub fn drive_holding(path: &Path) -> Option<(Drive, String)> {
    use std::ffi::{CStr, CString};
    let c = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: `c` is a NUL-terminated path; statfs fills the zeroed struct it is given, and the
    // kernel ends each name with a NUL inside its array.
    let st = unsafe {
        let mut st: libc::statfs = std::mem::zeroed();
        if libc::statfs(c.as_ptr(), &mut st) != 0 {
            return None;
        }
        st
    };
    let text = |a: &[libc::c_char]| unsafe { CStr::from_ptr(a.as_ptr()) }.to_string_lossy().into_owned();
    let (total, free) = space_at(path).unwrap_or_default();
    let d = Drive { label: String::new(), device: text(&st.f_mntfromname), mount: PathBuf::from(text(&st.f_mntonname)), total, free, removable: false, fstype: text(&st.f_fstypename) };
    Some((d, String::new()))
}

/// The last of the longest mount points holding `path` (one mounted over another comes later),
/// its size and free space from statvfs(2) on `path` itself: NetBSD and illumos.
#[cfg(any(target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
pub fn drive_holding(path: &Path) -> Option<(Drive, String)> {
    let m = mounted().into_iter().filter(|m| path.starts_with(&m.mount)).max_by_key(|m| m.mount.as_os_str().len())?;
    let (total, free) = space_at(path).unwrap_or_default();
    Some((Drive { label: String::new(), device: m.device, mount: m.mount, total, free, removable: false, fstype: m.fstype }, String::new()))
}

/// The longest mount point holding `path` (Windows: its drive).
#[cfg(not(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "macos",
    target_os = "netbsd",
    target_os = "illumos",
    target_os = "solaris"
)))]
pub fn drive_holding(path: &Path) -> Option<(Drive, String)> {
    mounted_drives().into_iter().filter(|d| path.starts_with(&d.mount)).max_by_key(|d| d.mount.as_os_str().len()).map(|d| (d, String::new()))
}

/// The size and free space of the file system holding `path`, from statvfs(2), as `df` counts.
#[cfg(unix)]
fn space_at(path: &Path) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed struct it is given.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)] // the types differ between systems
    let (block, blocks, avail) = (st.f_frsize as u64, st.f_blocks as u64, st.f_bavail as u64);
    Some((blocks.saturating_mul(block), avail.saturating_mul(block)))
}

/// The mount `path` is on in `mountinfo`: the one with the id statx(2) gave, or without one
/// (Linux before 5.8) the last of the longest mount points holding it, tmpfs and network
/// mounts too (one mounted over another comes after it).
#[cfg(target_os = "linux")]
fn mount_holding(mountinfo_text: &[u8], path: &Path, id: Option<u64>) -> Option<Mount> {
    match id {
        Some(id) => mountinfo(mountinfo_text).find(|m| m.id == id),
        None => holding(mountinfo(mountinfo_text).collect(), path),
    }
}

/// The id of the mount holding `path`, by statx(2) with STATX_MNT_ID (Linux 5.8): the syscall
/// itself, as musl's libc may lack the call. `None` on an older kernel.
#[cfg(target_os = "linux")]
fn mount_id(path: &Path) -> Option<u64> {
    const STATX_MNT_ID: libc::c_uint = 0x1000;
    // Not to fetch a network file's attributes anew: only the mount is wanted.
    const AT_STATX_DONT_SYNC: libc::c_int = 0x4000;
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // struct statx is 256 bytes: stx_mask (u32) at 0, stx_mnt_id (u64) at 144.
    let mut buf = [0u8; 256];
    // SAFETY: the kernel writes at most 256 bytes into `buf`; `c` is NUL-terminated.
    let r = unsafe { libc::syscall(libc::SYS_statx, libc::AT_FDCWD, c.as_ptr(), AT_STATX_DONT_SYNC, STATX_MNT_ID, buf.as_mut_ptr()) };
    let mask = u32::from_ne_bytes(buf[0..4].try_into().ok()?);
    (r == 0 && mask & STATX_MNT_ID != 0).then(|| u64::from_ne_bytes(buf[144..152].try_into().unwrap_or_default()))
}

/// `drives`, or none when it takes longer than `wait`: a dead network mount can hang the look
/// at its free space, and the terminal app's go-to list must not hang with it.
pub fn drives_within(wait: Duration) -> Option<Vec<Drive>> {
    static LOOKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    crate::clouds::within(&LOOKING, wait, |_| drives(), |_| ())
}

/// The mounted file systems as unlabelled drives: from sysinfo on Linux, macOS and Windows,
/// which also says which are removable.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn mounted_drives() -> Vec<Drive> {
    let Ok(list) = sysinfo::Disks::new_with_refreshed_list() else {
        return Vec::new();
    };
    list.iter()
        .map(|d| Drive {
            label: String::new(),
            device: d.name().to_string_lossy().into_owned(),
            mount: d.mount_point().to_path_buf(),
            total: d.total_space(),
            free: d.available_space(),
            removable: d.is_removable(),
            fstype: d.file_system().to_string_lossy().into_owned(),
        })
        .collect()
}

/// The mounted file systems as unlabelled drives: from `mounted` on the BSDs and illumos, which
/// sysinfo does not know or, on FreeBSD, counts free inodes as free space.
#[cfg(any(
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "illumos",
    target_os = "solaris"
))]
fn mounted_drives() -> Vec<Drive> {
    mounted()
        .into_iter()
        .map(|m| Drive {
            label: String::new(),
            device: m.device,
            mount: m.mount,
            total: m.total,
            free: m.free,
            removable: false,
            fstype: m.fstype,
        })
        .collect()
}

/// None elsewhere (Android: Termux lists the phone's folders instead).
#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    windows,
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "illumos",
    target_os = "solaris"
)))]
fn mounted_drives() -> Vec<Drive> {
    vec![]
}

/// `list` without empty and system mounts, each device once at its shortest mount point
/// (subvolumes and bind mounts repeat it), and named: on Windows its letter and label.
fn named(list: Vec<Drive>, windows: bool) -> Vec<Drive> {
    let mut out: Vec<Drive> = vec![];
    let mut sorted: Vec<Drive> = list.into_iter().filter(|d| d.total > 0).collect();
    sorted.sort_by_key(|d| d.mount.as_os_str().len());
    for mut d in sorted {
        // On Windows `device` is the volume's label, which two drives may share (or both lack).
        if hidden_mount(&d.mount, &d.fstype)
            || (!windows && out.iter().any(|o| o.device == d.device))
        {
            continue;
        }
        d.label = if windows {
            // Every drive is a root there: its letter and label, `C: Windows`, so that a long
            // label cut short keeps the letter.
            let letter = d.mount.to_string_lossy().trim_end_matches('\\').to_string();
            if d.device.is_empty() {
                letter
            } else {
                format!("{letter} {}", d.device)
            }
        } else if d.mount.parent().is_none() {
            crate::t!("place.system")
        } else {
            d.mount
                .file_name()
                .map_or(d.device.clone(), |n| n.to_string_lossy().into_owned())
        };
        out.push(d);
    }
    out
}

/// The disk `path` is on, and where `path` is inside that disk's file system: its UUID (Linux,
/// macOS) or volume serial (Windows), and the path from the file system's top. On Linux a file
/// system without a device (tmpfs, a network share, FUSE) is told by what is mounted where.
/// `None` when it cannot be told (network shares elsewhere, the BSDs).
pub fn volume(path: &Path) -> Option<(String, PathBuf)> {
    volume_of(path)
}

/// Where the disk `path` is on is mounted (its file system's mount point): Linux only, `None`
/// elsewhere, where `volume`'s place from the file system's top tells it.
pub fn mount_point(path: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    return holding(all_mounts(), path).map(|m| m.point);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        None
    }
}

/// Where `inside` on the disk with this id is now, when that disk is mounted.
pub fn locate(id: &str, inside: &Path) -> Option<PathBuf> {
    locate_on(id, inside)
}

/// `inside`, found below `top` (the part of the file system mounted) at `point`.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    allow(dead_code)
)]
fn under(point: &Path, top: &Path, inside: &Path) -> Option<PathBuf> {
    let rest = inside.strip_prefix(top).ok()?;
    Some(if rest.as_os_str().is_empty() {
        point.to_path_buf()
    } else {
        point.join(rest)
    })
}

/// A line of Linux's `/proc/self/mountinfo`.
pub(crate) struct Mount {
    /// Its id, the first field (statx's `stx_mnt_id`).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // read on Linux only
    pub id: u64,
    /// The part of the file system mounted: a btrfs subvolume, or a bind mount's folder.
    pub root: PathBuf,
    pub point: PathBuf,
    pub fstype: String,
    pub source: String,
    /// The file system's own options (after the ` - `): `rw,ssd,discard=async,…`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // read on Linux only
    pub options: String,
}

/// `/proc/self/mountinfo` as it is, in bytes: a mount point or source need not be UTF-8, and
/// one that is not must not hide the others. Empty when it cannot be read.
#[cfg(target_os = "linux")]
pub(crate) fn read_mountinfo() -> Vec<u8> {
    std::fs::read("/proc/self/mountinfo").unwrap_or_default()
}

/// A field of mountinfo with its octal escapes (`\040` for a space; the kernel writes a space,
/// tab, newline and backslash so) turned back into their bytes.
fn unescape_mountinfo(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let code = s.get(i + 1..i + 4).filter(|d| s[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match code.map(|d| d.iter().fold(0u32, |n, c| n * 8 + u32::from(c - b'0'))) {
            Some(n) if n <= 255 => {
                out.push(n as u8);
                i += 4;
            }
            _ => {
                out.push(s[i]);
                i += 1;
            }
        }
    }
    out
}

/// A path of mountinfo with its bytes as they are (on Windows, where no mountinfo is read but
/// in tests, as text).
fn mountinfo_path(bytes: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    return <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes).into();
    #[cfg(not(unix))]
    return String::from_utf8_lossy(&bytes).into_owned().into();
}

/// The mounts in mountinfo: `id parent major:minor root mountpoint options … - fstype source
/// superoptions`, with a space, tab, newline or backslash in a field written in octal. The
/// paths keep their bytes; the type and source are text (a byte that is not UTF-8 there is
/// replaced).
pub(crate) fn mountinfo(text: &[u8]) -> impl Iterator<Item = Mount> + '_ {
    fn words(s: &[u8]) -> impl Iterator<Item = &[u8]> {
        s.split(|&b| b == b' ')
    }
    let text_of = |s: &[u8]| String::from_utf8_lossy(&unescape_mountinfo(s)).into_owned();
    text.split(|&b| b == b'\n').filter_map(move |l| {
        let at = l.windows(3).position(|w| w == b" - ")?;
        let id = std::str::from_utf8(words(l).next()?).ok()?.parse().ok()?;
        let mut f = words(&l[..at]).skip(3);
        let (root, point) = (f.next()?, f.next()?);
        let mut r = words(&l[at + 3..]);
        let (fstype, source) = (r.next()?, r.next()?);
        Some(Mount {
            id,
            root: mountinfo_path(unescape_mountinfo(root)),
            point: mountinfo_path(unescape_mountinfo(point)),
            fstype: text_of(fstype),
            source: text_of(source),
            options: r.next().map(text_of).unwrap_or_default(),
        })
    })
}

/// Mount points, each with its file system's type.
type MountTable = Vec<(PathBuf, String, String)>;

thread_local! {
    /// The mount table of the operation under way (`mounts_once`): `Some(None)` until read.
    static ONCE: std::cell::RefCell<Option<Option<MountTable>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
thread_local! {
    /// A test's mount table, in place of the machine's, and how often it was read.
    pub(crate) static TABLE: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
    /// Whether those are far disks (NFS).
    pub(crate) static TABLE_FAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether a `mounts_once` is under way on this thread (what is asked about the disks may be
/// kept until it ends).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn in_mounts_once() -> bool {
    ONCE.with_borrow(Option::is_some)
}

/// `f`, with the mount table read at most once in it however many items it puts in the bin
/// (each put of one looked at it three times, #1161). A mount made or gone meanwhile is seen by
/// the next operation; the put's own checks of each device still say no to a stale one.
pub(crate) fn mounts_once<R>(f: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ONCE.set(None);
            #[cfg(windows)]
            crate::os_bin::forget();
            #[cfg(any(all(unix, not(any(target_os = "macos", target_os = "ios"))), all(test, unix)))]
            crate::xdg_trash::forget();
        }
    }
    if ONCE.with_borrow(Option::is_some) {
        return f();
    }
    ONCE.set(Some(None));
    let _reset = Reset;
    f()
}

/// Every mount point, the kernel's own file systems too, with its file system's type and what
/// tells this mount from another made at the same point since (Linux's mount id with its
/// source, as ids are given out again; the BSDs' source; illumos's source, options with the
/// device number, and time; "" where a test's table names none), read once in `mounts_once`.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
#[cfg_attr(all(any(target_os = "illumos", target_os = "solaris"), any(test, feature = "test-home")), allow(dead_code))]
pub(crate) fn mount_table() -> Vec<(PathBuf, String, String)> {
    if let Some(Some(m)) = ONCE.with_borrow(Clone::clone) {
        return m;
    }
    let m = read_mount_table();
    ONCE.with_borrow_mut(|o| {
        if let Some(slot @ None) = o {
            *slot = Some(m.clone());
        }
    });
    m
}

/// Whether a file system of type `fstype` is the kernel's own, where no user's file can be put
/// (proc, sysfs, cgroups, pseudo-terminals) or a look would mount what an automounter serves:
/// no bin is looked for there. Only types that hold no file a user could delete: `/dev`'s
/// devtmpfs, tmpfs, bpf and hugetlbfs take files, so they are not among them.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
pub(crate) fn kernel_fs(fstype: &str) -> bool {
    const KERNEL: &[&str] = &[
        "proc", "procfs", "sysfs", "cgroup", "cgroup2", "devpts", "securityfs", "debugfs", "tracefs", "pstore", "mqueue", "configfs", "fusectl", "binfmt_misc", "autofs", "nsfs", "rpc_pipefs", "nfsd", "selinuxfs", "linprocfs", "linsysfs", "fdescfs", "kernfs", "ptyfs",
    ];
    KERNEL.contains(&fstype)
}

/// The mount table as it is: Linux's mountinfo, the BSDs' getfsstat(2) into a buffer of our own
/// (getmntinfo's is shared with other callers), illumos's /etc/mnttab, without asking any file
/// system (a dead network share would hang).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
fn read_mount_table() -> Vec<(PathBuf, String, String)> {
    #[cfg(all(test, not(any(target_os = "illumos", target_os = "solaris"))))]
    {
        READS.set(READS.get() + 1);
        if let Some(t) = TABLE.with_borrow(Clone::clone) {
            return t.into_iter().map(|p| (p, if TABLE_FAR.get() { "nfs".into() } else { String::new() }, String::new())).collect();
        }
    }
    #[cfg(target_os = "linux")]
    return mountinfo(&read_mountinfo())
        .map(|m| (m.point, m.fstype, format!("{} {}", m.id, m.source)))
        .collect();
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
    return {
        use std::ffi::CStr;
        use std::os::unix::ffi::OsStrExt;
        #[cfg(target_os = "netbsd")]
        type St = libc::statvfs;
        #[cfg(not(target_os = "netbsd"))]
        type St = libc::statfs;
        // MNT_NOWAIT (2): what the kernel has, no file system asked. `cap` entries of room.
        let fill = |buf: *mut St, cap: usize| {
            let bytes = cap * std::mem::size_of::<St>();
            // SAFETY: `buf` is null (a count) or has room for `cap` entries.
            unsafe {
                #[cfg(target_os = "freebsd")]
                return libc::getfsstat(buf, bytes as libc::c_long, 2);
                #[cfg(target_os = "openbsd")]
                return libc::getfsstat(buf, bytes, 2);
                #[cfg(target_os = "netbsd")]
                return libc::getvfsstat(buf, bytes, 2);
            }
        };
        // The count is only a first guess: NetBSD's getvfsstat (the one for the libc crate's
        // struct, from before NetBSD 10) counts 0 into no buffer.
        let n = usize::try_from(fill(std::ptr::null_mut(), 0)).unwrap_or(0);
        // Room for a few mounted since the count; a full buffer may have left some out, so
        // again with twice the room.
        let mut cap = n + 8;
        loop {
            let mut all: Vec<St> = Vec::with_capacity(cap);
            let Ok(got) = usize::try_from(fill(all.as_mut_ptr(), all.capacity())) else { return vec![] };
            if got >= all.capacity() {
                cap = all.capacity() * 2;
                continue;
            }
            // SAFETY: the call filled `got` entries, fewer than the room it was given.
            unsafe { all.set_len(got) };
            break all
                .iter()
                // One with no device named has no bin.
                .filter(|f| f.f_mntfromname[0] != 0)
                // SAFETY: the names end with a NUL inside their arrays.
                .map(|f| unsafe {
                    (
                        PathBuf::from(std::ffi::OsStr::from_bytes(CStr::from_ptr(f.f_mntonname.as_ptr()).to_bytes())),
                        CStr::from_ptr(f.f_fstypename.as_ptr()).to_string_lossy().into_owned(),
                        CStr::from_ptr(f.f_mntfromname.as_ptr()).to_string_lossy().into_owned(),
                    )
                })
                .collect();
        }
    };
    #[cfg(any(target_os = "illumos", target_os = "solaris"))]
    return mnttab_table(&std::fs::read_to_string("/etc/mnttab").unwrap_or_default());
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "illumos", target_os = "solaris")))]
    vec![]
}

/// /etc/mnttab's lines as `mount_table` has them, without the file systems that are no place to
/// go (`PSEUDO`: a bin on a tmpfs or a loopback mount was never looked for on illumos).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
#[cfg_attr(not(any(target_os = "illumos", target_os = "solaris")), allow(dead_code))]
pub(crate) fn mnttab_table(text: &str) -> Vec<(PathBuf, String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, '\t');
            let (source, point, fstype, rest) = (f.next()?, f.next()?, f.next()?, f.next().unwrap_or_default());
            (point.starts_with('/') && !PSEUDO.contains(&fstype)).then(|| (PathBuf::from(point), fstype.to_string(), format!("{source} {rest}")))
        })
        .collect()
}

/// Every mounted file system, from mountinfo.
#[cfg(target_os = "linux")]
fn all_mounts() -> Vec<Mount> {
    mountinfo(&read_mountinfo()).collect()
}

/// Mounted devices as (device, part of it mounted, mount point).
#[cfg(target_os = "linux")]
fn mounts() -> Vec<(PathBuf, PathBuf, PathBuf)> {
    all_mounts()
        .into_iter()
        .filter(|m| m.source.starts_with("/dev/"))
        .map(|m| (m.source.into(), m.root, m.point))
        .collect()
}

/// What tells a file system without a device apart (a network share, tmpfs, FUSE, ZFS): what
/// is mounted and where, as it has no UUID. Never a UUID's shape.
#[cfg(target_os = "linux")]
fn share_id(m: &Mount) -> Option<String> {
    (!m.source.starts_with("/dev/")).then(|| format!("{} on {}", m.source, m.point.display()))
}

/// The mount `path` is on: the one with the longest mount point that holds it. An automount
/// point is not one: the share it mounts is, and while that is away, the disk around it.
#[cfg(target_os = "linux")]
fn holding(mounts: Vec<Mount>, path: &Path) -> Option<Mount> {
    mounts
        .into_iter()
        .filter(|m| m.fstype != "autofs" && path.starts_with(&m.point))
        .max_by_key(|m| m.point.as_os_str().len())
}

/// UUID -> device, from /dev/disk/by-uuid.
#[cfg(target_os = "linux")]
fn uuids() -> Vec<(String, PathBuf)> {
    std::fs::read_dir("/dev/disk/by-uuid")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            Some((
                e.file_name().into_string().ok()?,
                std::fs::canonicalize(e.path()).ok()?,
            ))
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn volume_of(path: &Path) -> Option<(String, PathBuf)> {
    let m = holding(all_mounts(), path)?;
    // GVFS holds every share under one mount that stays: known by its path only.
    if m.fstype == "fuse.gvfsd-fuse" {
        return None;
    }
    let inside = m.root.join(path.strip_prefix(&m.point).ok()?);
    // Not a device: taken as the disk around it, a folder on it unmounted would be gone (#1269).
    if let Some(id) = share_id(&m) {
        return Some((id, inside));
    }
    let device = std::fs::canonicalize(&m.source).ok()?;
    let (id, _) = uuids().into_iter().find(|(_, d)| *d == device)?;
    Some((id, inside))
}

#[cfg(target_os = "linux")]
fn locate_on(id: &str, inside: &Path) -> Option<PathBuf> {
    // A share is found only where it was mounted: by its path, as the docs say.
    if let Some(m) = all_mounts().into_iter().find(|m| share_id(m).as_deref() == Some(id)) {
        return under(&m.point, &m.root, inside);
    }
    let (_, device) = uuids().into_iter().find(|(u, _)| u == id)?;
    // The mount that holds the most of the path: the subvolume it is in.
    mounts()
        .into_iter()
        .filter(|(d, top, _)| {
            inside.starts_with(top) && std::fs::canonicalize(d).ok().as_ref() == Some(&device)
        })
        .max_by_key(|(_, top, point)| (top.as_os_str().len(), usize::MAX - point.as_os_str().len()))
        .and_then(|(_, top, point)| under(&point, &top, inside))
}

/// `diskutil info` of a path or volume, as (VolumeUUID, MountPoint).
#[cfg(target_os = "macos")]
fn diskutil(what: &Path) -> Option<(String, PathBuf)> {
    let out = crate::tools::command("diskutil")
        .arg("info")
        .arg("-plist")
        .arg(what)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let value = |key: &str| {
        text.split(&format!("<key>{key}</key>"))
            .nth(1)?
            .split("<string>")
            .nth(1)?
            .split("</string>")
            .next()
            .map(str::to_string)
    };
    Some((value("VolumeUUID")?, PathBuf::from(value("MountPoint")?)))
}

/// Whether `a` and `b` are the same folder or file, reached two ways. A firmlink is not a
/// link: a link of `/etc/synthetic.conf` (`/data` to a disk) does not count.
#[cfg(target_os = "macos")]
fn same(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Where the file system `path` is on is mounted, by statfs(2): `diskutil info` takes a mount
/// point or a disk, not any folder.
#[cfg(target_os = "macos")]
fn mount_of(path: &Path) -> Option<PathBuf> {
    use std::ffi::{CStr, CString};
    let c = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: `c` is a NUL-terminated path; statfs fills the zeroed struct it is given, and the
    // kernel ends the name with a NUL inside its array.
    unsafe {
        let mut st: libc::statfs = std::mem::zeroed();
        if libc::statfs(c.as_ptr(), &mut st) != 0 {
            return None;
        }
        Some(PathBuf::from(CStr::from_ptr(st.f_mntonname.as_ptr()).to_string_lossy().into_owned()))
    }
}

#[cfg(target_os = "macos")]
fn volume_of(path: &Path) -> Option<(String, PathBuf)> {
    let (id, point) = diskutil(&mount_of(path)?)?;
    let inside = match path.strip_prefix(&point) {
        Ok(rest) => Path::new("/").join(rest),
        // The Data volume, mounted at /System/Volumes/Data, is reached through firmlinks
        // (`/Users`, `/Applications`): the path is the same as its place on that volume.
        Err(_) => {
            let rest = path.strip_prefix("/").ok()?;
            same(&point.join(rest), path).then(|| path.to_path_buf())?
        }
    };
    Some((id, inside))
}

#[cfg(target_os = "macos")]
fn locate_on(id: &str, inside: &Path) -> Option<PathBuf> {
    let (_, point) = diskutil(Path::new(id))?;
    let at = (!point.as_os_str().is_empty())
        .then(|| under(&point, Path::new("/"), inside))
        .flatten()?;
    // Through its firmlink when there is one: the path the folder was read by.
    let firmlinked = Path::new("/").join(inside);
    Some(if point != Path::new("/") && same(&firmlinked, &at) { firmlinked } else { at })
}

/// The serial of the volume at a drive root such as `D:\`.
#[cfg(windows)]
fn serial(root: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    let mut serial = 0u32;
    let ok = unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    (ok != 0).then(|| format!("{serial:08X}"))
}

#[cfg(windows)]
fn volume_of(path: &Path) -> Option<(String, PathBuf)> {
    let std::path::Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let root = PathBuf::from(format!("{}\\", prefix.as_os_str().to_string_lossy()));
    Some((
        serial(&root)?,
        Path::new("\\").join(path.strip_prefix(&root).ok()?),
    ))
}

#[cfg(windows)]
fn locate_on(id: &str, inside: &Path) -> Option<PathBuf> {
    let root = (b'A'..=b'Z')
        .map(|l| PathBuf::from(format!("{}:\\", l as char)))
        .find(|root| root.exists() && serial(root).as_deref() == Some(id))?;
    under(&root, Path::new("\\"), inside)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn volume_of(_: &Path) -> Option<(String, PathBuf)> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn locate_on(_: &str, _: &Path) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A share, tmpfs or FUSE mount is told by what is mounted where, not taken for the disk
    /// around it: unmounted, a folder read on it is away, not gone (#1269).
    #[cfg(target_os = "linux")]
    #[test]
    fn mounts_without_a_device_are_told_apart() {
        let text = "1 0 8:2 / / rw - ext4 /dev/sda2 rw\n\
                    2 1 0:40 / /mnt/share rw - nfs4 nas:/export rw\n\
                    3 1 0:41 /sub /mnt/bound rw - tmpfs tmpfs rw\n\
                    4 1 0:42 / /mnt/auto rw - autofs systemd-1 rw\n";
        let at = |p: &str| holding(mountinfo(text.as_bytes()).collect(), Path::new(p));
        let share = at("/mnt/share/papers").unwrap();
        assert_eq!(share_id(&share).as_deref(), Some("nas:/export on /mnt/share"));
        assert_eq!(under(&share.point, &share.root, Path::new("/papers")), Some(PathBuf::from("/mnt/share/papers")));
        assert_eq!(share_id(&at("/mnt/bound/x").unwrap()).as_deref(), Some("tmpfs on /mnt/bound"));
        assert_eq!(share_id(&at("/home/a").unwrap()), None, "a device: its UUID tells it");
        assert_eq!(at("/mnt/sharex").unwrap().point, Path::new("/"));
        assert_eq!(at("/mnt/auto/x").unwrap().point, Path::new("/"), "an automount point, its share away");
        // The temporary folder, when it is on such a mount: told so, and found again there.
        let here = std::env::temp_dir();
        if let Some(id) = holding(all_mounts(), &here).as_ref().and_then(share_id) {
            let (got, inside) = volume(&here).unwrap();
            assert_eq!((got.as_str(), locate(&id, &inside)), (id.as_str(), Some(here.clone())));
        }
    }

    /// The mount holding a path: the line of statx's id, or without one the one on top (a tmpfs
    /// over a disk's /home, as in a sandbox), tmpfs and network mounts kept in.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_mount_holding_a_path_is_the_kernels_or_the_one_on_top() {
        let text = "21 1 259:2 / / rw - btrfs /dev/nvme0n1p2 rw,ssd\n\
                    30 21 259:2 /@home /home rw - btrfs /dev/nvme0n1p2 rw,ssd\n\
                    40 30 0:50 / /home rw - tmpfs tmpfs rw,size=32g\n\
                    41 40 0:51 / /home/demo rw - tmpfs tmpfs rw\n\
                    50 21 0:60 / /mnt/nas rw - nfs4 nas:/export rw\n";
        let at = |p: &str, id| mount_holding(text.as_bytes(), Path::new(p), id).map(|m| (m.fstype, m.point, m.options));
        let m = |t: &str, p: &str, o: &str| Some((t.to_string(), PathBuf::from(p), o.to_string()));
        assert_eq!(at("/home/u", None), m("tmpfs", "/home", "rw,size=32g"), "the tmpfs on top, not the disk under it");
        assert_eq!(at("/home/demo/x", None), m("tmpfs", "/home/demo", "rw"));
        assert_eq!(at("/mnt/nas/a", None), m("nfs4", "/mnt/nas", "rw"));
        assert_eq!(at("/etc", None), m("btrfs", "/", "rw,ssd"));
        assert_eq!(at("/home/u", Some(30)), m("btrfs", "/home", "rw,ssd"), "the kernel's answer wins");
        assert_eq!(at("/x", Some(99)), None);
        // This machine: the kernel's id names a line of its own mountinfo.
        let here = std::env::temp_dir();
        if let Some(id) = mount_id(&here) {
            assert!(mount_holding(&read_mountinfo(), &here, Some(id)).is_some());
        }
        assert!(drive_holding(&here).is_some_and(|(d, _)| d.total > 0));
    }

    #[test]
    fn mountinfo_fields_are_unescaped() {
        let text = "36 25 0:32 /@home /home/a\\040b\\012c rw - btrfs /dev/sda2 rw\nbroken line\n";
        let m: Vec<_> = mountinfo(text.as_bytes()).collect();
        assert_eq!(m.len(), 1);
        assert_eq!(
            (
                m[0].root.as_path(),
                m[0].point.as_path(),
                m[0].fstype.as_str(),
                m[0].source.as_str()
            ),
            (
                Path::new("/@home"),
                Path::new("/home/a b\nc"),
                "btrfs",
                "/dev/sda2"
            )
        );
        // A backslash written as `\134` stays one, before what would read as an escape.
        let m: Vec<_> = mountinfo(b"1 0 8:2 / /mnt/a\\134040b rw - ext4 /dev/sda3 rw\n").collect();
        assert_eq!(m[0].point, Path::new("/mnt/a\\040b"));
        // Any octal escape the kernel writes is undone (`#` as `\043` in a share's source); a
        // backslash before anything else stays as it is.
        let m: Vec<_> = mountinfo(b"1 0 0:40 / /mnt/x\\ rw - cifs //nas/c\\043 rw\n2 0 0:41 / /mnt/\\9\\400 rw - nfs a rw\n").collect();
        assert_eq!((m[0].point.as_path(), m[0].source.as_str()), (Path::new("/mnt/x\\"), "//nas/c#"));
        assert_eq!(m[1].point, Path::new("/mnt/\\9\\400"));
    }

    /// A mount point that is not UTF-8 (a Latin-1 name) is read with its bytes, and the mounts
    /// around it are all there: one odd line once hid every mount (#1317).
    #[test]
    #[cfg(unix)]
    fn a_mount_point_that_is_not_utf8_hides_nothing() {
        use std::os::unix::ffi::OsStrExt;
        let text = b"1 0 8:2 / / rw - ext4 /dev/sda2 rw\n2 1 8:17 / /mnt/\xe9t\xe9\\040x rw - vfat /dev/sdb1 rw\n3 1 0:40 / /mnt/share rw - nfs4 nas:/\xe9 rw\n";
        let m: Vec<_> = mountinfo(text).collect();
        assert_eq!(m.len(), 3);
        assert_eq!(m[1].point.as_os_str().as_bytes(), b"/mnt/\xe9t\xe9 x");
        assert_eq!(m[1].source, "/dev/sdb1");
        assert_eq!((m[2].point.as_path(), m[2].source.as_str()), (Path::new("/mnt/share"), "nas:/\u{fffd}"));
    }

    #[test]
    fn drives_are_named_once_each_without_system_mounts() {
        let d = |device: &str, mount: &str, total: u64| Drive {
            label: String::new(),
            device: device.into(),
            mount: PathBuf::from(mount),
            total,
            free: 1,
            removable: false,
            fstype: "ext4".into(),
        };
        let unix = named(
            vec![
                d("/dev/sda2", "/home", 9),
                d("/dev/sda2", "/", 9),
                d("/dev/sda1", "/boot/efi", 9),
                d("/dev/sdb1", "/run/media/me/USB", 9),
                d("none", "/mnt/empty", 0),
            ],
            false,
        );
        let names: Vec<(&str, &Path)> = unix
            .iter()
            .map(|d| (d.label.as_str(), d.mount.as_path()))
            .collect();
        assert_eq!(
            names,
            [
                (crate::t!("place.system").as_str(), Path::new("/")),
                ("USB", Path::new("/run/media/me/USB"))
            ]
        );
        // On Windows each drive is its letter and label, and two may share a label.
        let win = named(
            vec![
                d("Windows", "C:\\", 9),
                d("", "D:\\", 9),
                d("Windows", "E:\\", 9),
            ],
            true,
        );
        let names: Vec<&str> = win.iter().map(|d| d.label.as_str()).collect();
        assert_eq!(names, ["C: Windows", "D:", "E: Windows"]);
    }

    #[test]
    fn drives_leave_out_system_app_and_snapshot_mounts() {
        // `/proc/self/mountinfo` as a desktop with an AppImage, a snap, Flatpak and Docker has it.
        let info = r"29 1 259:2 / / rw,relatime - btrfs /dev/nvme0n1p2 rw
30 29 259:1 / /boot/efi rw - vfat /dev/nvme0n1p1 rw
31 29 259:2 /@home /home rw - btrfs /dev/nvme0n1p2 rw
40 29 7:3 / /snap/firefox/4848 ro - squashfs /dev/loop3 ro
41 29 0:60 / /var/lib/docker/overlay2/abc/merged rw - overlay overlay rw
50 29 0:53 / /run/user/1000/doc rw - fuse.portal portal rw
51 29 0:56 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw
60 29 0:70 / /tmp/.mount_coxswaDnLNBP ro - fuse.coxswain-2.8.2-x86_64.AppImage /opt/homebrew/coxswain.AppImage ro
61 29 0:71 / /home/me/.cache/.mount_Obsidi ro - fuse.Obsidian.AppImage Obsidian ro
70 29 8:17 / /run/media/me/USB rw - vfat /dev/sdb1 rw
71 29 0:80 / /mnt/nas rw - cifs //nas/share rw
72 29 0:81 / /home/me/Google\040Drive rw - fuse.rclone gdrive: rw
73 29 0:82 / /tank/home rw - zfs tank/home rw
74 29 0:83 / /tank/home/.zfs/snapshot/daily ro - zfs tank/home@daily ro
75 29 8:33 / /mnt/.mount_backup rw - ext4 /dev/sdc1 rw";
        let shown: Vec<&str> = info
            .lines()
            .filter_map(|l| {
                let (left, right) = l.split_once(" - ")?;
                let point = left.split(' ').nth(4)?;
                (!hidden_mount(Path::new(point), right.split(' ').next()?)).then_some(point)
            })
            .collect();
        assert_eq!(
            shown,
            [
                "/",
                "/home",
                "/run/media/me/USB",
                "/mnt/nas",
                r"/home/me/Google\040Drive",
                "/tank/home",
                "/mnt/.mount_backup"
            ]
        );
    }

    #[test]
    fn appimage_mounts_are_found_in_the_temporary_folder() {
        assert!(appimage_mount(Path::new("/tmp/.mount_coxswaDnLNBP"), true));
        assert!(appimage_mount(
            &std::env::temp_dir().join(".mount_Obsidi"),
            true
        ));
        assert!(!appimage_mount(Path::new("/home/me/.mount_notes"), true));
        assert!(appimage_mount(Path::new("/home/me/.mount_notes"), false));
        assert!(!appimage_mount(Path::new("/tmp/mount_x"), false));
    }

    #[test]
    fn machine_knows_its_disks() {
        // Wherever the tests run, a folder on a real disk is found again by its disk.
        for dir in [std::env::temp_dir(), std::env::current_dir().unwrap()] {
            if let Some((id, inside)) = volume(&dir) {
                assert_eq!(
                    locate(&id, &inside).as_deref(),
                    Some(dir.as_path()),
                    "{id} {inside:?}"
                );
            }
        }
        // A folder in the home folder, on the Data volume through a firmlink, has its disk
        // (#1148): a deleted one is then told from one on a disk that is not plugged in. Only
        // where the tests run under /Users: Nix's build sandbox is on its own /nix volume and
        // cannot run diskutil.
        #[cfg(target_os = "macos")]
        if std::env::current_dir().unwrap().starts_with("/Users") {
            let here = std::env::current_dir().unwrap();
            let point = mount_of(&here);
            assert!(volume(&here).is_some(), "{here:?} on {point:?}: {:?}", point.as_deref().and_then(diskutil));
        }
        assert_eq!(locate("no-such-disk", Path::new("/")), None);
        assert_eq!(
            under(
                Path::new("/run/media/me/Backup"),
                Path::new("/"),
                Path::new("/Photos")
            ),
            Some(PathBuf::from("/run/media/me/Backup/Photos"))
        );
        assert_eq!(
            under(
                Path::new("/home"),
                Path::new("/@home"),
                Path::new("/@home/me")
            ),
            Some(PathBuf::from("/home/me"))
        );
        assert_eq!(
            under(Path::new("/home"), Path::new("/@home"), Path::new("/@/etc")),
            None
        );
        let _ = on_battery();
    }

    #[test]
    #[cfg(any(
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "illumos",
        target_os = "solaris"
    ))]
    fn machine_lists_the_mounted_file_systems() {
        let all = mounted();
        let root = all.iter().find(|m| m.mount == Path::new("/"));
        assert!(
            root.is_some_and(|m| m.total > 0 && m.free <= m.total),
            "{all:?}"
        );
        // Free blocks, as df counts them: not free inodes.
        // SAFETY: statvfs fills the zeroed struct it is given.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::statvfs(c"/".as_ptr(), &mut st) }, 0);
        #[allow(clippy::unnecessary_cast)]
        let df = st.f_bavail as u64 * st.f_frsize as u64;
        let free = root.unwrap().free;
        assert!(
            free.abs_diff(df) <= df / 20 + (64 << 20),
            "{free} against df's {df}"
        );
        assert!(
            all.iter().all(|m| !PSEUDO.contains(&m.fstype.as_str())),
            "{all:?}"
        );
    }

    /// The bins' mount points hold `/` and every mount the sidebar shows (NetBSD's first count
    /// of them was 0, so no disk there had a bin of its own).
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn mount_points_hold_the_root_and_every_mount() {
        // The sidebar's list (getmntinfo) first: a mount made between the two is in both.
        #[cfg(not(target_os = "linux"))]
        let shown = mounted();
        let points: Vec<PathBuf> = mount_table().into_iter().map(|(p, ..)| p).collect();
        assert!(points.iter().any(|p| p == Path::new("/")), "{points:?}");
        #[cfg(not(target_os = "linux"))]
        assert!(shown.iter().all(|m| m.device.is_empty() || points.contains(&m.mount)), "{points:?}");
    }

    #[test]
    fn machine_reads_illumos_mnttab() {
        let text = "rpool/ROOT/omnios\t/\tzfs\tdev=4010002\t1700000000\n/devices\t/devices\tdevfs\tdev=8880000\t1700000000\nrpool/export/home\t/export/home dir\tzfs\trw\t1700000001\n";
        let m = parse_mnttab(text);
        assert_eq!(m.len(), 3);
        assert_eq!(
            (
                m[0].device.as_str(),
                m[0].mount.as_path(),
                m[0].fstype.as_str()
            ),
            ("rpool/ROOT/omnios", Path::new("/"), "zfs")
        );
        assert_eq!(
            m[2].mount,
            Path::new("/export/home dir"),
            "spaces stay: the fields are split by tabs"
        );
        assert!(PSEUDO.contains(&m[1].fstype.as_str()));
        // The bins' table: no kernel file system, and a share remounted at its place told from
        // the one before it.
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
        {
            let table = |time: &str| mnttab_table(&format!("{text}nas:/vol\t/mnt/nas\tnfs\trw,vers=4,dev=8c40001\t{time}\n"));
            let (before, after) = (table("1700000002"), table("1700000003"));
            assert_eq!(before.iter().map(|m| (m.0.as_path(), m.1.as_str())).collect::<Vec<_>>(), [(Path::new("/"), "zfs"), (Path::new("/export/home dir"), "zfs"), (Path::new("/mnt/nas"), "nfs")]);
            assert_eq!(before[..2], after[..2]);
            assert_ne!(before[2].2, after[2].2);
            // The share, and only it, is looked at under a time limit.
            let (near, far) = crate::bin::fd::split_far(crate::bin::fd::bin_tops(before));
            assert_eq!(near, ["/", "/export/home dir"].map(PathBuf::from));
            assert_eq!(far.into_iter().map(|f| f.0).collect::<Vec<_>>(), [PathBuf::from("/mnt/nas")]);
        }
    }

    // From the NetBSD Guide, chapter 11 (Power management), on battery:
    // https://www.netbsd.org/docs/guide/en/chap-power.html
    const ENVSTAT_GUIDE: &str =
        "                      Current  CritMax  WarnMax  WarnMin  CritMin  Unit
[acpiacad0]
         connected:     FALSE
[acpibat0]
           present:      TRUE
    design voltage:    11.100                                         V
           voltage:    12.270                                         V
        design cap:    23.200                                        Wh
     last full cap:    16.940                                        Wh
            charge:    16.770                      5.000%   1.181%   Wh (99.00%)
       charge rate:       N/A
    discharge rate:       N/A
          charging:     FALSE
      charge state:    NORMAL
[acpitz0]
       temperature:    48.000  128.000
";

    // current-users, 2012-10-10, "heat problem on my laptop", on mains:
    // https://mail-index.netbsd.org/current-users/2012/10/10/msg021237.html
    const ENVSTAT_MAINS: &str = "[acpiacad0]
                        connected:      TRUE
[acpibat0]
                          present:      TRUE
                   design voltage:    10.800              V
                          voltage:    12.579              V
                       design cap:     5.100             Ah
                    last full cap:     5.088             Ah
                         charging:      TRUE
                     charge state:    NORMAL
";

    // netbsd-bugs, PR port-i386/37861 (2008), two batteries, the second absent, from envstat
    // before NetBSD 5, which said ON and OFF:
    // https://mail-index.netbsd.org/netbsd-bugs/2008/01/24/msg000772.html
    const ENVSTAT_TWO_BATTERIES: &str = "[acpiacad0]
  connected:         ON
[acpibat0]
         present:         ON
      design cap:      4.086 Ah
          charge:      4.086 Ah (100.00%)
        charging:        OFF
    charge state:     NORMAL
[acpibat1]
         present:        OFF
      design cap:      0.000 Wh
          charge:        N/A
        charging:        N/A
    charge state:    UNKNOWN
[acpitz0]
     temperature:     50.000 degC
";

    #[test]
    fn machine_reads_netbsd_envstat() {
        assert!(ac_unplugged(ENVSTAT_GUIDE));
        assert!(!ac_unplugged(ENVSTAT_MAINS));
        assert!(
            !ac_unplugged(ENVSTAT_TWO_BATTERIES),
            "ON is connected; acpibat1's OFF is not the adapter's"
        );
        assert!(ac_unplugged(
            &ENVSTAT_TWO_BATTERIES.replacen("ON", "OFF", 1)
        ));
        // A second battery after an unplugged adapter.
        assert!(ac_unplugged(&format!(
            "{ENVSTAT_GUIDE}[acpibat1]\n           present:      TRUE\n"
        )));
        // No adapter (a desktop): never on battery, though a battery says FALSE.
        assert!(!ac_unplugged(
            &ENVSTAT_GUIDE.replace("[acpiacad0]\n         connected:     FALSE\n", "")
        ));
        assert!(!ac_unplugged(""));
    }

    // `sysctl -n` prints the bare value. FreeBSD's acpi(4): "hw.acpi.acline: AC line state (1 means
    // online, 0 means on battery power)", https://man.freebsd.org/cgi/man.cgi?query=acpi&sektion=4.
    // OpenBSD's sysctl(2): "HW_POWER (hw.power) Machine has wall-power", https://man.openbsd.org/sysctl.2;
    // the kernel starts it at 1 (`int hw_power = 1;`),
    // https://github.com/openbsd/src/blob/master/sys/kern/kern_sysctl.c.
    #[test]
    fn machine_reads_bsd_sysctl_power() {
        assert!(sysctl_zero(b"0\n"));
        assert!(!sysctl_zero(b"1\n"));
        assert!(!sysctl_zero(b""), "no such variable: on mains");
    }

    // illumos acpi_drv: kstat acpi_drv:0:power, statistic "system power" (SYSTEM_POWER), set to
    // "AC" or "battery", next to "supported_battery_count":
    // https://github.com/illumos/illumos-gate/blob/master/usr/src/uts/common/sys/acpi_drv.h and
    // .../usr/src/uts/i86pc/io/acpi_drv/acpi_drv.c; `kstat -p` prints module:instance:name:statistic,
    // a tab and the value, https://illumos.org/man/8/kstat.
    const KSTAT_POWER: &str = "acpi_drv:0:power:class\tmisc
acpi_drv:0:power:crtime\t52.917388634
acpi_drv:0:power:snaptime\t4031.590476186
acpi_drv:0:power:supported_battery_count\t1
acpi_drv:0:power:system power\tbattery
";

    #[test]
    fn machine_reads_illumos_kstat() {
        assert!(kstat_on_battery(KSTAT_POWER));
        assert!(!kstat_on_battery(&KSTAT_POWER.replace("\tbattery", "\tAC")));
        assert!(!kstat_on_battery(""), "a server has no acpi_drv kstat");
    }
}
