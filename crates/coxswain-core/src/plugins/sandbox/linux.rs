//! Linux: Landlock holds the disk to reading the program's folder and the system's libraries,
//! and a seccomp filter allows only the calls a program needs (`filter`), which refuses sockets,
//! new processes and programs, reach into other processes, and what Landlock does not cover
//! (a file's mode, owner, times and extended attributes, truncating by path, watching files). Both are made before the fork (`Prepared::new`), and the child only turns them on
//! (`enter`), with calls that are safe between fork and exec.

use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

// Landlock's rights on files (`linux/landlock.h`).
const EXECUTE: u64 = 1;
const WRITE_FILE: u64 = 1 << 1;
const READ_FILE: u64 = 1 << 2;
const READ_DIR: u64 = 1 << 3;
/// `landlock_create_ruleset`'s flag that asks for the ABI version.
const VERSION: u32 = 1;
const RULE_PATH_BENEATH: u32 = 1;
/// The scopes of ABI 6: abstract Unix sockets and signals to processes outside the sandbox.
const SCOPED: u64 = 0b11;

#[repr(C)]
struct RulesetAttr {
    handled_fs: u64,
    handled_net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathBeneath {
    allowed: u64,
    parent_fd: i32,
}

/// What the program may read besides its own folder: the system's programs and libraries, and
/// the few files a loader and a runtime open. Those not on this system are left out. Not
/// `/dev/zero`: a shared map of it is shared memory, which no limit of the process counts
/// (#1826), read-only too, as a read of such a map fills it.
const SYSTEM: &[&str] = &["/usr", "/lib", "/lib64", "/lib32", "/bin", "/sbin", "/nix/store", "/etc/ld.so.cache", "/etc/localtime", "/dev/null", "/dev/urandom"];

fn abi() -> io::Result<i64> {
    // SAFETY: a null attribute with the version flag only reads nothing.
    let v = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<RulesetAttr>(), 0usize, VERSION) };
    if v < 0 { Err(io::Error::last_os_error()) } else { Ok(v) }
}

/// Landlock's first ABI that refuses truncating a file (Linux 6.2): below it a program could
/// truncate a file of the user's it may not even read (`open` with `O_TRUNC`).
const MIN_ABI: i64 = 3;

pub(super) fn ready() -> Result<(), String> {
    let abi = abi().map_err(|e| format!("this Linux has no Landlock ({e})"))?;
    if abi < MIN_ABI {
        return Err(format!("this Linux's Landlock is too old (ABI {abi}, at least {MIN_ABI} needed)"));
    }
    if ARCH.is_none() {
        return Err("no seccomp filter for this processor".into());
    }
    // SAFETY: PR_GET_SECCOMP takes no arguments.
    if unsafe { libc::prctl(libc::PR_GET_SECCOMP) } < 0 {
        return Err(format!("this Linux has no seccomp ({})", io::Error::last_os_error()));
    }
    Ok(())
}

/// A sandbox made, to be entered by one child.
pub(crate) struct Prepared {
    ruleset: OwnedFd,
    filter: Vec<libc::sock_filter>,
    /// The filter's instructions that compare with the child's own process ID, filled in by it.
    pid_at: Vec<usize>,
}

impl Prepared {
    /// The sandbox for a program in `dir`, started from the open file `fd`.
    pub(crate) fn new(dir: &Path, fd: RawFd) -> io::Result<Prepared> {
        let abi = abi()?;
        if abi < MIN_ABI {
            return Err(io::Error::other(format!("Landlock ABI {abi}, at least {MIN_ABI} needed")));
        }
        let mut handled = (1u64 << 13) - 1;
        for (since, bit) in [(2, 13), (3, 14), (5, 15)] {
            if abi >= since {
                handled |= 1 << bit;
            }
        }
        // No network rule and no scope it does not know: what it does not handle the filter
        // refuses anyway (sockets), or it is missing only on older kernels (scopes).
        let attr = RulesetAttr { handled_fs: handled, handled_net: if abi >= 4 { 0b11 } else { 0 }, scoped: if abi >= 6 { SCOPED } else { 0 } };
        // SAFETY: the attribute is ours and its size is given.
        let fd_rules = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &raw const attr, std::mem::size_of::<RulesetAttr>(), 0u32) };
        if fd_rules < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel just made this handle (with O_CLOEXEC), and it is ours alone.
        let ruleset = unsafe { OwnedFd::from_raw_fd(fd_rules as RawFd) };
        // Run, from the disk, nothing but the program itself and its loader (`PT_INTERP`), each
        // a file: any other file's exec is refused here, whichever the filter lets by
        // (`execveat` of an absolute path, say). What it can still exec (its loader on another
        // system program, which it could read and map anyway) runs under the same sandbox,
        // which an exec keeps.
        let read = READ_FILE | READ_DIR;
        allow(&ruleset, dir, read)?;
        allow_fd(&ruleset, fd, EXECUTE | READ_FILE)?;
        if let Some(l) = loader_of(fd)? {
            allow_fd(&ruleset, l.as_raw_fd(), EXECUTE | READ_FILE)?;
        }
        for p in SYSTEM {
            let p = Path::new(p);
            let rights = if p.starts_with("/dev") { READ_FILE | WRITE_FILE } else { read };
            match allow(&ruleset, p, rights) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                other => other?,
            }
        }
        let (filter, pid_at) = filter(fd).ok_or_else(|| io::Error::other("no seccomp filter for this processor"))?;
        Ok(Prepared { ruleset, filter, pid_at })
    }

    /// In the child, between fork and exec: the sandbox on, for good. Only system calls, no
    /// allocation.
    pub(crate) fn enter(&mut self) -> io::Result<()> {
        // SAFETY: getpid, prctl and the Landlock call take plain numbers and our own handle;
        // the filter is ours, and only its compared values change.
        unsafe {
            let pid = libc::getpid() as u32;
            for &i in &self.pid_at {
                self.filter[i].k = pid;
            }
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, self.ruleset.as_raw_fd(), 0u32) != 0 {
                return Err(io::Error::last_os_error());
            }
            let prog = libc::sock_fprog { len: self.filter.len() as u16, filter: self.filter.as_mut_ptr() };
            if libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &raw const prog) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// `path` and what lies beneath it readable with `rights` (a file's rights only, on a file).
fn allow(ruleset: &OwnedFd, path: &Path, rights: u64) -> io::Result<()> {
    let f = std::fs::File::options().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC).open(path)?;
    let rights = if f.metadata()?.is_dir() { rights } else { rights & !READ_DIR };
    allow_fd(ruleset, f.as_raw_fd(), rights)
}

/// `rights` on the file or folder open as `fd`.
fn allow_fd(ruleset: &OwnedFd, fd: RawFd, rights: u64) -> io::Result<()> {
    let rule = PathBeneath { allowed: rights, parent_fd: fd };
    // SAFETY: our ruleset, and a rule that names our own open handle.
    if unsafe { libc::syscall(libc::SYS_landlock_add_rule, ruleset.as_raw_fd(), RULE_PATH_BENEATH, &raw const rule, 0u32) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

use std::os::unix::fs::OpenOptionsExt as _;

/// Where a program's loader may be: what the system installs, never a folder of the user's.
const LOADERS: &[&str] = &["/lib", "/lib64", "/usr/lib", "/usr/lib64", "/nix/store"];

/// The loader the kernel runs the program open as `fd` with, opened: none for a static
/// program. Refused: a `#!` script (its interpreter is named by the script, so the sandbox would
/// grant what the script asks; trusted, it runs unsandboxed), and a loader that is not a plain
/// file under `LOADERS` once its links are followed. Read with `pread`, so `fd`'s offset stays.
fn loader_of(fd: RawFd) -> io::Result<Option<OwnedFd>> {
    use std::os::unix::fs::FileExt as _;
    // SAFETY: borrowed only for these reads, never closed here.
    let file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
    let mut head = [0u8; 2];
    if file.read_at(&mut head, 0)? == 2 && &head == b"#!" {
        return Err(io::Error::other("a script (#!) cannot run in the sandbox; trusted, it runs without one"));
    }
    let Some(named) = loader(&file) else { return Ok(None) };
    let refused = || io::Error::other(format!("its loader {} is not a file of the system's", named.display()));
    if !named.is_absolute() {
        return Err(refused());
    }
    let real = std::fs::canonicalize(&named).map_err(|_| refused())?;
    if !LOADERS.iter().any(|r| real.starts_with(r)) {
        return Err(refused());
    }
    // Not through a link, never waiting on a FIFO; then a plain file, or nothing is granted.
    let f = std::fs::File::options().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC).open(&real).map_err(|_| refused())?;
    if !f.metadata()?.file_type().is_file() {
        return Err(refused());
    }
    Ok(Some(OwnedFd::from(f)))
}

/// An ELF 64 file's `PT_INTERP`, little-endian as both processors here are.
fn loader(f: &std::fs::File) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::FileExt as _;
    let mut h = [0u8; 64];
    f.read_exact_at(&mut h, 0).ok()?;
    if &h[..4] != b"\x7fELF" || h[4] != 2 || h[5] != 1 {
        return None;
    }
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u64;
    let u64_at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap_or_default());
    let (phoff, size, count) = (u64_at(&h, 0x20), u16_at(&h, 0x36), u16_at(&h, 0x38));
    if size < 56 {
        return None;
    }
    for i in 0..count.min(64) {
        let mut ph = [0u8; 56];
        f.read_exact_at(&mut ph, phoff.checked_add(i * size)?).ok()?;
        if u32::from_le_bytes([ph[0], ph[1], ph[2], ph[3]]) == 3 {
            let (at, len) = (u64_at(&ph, 8), u64_at(&ph, 0x20));
            if len == 0 || len > 4096 {
                return None;
            }
            let mut name = vec![0u8; len as usize];
            f.read_exact_at(&mut name, at).ok()?;
            let name = name.split(|&b| b == 0).next()?;
            return Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(name)));
        }
    }
    None
}

// The filter, as `linux/filter.h` and `linux/seccomp.h` spell it.
const LD_W_ABS: u16 = 0x20;
const JEQ: u16 = 0x15;
const JGE: u16 = 0x35;
const JSET: u16 = 0x45;
const AND: u16 = 0x54;
const RET: u16 = 0x06;
const ALLOW: u32 = 0x7fff_0000;
const ERRNO: u32 = 0x0005_0000;
const KILL_PROCESS: u32 = 0x8000_0000;
/// Offsets in `seccomp_data`: the call's number, the processor, the arguments' low halves.
const NR: u32 = 0;
const ARCH_AT: u32 = 4;
const fn arg(i: u32) -> u32 {
    16 + 8 * i
}
const AT_EMPTY_PATH: u32 = 0x1000;
const CLONE_THREAD: u32 = 0x0001_0000;
/// `prctl`'s options a program may use: on its name (`PR_SET_NAME`, `PR_GET_NAME`), a memory
/// area's name (`PR_SET_VMA`), and reading its own state (`PR_GET_DUMPABLE`, `PR_GET_PDEATHSIG`,
/// `PR_GET_SECCOMP`, `PR_CAPBSET_READ`, `PR_GET_NO_NEW_PRIVS`, `PR_GET_THP_DISABLE`,
/// `PR_GET_TIMERSLACK`), and asking no new rights (`PR_SET_NO_NEW_PRIVS`).
const PRCTL: [u32; 11] = [15, 16, 0x5356_4d41, 3, 2, 21, 23, 39, 42, 30, 38];

/// A rule's body: allowed when its argument `at` (the low half) is one of `ok`.
fn one_of(at: u32, ok: &[u32]) -> Vec<libc::sock_filter> {
    let n = ok.len();
    let mut b = vec![op(LD_W_ABS, arg(at))];
    for (i, k) in ok.iter().enumerate() {
        b.push(jump(JEQ, *k, (n - i) as u8, 0));
    }
    b.extend([op(RET, ERRNO | libc::EPERM as u32), op(RET, ALLOW)]);
    b
}

/// The `fcntl` commands the C library has no name for here (the same on every processor).
const F_SETSIG: libc::c_int = 10;
const F_SETOWN_EX: libc::c_int = 15;
/// Stands for the child's process ID until it fills it in.
const PID: u32 = u32::MAX;

#[cfg(target_arch = "x86_64")]
const ARCH: Option<u32> = Some(0xC000_003E);
#[cfg(target_arch = "aarch64")]
const ARCH: Option<u32> = Some(0xC000_00B7);
#[cfg(target_arch = "riscv64")]
const ARCH: Option<u32> = Some(0xC000_00F3);
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "riscv64")))]
const ARCH: Option<u32> = None;

fn op(code: u16, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt: 0, jf: 0, k }
}

fn jump(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

/// The seccomp filter, and where it compares with the process's own ID: an allowlist. Every
/// call not named here is refused with `EPERM`, the calls Linux adds later too.
///
/// What is allowed was measured (by tracing) on the sample, a plain C program (dynamic and
/// static glibc), a Go program and a Rust program, each with threads, reading stdin, a file of
/// its own folder, sleeping and allocating, then widened only by those calls' close relatives
/// (`readv` beside `read`, `ppoll` beside `poll`). Some are allowed only so far:
///
/// - `clone` only with `CLONE_THREAD`: threads, no process; `clone3`, whose flags a filter
///   cannot read, answers as unknown, so the C library falls back to `clone`;
/// - `execveat` only on the handle number it was started from, with `AT_EMPTY_PATH`
///   (Coxswain's own exec; what else may run is Landlock's to say, `Prepared::new`);
/// - `mmap` of anonymous memory private only, and never growing down: a shared anonymous map is
///   shared memory, and a map that grows down is stack, neither of which `RLIMIT_DATA` counts
///   (#1826);
/// - `socketpair` of `AF_UNIX` and `SOCK_STREAM` alone, `sendto` to no address: no socket
///   reaches anything, and no other family's module is loaded;
/// - signals, scheduling and limits for itself only;
/// - `fcntl` without the commands that aim `SIGIO` or `SIGURG` at another process (`F_SETOWN`,
///   `F_SETOWN_EX`, `F_SETSIG`, `F_SETLEASE`);
/// - `ioctl` with the few commands a runtime asks of a pipe or a terminal alone (`FIONREAD`,
///   `FIONBIO`, `FIOCLEX`, `FIONCLEX`, `TCGETS`, `TIOCGWINSZ`): no file system's own, which change
///   a file's flags on a handle opened to read;
/// - `prctl` with the options a runtime uses on itself (its name, a memory area's name, reading
///   its state), never `PR_SET_PDEATHSIG`, which would let it outlive Coxswain.
///
/// Left out, among all else: changing a file's mode, owner, times or extended attributes,
/// truncating by path, reading extended attributes, watching files (`inotify`, `fanotify`),
/// `socket`, `connect`, `bind`, `sendmsg`, `execve`, `fork`, `ptrace`, `io_uring`, mounts and
/// namespaces. A `stat` of a path stays allowed (every runtime needs it, and a filter cannot read
/// the path), so a program can learn whether a file outside its folder exists, and its size and
/// times, but not its contents.
fn filter(fd: RawFd) -> Option<(Vec<libc::sock_filter>, Vec<usize>)> {
    let arch = ARCH?;
    let eperm = ERRNO | libc::EPERM as u32;
    let mut f = vec![op(LD_W_ABS, ARCH_AT), jump(JEQ, arch, 1, 0), op(RET, KILL_PROCESS)];
    let mut pid_at = Vec::new();
    // x86-64's x32 calls (numbers from 2^30) are a second table of every call: none of them.
    #[cfg(target_arch = "x86_64")]
    f.extend([op(LD_W_ABS, NR), jump(JGE, 0x4000_0000, 0, 1), op(RET, eperm)]);
    let mut rule = |f: &mut Vec<libc::sock_filter>, nr: libc::c_long, body: &[libc::sock_filter]| {
        f.push(op(LD_W_ABS, NR));
        f.push(jump(JEQ, nr as u32, 0, body.len() as u8));
        let at = f.len();
        for (i, b) in body.iter().enumerate() {
            if b.k == PID && b.code == JEQ {
                pid_at.push(at + i);
            }
        }
        f.extend_from_slice(body);
    };
    rule(&mut f, libc::SYS_clone3, &[op(RET, ERRNO | libc::ENOSYS as u32)]);
    rule(&mut f, libc::SYS_clone, &[op(LD_W_ABS, arg(0)), jump(JSET, CLONE_THREAD, 0, 1), op(RET, ALLOW), op(RET, eperm)]);
    rule(
        &mut f,
        libc::SYS_execveat,
        &[op(LD_W_ABS, arg(0)), jump(JEQ, fd as u32, 0, 3), op(LD_W_ABS, arg(4)), jump(JEQ, AT_EMPTY_PATH, 0, 1), op(RET, ALLOW), op(RET, eperm)],
    );
    // A pair of stream sockets alone (its type's low bits; the rest are flags).
    rule(
        &mut f,
        libc::SYS_socketpair,
        &[op(LD_W_ABS, arg(0)), jump(JEQ, libc::AF_UNIX as u32, 0, 3), op(LD_W_ABS, arg(1)), op(AND, 0xf), jump(JEQ, libc::SOCK_STREAM as u32, 1, 0), op(RET, eperm), op(RET, ALLOW)],
    );
    // Never a map that grows down, which is stack; anonymous memory private only (the map's
    // type is its flags' low two bits: shared, private, shared and checked); a file's map as it
    // asks.
    rule(
        &mut f,
        libc::SYS_mmap,
        &[
            op(LD_W_ABS, arg(3)),
            jump(JSET, libc::MAP_GROWSDOWN as u32, 3, 0),
            jump(JSET, libc::MAP_ANONYMOUS as u32, 0, 3),
            op(AND, 0x3),
            jump(JEQ, libc::MAP_PRIVATE as u32, 1, 0),
            op(RET, eperm),
            op(RET, ALLOW),
        ],
    );
    // `send` (no address) on that pair, never to an address: both halves of the pointer zero.
    rule(&mut f, libc::SYS_sendto, &[op(LD_W_ABS, arg(4)), jump(JEQ, 0, 0, 3), op(LD_W_ABS, arg(4) + 4), jump(JEQ, 0, 0, 1), op(RET, ALLOW), op(RET, eperm)]);
    // The commands that send a signal to a process named by the program. Both take an `int`
    // (the kernel reads an `ioctl` command's low 32 bits), so the low half is the command.
    rule(
        &mut f,
        libc::SYS_fcntl,
        &[
            op(LD_W_ABS, arg(1)),
            jump(JEQ, libc::F_SETOWN as u32, 4, 0),
            jump(JEQ, F_SETSIG as u32, 3, 0),
            jump(JEQ, F_SETOWN_EX as u32, 2, 0),
            jump(JEQ, libc::F_SETLEASE as u32, 1, 0),
            op(RET, ALLOW),
            op(RET, eperm),
        ],
    );
    rule(&mut f, libc::SYS_ioctl, &one_of(1, &[0x541b, 0x5421, 0x5451, 0x5450, 0x5401, 0x5413]));
    rule(&mut f, libc::SYS_prctl, &one_of(0, &PRCTL));
    let own = [op(LD_W_ABS, arg(0)), jump(JEQ, PID, 0, 1), op(RET, ALLOW), op(RET, eperm)];
    // `tkill` names a thread: allowed for its main one, whose ID is its own (musl's `raise`).
    for nr in [libc::SYS_kill, libc::SYS_tkill, libc::SYS_tgkill, libc::SYS_rt_sigqueueinfo, libc::SYS_rt_tgsigqueueinfo] {
        rule(&mut f, nr, &own);
    }
    // Scheduling and limits: for itself (0, or its own ID) only.
    let itself = [op(LD_W_ABS, arg(0)), jump(JEQ, 0, 2, 0), jump(JEQ, PID, 1, 0), op(RET, eperm), op(RET, ALLOW)];
    for nr in [libc::SYS_sched_setaffinity, libc::SYS_sched_setscheduler, libc::SYS_sched_setparam, libc::SYS_sched_setattr, libc::SYS_prlimit64] {
        rule(&mut f, nr, &itself);
    }
    // The rest: allowed as they are. One load, then a comparison each that jumps to the allow
    // at the end; none matched, the refusal before it.
    let mut allowed: Vec<libc::c_long> = vec![
        // Files it has open, and opening (Landlock holds what), reading its folders.
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_readv,
        libc::SYS_writev,
        libc::SYS_pread64,
        libc::SYS_pwrite64,
        libc::SYS_preadv,
        libc::SYS_pwritev,
        libc::SYS_preadv2,
        libc::SYS_pwritev2,
        libc::SYS_close,
        libc::SYS_close_range,
        libc::SYS_lseek,
        libc::SYS_openat,
        libc::SYS_fstat,
        libc::SYS_newfstatat,
        libc::SYS_statx,
        libc::SYS_fstatfs,
        libc::SYS_getdents64,
        libc::SYS_readlinkat,
        libc::SYS_faccessat,
        libc::SYS_faccessat2,
        libc::SYS_getcwd,
        libc::SYS_dup,
        libc::SYS_dup3,
        libc::SYS_pipe2,
        libc::SYS_ftruncate,
        libc::SYS_fsync,
        libc::SYS_fdatasync,
        libc::SYS_fadvise64,
        libc::SYS_umask,
        // Memory.
        libc::SYS_munmap,
        libc::SYS_mprotect,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_msync,
        libc::SYS_mincore,
        libc::SYS_mlock,
        libc::SYS_munlock,
        libc::SYS_brk,
        libc::SYS_membarrier,
        libc::SYS_get_mempolicy,
        // Threads, waiting and time.
        libc::SYS_futex,
        libc::SYS_futex_waitv,
        libc::SYS_set_robust_list,
        libc::SYS_get_robust_list,
        libc::SYS_set_tid_address,
        libc::SYS_rseq,
        libc::SYS_sched_yield,
        libc::SYS_sched_getaffinity,
        libc::SYS_sched_getparam,
        libc::SYS_sched_getscheduler,
        libc::SYS_sched_get_priority_max,
        libc::SYS_sched_get_priority_min,
        libc::SYS_getcpu,
        libc::SYS_nanosleep,
        libc::SYS_clock_nanosleep,
        libc::SYS_clock_gettime,
        libc::SYS_clock_getres,
        libc::SYS_gettimeofday,
        libc::SYS_timer_create,
        libc::SYS_timer_settime,
        libc::SYS_timer_gettime,
        libc::SYS_timer_getoverrun,
        libc::SYS_timer_delete,
        libc::SYS_timerfd_create,
        libc::SYS_timerfd_settime,
        libc::SYS_timerfd_gettime,
        libc::SYS_setitimer,
        libc::SYS_getitimer,
        libc::SYS_ppoll,
        libc::SYS_pselect6,
        libc::SYS_epoll_create1,
        libc::SYS_epoll_ctl,
        libc::SYS_epoll_pwait,
        libc::SYS_epoll_pwait2,
        libc::SYS_eventfd2,
        libc::SYS_wait4,
        libc::SYS_waitid,
        // Signals, its own.
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_rt_sigpending,
        libc::SYS_rt_sigsuspend,
        libc::SYS_rt_sigtimedwait,
        libc::SYS_sigaltstack,
        libc::SYS_signalfd4,
        libc::SYS_restart_syscall,
        // The stream pair's other calls.
        libc::SYS_recvfrom,
        libc::SYS_recvmsg,
        libc::SYS_shutdown,
        libc::SYS_getsockopt,
        libc::SYS_setsockopt,
        libc::SYS_getsockname,
        libc::SYS_getpeername,
        // Who and where it is.
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_getppid,
        libc::SYS_getuid,
        libc::SYS_geteuid,
        libc::SYS_getgid,
        libc::SYS_getegid,
        libc::SYS_getresuid,
        libc::SYS_getresgid,
        libc::SYS_getgroups,
        libc::SYS_getrusage,
        libc::SYS_times,
        libc::SYS_uname,
        libc::SYS_sysinfo,
        libc::SYS_capget,
        libc::SYS_getrandom,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ];
    // x86-64's older calls, which the others have only in their newer forms.
    #[cfg(target_arch = "x86_64")]
    allowed.extend([
        libc::SYS_open,
        libc::SYS_stat,
        libc::SYS_lstat,
        libc::SYS_access,
        libc::SYS_readlink,
        libc::SYS_poll,
        libc::SYS_select,
        libc::SYS_pipe,
        libc::SYS_dup2,
        libc::SYS_epoll_create,
        libc::SYS_epoll_wait,
        libc::SYS_eventfd,
        libc::SYS_signalfd,
        libc::SYS_alarm,
        libc::SYS_pause,
        libc::SYS_time,
        libc::SYS_getpgrp,
        libc::SYS_arch_prctl,
        libc::SYS_getdents,
    ]);
    allowed.sort_unstable();
    allowed.dedup();
    assert!(allowed.len() < 255, "one jump reaches the allow at the end");
    f.push(op(LD_W_ABS, NR));
    let n = allowed.len();
    for (i, nr) in allowed.iter().enumerate() {
        f.push(jump(JEQ, *nr as u32, (n - i) as u8, 0));
    }
    f.push(op(RET, eperm));
    f.push(op(RET, ALLOW));
    Some((f, pid_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `ioctl` commands that make a process the owner of a file's `SIGIO` and `SIGURG`.
    const FIOSETOWN: u32 = 0x8901;
    const SIOCSPGRP: u32 = 0x8902;

    /// An ELF 64 head whose one program header names `interp` as its loader.
    fn elf(interp: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 120];
        b[..6].copy_from_slice(b"\x7fELF\x02\x01");
        b[0x20..0x28].copy_from_slice(&64u64.to_le_bytes());
        b[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
        b[0x38..0x3a].copy_from_slice(&1u16.to_le_bytes());
        b[64..68].copy_from_slice(&3u32.to_le_bytes());
        b[72..80].copy_from_slice(&120u64.to_le_bytes());
        b[96..104].copy_from_slice(&(interp.len() as u64 + 1).to_le_bytes());
        b.extend_from_slice(interp);
        b.push(0);
        b
    }

    fn loader_for(dir: &Path, bytes: &[u8]) -> io::Result<Option<OwnedFd>> {
        let p = dir.join("program");
        std::fs::write(&p, bytes).unwrap();
        loader_of(std::fs::File::open(&p).unwrap().as_raw_fd())
    }

    /// The loader the sandbox lets run is a plain file of the system's, never what a program
    /// names to widen it: a script's interpreter, a folder, a link or a FIFO out of the system.
    #[test]
    fn only_a_system_file_is_granted_as_a_loader() {
        use std::os::unix::ffi::OsStrExt as _;
        let t = std::env::temp_dir().join(format!("coxswain-sandbox-loader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        let d = t.as_path();
        let refused = |b: &[u8]| loader_for(d, b).is_err();
        assert!(refused(b"#!/home\n"), "a script, whatever it names");
        assert!(refused(b"#!/bin/sh\necho\n"), "a script of the system's too");
        assert!(refused(&elf(b"/home")), "a folder out of the system");
        assert!(refused(&elf(b"/usr/lib")), "a folder of the system's");
        let link = d.join("ld.so");
        std::os::unix::fs::symlink(d, &link).unwrap();
        assert!(refused(&elf(link.as_os_str().as_bytes())), "a link to a folder of the user's");
        let fifo = std::ffi::CString::new(d.join("fifo").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(refused(&elf(fifo.as_bytes())), "a FIFO, refused without waiting on it");
        assert!(loader_for(d, b"\x7fELF static, no header").unwrap().is_none(), "no loader");
        // This test's own loader, a file of the system's, is granted.
        let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        if let Some(named) = loader(&std::fs::File::open(std::env::current_exe().unwrap()).unwrap()) {
            assert!(loader_for(d, &me).unwrap().is_some(), "{}", named.display());
        }
        std::fs::remove_dir_all(&t).unwrap();
    }

    /// The filter run as the kernel runs it, on one call: what it answers.
    fn run(f: &[libc::sock_filter], nr: libc::c_long, args: [u64; 6]) -> u32 {
        let mut data = [0u8; 64];
        data[0..4].copy_from_slice(&(nr as u32).to_ne_bytes());
        data[4..8].copy_from_slice(&ARCH.unwrap().to_ne_bytes());
        for (i, a) in args.iter().enumerate() {
            data[16 + 8 * i..24 + 8 * i].copy_from_slice(&a.to_ne_bytes());
        }
        let (mut pc, mut acc) = (0usize, 0u32);
        loop {
            let ins = f[pc];
            pc += 1;
            match ins.code {
                LD_W_ABS => acc = u32::from_ne_bytes(data[ins.k as usize..ins.k as usize + 4].try_into().unwrap()),
                AND => acc &= ins.k,
                RET => return ins.k,
                JEQ | JGE | JSET => {
                    let yes = match ins.code {
                        JEQ => acc == ins.k,
                        JGE => acc >= ins.k,
                        _ => acc & ins.k != 0,
                    };
                    pc += if yes { ins.jt } else { ins.jf } as usize;
                }
                c => panic!("instruction {c:#x}"),
            }
        }
    }

    #[test]
    fn the_filter_allows_what_a_program_needs_and_refuses_the_rest() {
        let Some((mut f, pid_at)) = filter(7) else { return };
        assert_eq!(pid_at.len(), 10);
        for &i in &pid_at {
            f[i].k = 4242;
        }
        let eperm = ERRNO | libc::EPERM as u32;
        let call = |nr, args| run(&f, nr, args);
        let none = [0u64; 6];
        for nr in [libc::SYS_read, libc::SYS_write, libc::SYS_openat, libc::SYS_futex, libc::SYS_exit_group, libc::SYS_newfstatat] {
            assert_eq!(call(nr, none), ALLOW, "{nr}");
        }
        // Anonymous memory private only (#1826): shared, it is memory no limit counts.
        let map = |flags: i32| call(libc::SYS_mmap, [0, 4096, 3, flags as u64, u64::MAX, 0]);
        assert_eq!(map(libc::MAP_PRIVATE | libc::MAP_ANONYMOUS), ALLOW);
        assert_eq!(map(libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_STACK), ALLOW);
        assert_eq!(map(libc::MAP_PRIVATE), ALLOW, "a file's, private");
        assert_eq!(map(libc::MAP_SHARED), ALLOW, "a file's, shared");
        assert_eq!(map(libc::MAP_SHARED | libc::MAP_ANONYMOUS), eperm);
        assert_eq!(map(libc::MAP_SHARED_VALIDATE | libc::MAP_ANONYMOUS), eperm);
        assert_eq!(map(libc::MAP_SHARED | libc::MAP_ANONYMOUS | libc::MAP_POPULATE), eperm);
        assert_eq!(map(libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_GROWSDOWN), eperm, "stack");
        assert_eq!(map(libc::MAP_PRIVATE | libc::MAP_GROWSDOWN), eperm, "stack, of a file");
        let refused = [
            libc::SYS_socket,
            libc::SYS_connect,
            libc::SYS_bind,
            libc::SYS_sendmsg,
            libc::SYS_execve,
            libc::SYS_ptrace,
            libc::SYS_fchmodat,
            libc::SYS_fchownat,
            libc::SYS_utimensat,
            libc::SYS_truncate,
            libc::SYS_setxattr,
            libc::SYS_getxattr,
            libc::SYS_lgetxattr,
            libc::SYS_listxattr,
            libc::SYS_llistxattr,
            libc::SYS_inotify_init1,
            libc::SYS_inotify_add_watch,
            libc::SYS_fanotify_init,
            libc::SYS_fanotify_mark,
            libc::SYS_io_uring_setup,
            libc::SYS_unshare,
            libc::SYS_setpriority,
            // fchmodat2, setxattrat, getxattrat, listxattrat, removexattrat, file_getattr,
            // file_setattr, and a call Linux has not made yet.
            452,
            463,
            464,
            465,
            466,
            468,
            469,
            999,
        ];
        for nr in refused {
            assert_eq!(call(nr, none), eperm, "{nr}");
        }
        // Threads, not processes; clone3 unknown, so the C library uses clone.
        assert_eq!(call(libc::SYS_clone, [CLONE_THREAD as u64 | 0x100, 0, 0, 0, 0, 0]), ALLOW);
        assert_eq!(call(libc::SYS_clone, [libc::SIGCHLD as u64, 0, 0, 0, 0, 0]), eperm);
        assert_eq!(call(libc::SYS_clone3, none), ERRNO | libc::ENOSYS as u32);
        // Its own exec only.
        assert_eq!(call(libc::SYS_execveat, [7, 0, 0, 0, AT_EMPTY_PATH as u64, 0]), ALLOW);
        assert_eq!(call(libc::SYS_execveat, [8, 0, 0, 0, AT_EMPTY_PATH as u64, 0]), eperm);
        assert_eq!(call(libc::SYS_execveat, [7, 0, 0, 0, 0, 0]), eperm);
        // A stream pair, sending to no address.
        assert_eq!(call(libc::SYS_socketpair, [1, (libc::SOCK_STREAM | libc::SOCK_CLOEXEC) as u64, 0, 0, 0, 0]), ALLOW);
        assert_eq!(call(libc::SYS_socketpair, [1, libc::SOCK_DGRAM as u64, 0, 0, 0, 0]), eperm);
        assert_eq!(call(libc::SYS_socketpair, [libc::AF_TIPC as u64, libc::SOCK_STREAM as u64, 0, 0, 0, 0]), eperm, "no other family");
        assert_eq!(call(libc::SYS_sendto, [3, 0, 0, 0, 0, 0]), ALLOW);
        assert_eq!(call(libc::SYS_sendto, [3, 0, 0, 0, 0x7fff_0000_1000, 16]), eperm);
        assert_eq!(call(libc::SYS_sendto, [3, 0, 0, 0, 0x7fff_0000_0000, 16]), eperm, "the pointer's high half");
        // No signal aimed at another process.
        assert_eq!(call(libc::SYS_fcntl, [0, libc::F_GETFL as u64, 0, 0, 0, 0]), ALLOW);
        for cmd in [libc::F_SETOWN, F_SETSIG, F_SETOWN_EX, libc::F_SETLEASE] {
            assert_eq!(call(libc::SYS_fcntl, [0, cmd as u64, 1, 0, 0, 0]), eperm, "fcntl {cmd}");
        }
        assert_eq!(call(libc::SYS_ioctl, [0, u64::from(libc::TCGETS as u32), 0, 0, 0, 0]), ALLOW);
        assert_eq!(call(libc::SYS_ioctl, [0, FIOSETOWN as u64, 0, 0, 0, 0]), eperm);
        assert_eq!(call(libc::SYS_ioctl, [0, 0x4008_6602, 0, 0, 0, 0]), eperm, "FS_IOC_SETFLAGS");
        assert_eq!(call(libc::SYS_ioctl, [0, 0x541b, 0, 0, 0, 0]), ALLOW, "FIONREAD");
        assert_eq!(call(libc::SYS_prctl, [15, 0, 0, 0, 0, 0]), ALLOW, "PR_SET_NAME");
        assert_eq!(call(libc::SYS_prctl, [1, 0, 0, 0, 0, 0]), eperm, "PR_SET_PDEATHSIG");
        assert_eq!(call(libc::SYS_memfd_create, none), eperm);
        assert_eq!(call(libc::SYS_ioctl, [0, SIOCSPGRP as u64 | 1 << 32, 0, 0, 0, 0]), eperm, "the kernel reads the low half");
        // Signals, scheduling and limits for itself alone.
        assert_eq!(call(libc::SYS_kill, [4242, 9, 0, 0, 0, 0]), ALLOW);
        assert_eq!(call(libc::SYS_kill, [1, 9, 0, 0, 0, 0]), eperm);
        assert_eq!(call(libc::SYS_kill, [0, 9, 0, 0, 0, 0]), eperm, "its process group, Coxswain in it");
        assert_eq!(call(libc::SYS_tgkill, [4242, 4243, 23, 0, 0, 0]), ALLOW);
        assert_eq!(call(libc::SYS_tkill, [4242, 6, 0, 0, 0, 0]), ALLOW, "its main thread");
        assert_eq!(call(libc::SYS_tkill, [1, 9, 0, 0, 0, 0]), eperm);
        assert_eq!(call(libc::SYS_prlimit64, [0, 7, 0, 0, 0, 0]), ALLOW);
        assert_eq!(call(libc::SYS_prlimit64, [1, 7, 0, 0, 0, 0]), eperm);
        assert_eq!(call(libc::SYS_sched_setaffinity, [4242, 0, 0, 0, 0, 0]), ALLOW);
        #[cfg(target_arch = "x86_64")]
        {
            assert_eq!(call(libc::SYS_chmod, none), eperm);
            assert_eq!(call(libc::SYS_fork, none), eperm);
            assert_eq!(call(libc::SYS_open, none), ALLOW);
            assert_eq!(call(0x4000_0000 | libc::SYS_read, none), eperm, "x32");
        }
    }

    #[test]
    fn every_jump_lands_inside_the_filter_on_an_instruction_that_starts_a_step() {
        let Some((f, _)) = filter(7) else { return };
        for (i, ins) in f.iter().enumerate() {
            if [JEQ, JGE, JSET].contains(&ins.code) {
                for to in [i + 1 + ins.jt as usize, i + 1 + ins.jf as usize] {
                    assert!(to < f.len() && [LD_W_ABS, RET, JEQ, JSET, AND].contains(&f[to].code), "instruction {i} jumps to {to}");
                }
            }
        }
        assert_eq!(f.last().map(|i| i.k), Some(ALLOW));
    }
}
