//! macOS: the system's sandbox, in its profile language, applied by `/usr/bin/sandbox-exec`
//! before it runs the program (the same `sandbox_init` underneath, but in a process of its own:
//! nothing of the sandbox library runs between Coxswain's fork and exec). The profile denies
//! everything, then lets the program read its own folder and the system's libraries, map them
//! to run, and run its own entry once.
//!
//! The program is started through a helper, `/bin/sh` running `HELPER` with an empty
//! environment (#1745): the sandbox does not keep a program from reading another process's
//! arguments and environment (`kern.procargs2`), and the first one it would look at, its parent
//! (`getppid`), is then a shell that holds neither. The helper passes on a stop (`Child::kill`)
//! and the program's end; the secrets the settings name by a variable are wiped from
//! Coxswain's own environment besides (`crate::secret_env`), as any process can be listed.

use std::path::Path;
use std::process::Command;

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// The profile: `ENTRY` and `DIR` are given as parameters, so no path is written into it. Of
/// `/System` only what starting a program reads, as WebKit's and Chromium's profiles allow it:
/// `/System/Library` (dyld, the frameworks, the shared cache before macOS 13) and the OS cryptex,
/// which holds the shared cache from macOS 13 on, by each of its three paths. No other volume
/// under `/System/Volumes` (Preboot's own folders, VM, Update, Recovery, Hardware, any later one)
/// is allowed (#1700). The data volume is denied after the rest besides, as a later rule wins: a
/// guard for its parts that no firmlink names, should a later allow come to cover them. The root
/// folder itself (its list of names, nothing below it) may be read: dyld opens it to find the
/// shared cache and aborts the program when it cannot (#1683). Of the kernel's values
/// (`sysctl`) only those a program reads to start, as Chromium's profiles list them: the
/// hardware's, the system's version and kind, the host's name (`uname` fails whole without it),
/// and its own CPU type (Rosetta); and the lookup of a name's number (`sysctl.name2oid`, which
/// the kernel counts as a write), which Go's `syscall.Sysctl` makes (#1728). Other processes'
/// details and arguments (`kern.proc`, `kern.procargs2`) are answered in the sandbox all the
/// same: under `deny default`, and as CI measured, also when denied by name
/// (`sysctl-name-prefix "kern.proc"`) or as `process-info*` of others (#1745).
const PROFILE: &str = r#"(version 1)
(deny default)
(allow process-exec (literal (param "ENTRY")))
(allow file-read* file-map-executable
  (subpath (param "DIR"))
  (subpath "/usr/lib")
  (subpath "/System/Library")
  (subpath "/System/Cryptexes")
  (subpath "/System/Volumes/Preboot/Cryptexes")
  (subpath "/private/preboot/Cryptexes")
  (subpath "/Library/Apple")
  (subpath "/private/var/db/dyld"))
(allow file-read* (subpath "/usr/share") (literal "/dev/null") (literal "/dev/urandom") (literal "/dev/random") (literal "/private/etc/localtime"))
(allow file-read-metadata)
(allow file-read-data (literal "/"))
(deny file-read* file-map-executable (subpath "/System/Volumes/Data"))
(allow file-write-data (literal "/dev/null"))
(allow sysctl-read
  (sysctl-name-prefix "hw.")
  (sysctl-name "kern.hostname")
  (sysctl-name "kern.hv_vmm_present")
  (sysctl-name "kern.maxfilesperproc")
  (sysctl-name "kern.osproductversion")
  (sysctl-name "kern.osproductversioncompat")
  (sysctl-name "kern.osrelease")
  (sysctl-name "kern.ostype")
  (sysctl-name "kern.osvariant_status")
  (sysctl-name "kern.osversion")
  (sysctl-name "kern.secure_kernel")
  (sysctl-name "kern.usrstack64")
  (sysctl-name "kern.version")
  (sysctl-name "sysctl.proc_cputype")
  (sysctl-name "sysctl.proc_native")
  (sysctl-name "sysctl.proc_translated"))
(allow sysctl-read sysctl-write (sysctl-name "sysctl.name2oid"))
(allow process-info* (target self))
(allow signal (target self))
"#;

const SH: &str = "/bin/sh";

/// The helper, as `sh -c HELPER sh <Coxswain's PID> <command…>`: it starts the command through `env -i`, so the
/// program gets none of the shell's variables (`PWD`, `SHLVL`, `_`), with its own stdin, and
/// gives up its pipes, so the program's end closes them. A TERM (`Child::kill`) stops the
/// program with KILL, then the helper itself, so Coxswain sees a stop as a kill, as before.
/// The program's own end is passed on as its exit code; a signal that ended it arrives as
/// 128 and the signal's number, as a shell gives it, since `exit 145` and SIGSTOP (17) alike
/// would read as 145. `t` records a TERM that came before the program's PID was known, which
/// is then stopped at once; `p` is cleared once the program is reaped, so a late TERM names no
/// PID, but for one that comes in the microseconds between `wait` and `p=`, and the watcher's
/// KILL of its own copy of `$p` or the helper's of `$w` right after that process ended: each could
/// reach another process only if the system had given it the PID within that moment. A watcher (`w`) looks each second whether Coxswain (`o`, its parent when it started;
/// one already gone by then starts nothing) is still there, and stops the program once it is
/// gone, however it ended (a terminal app ended by a HUP): the program has a group of its own
/// and the helper its pipes on /dev/null, so nothing else would. Should another process take
/// Coxswain's PID within that second, the program runs on until its stdin ends, as before.
/// Every program it runs by its full path: an empty environment leaves the shell's own PATH,
/// which may name a folder the user can write.
const HELPER: &str = r#"t= p= w= o=$1
shift
[ "$PPID" = "$o" ] || exit 1
trap 't=1; [ -z "$p" ] || kill -KILL "$p" 2>/dev/null' TERM
exec 3<&0 0</dev/null
/usr/bin/env -i "$@" <&3 3<&- &
p=$!
exec 3<&- 1>/dev/null 2>&1
[ -z "$t" ] || kill -KILL "$p"
(while kill -0 "$o" 2>/dev/null; do /bin/sleep 1; done; kill -KILL "$p" 2>/dev/null) &
w=$!
wait "$p"
s=$?
if [ -n "$t" ]; then
  wait "$p"
  p=
  kill -KILL "$w" 2>/dev/null
  trap - TERM
  kill -KILL $$
fi
p=
kill -KILL "$w" 2>/dev/null
trap - TERM
exit "$s"
"#;

const ENV: &str = "/usr/bin/env";

pub(super) fn ready() -> Result<(), String> {
    for p in [SANDBOX_EXEC, SH, ENV, "/bin/sleep"] {
        if !Path::new(p).is_file() {
            return Err(format!("{p} is missing"));
        }
    }
    Ok(())
}

/// The command that runs `entry` in `dir`'s sandbox, through the helper: its paths as the
/// system resolves them (`/var` is `/private/var`), as the profile matches those.
pub(crate) fn command(entry: &Path, dir: &Path) -> std::io::Result<Command> {
    let (entry, dir) = (std::fs::canonicalize(entry)?, std::fs::canonicalize(dir)?);
    let mut c = Command::new(SH);
    let param = |k: &str, p: &Path| {
        let mut s = std::ffi::OsString::from(format!("{k}="));
        s.push(p);
        s
    };
    c.arg("-c").arg(HELPER).arg("sh").arg(std::process::id().to_string()).arg(SANDBOX_EXEC);
    // A group of its own, which the program joins: should the helper not pass a stop on, the
    // group is stopped (`Child::kill`). Its ID is the helper's PID, never reaped before that.
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    c.arg("-D").arg(param("ENTRY", &entry)).arg("-D").arg(param("DIR", &dir)).arg("-p").arg(PROFILE).arg(&entry);
    Ok(c)
}

/// A program's process: for one in the sandbox, its helper, which a stop reaches as a TERM that
/// it passes on (`HELPER`); for a trusted one, the program itself.
///
/// The helper's group (`command`) is stopped with KILL whenever the helper ends, so a program
/// it left behind ends too, and only while the helper is not reaped yet: until then its PID
/// holds the group's ID, which no other group can have. So the helper is looked at without
/// reaping it (`waitid` with `WNOWAIT`), its group stopped, and only then reaped (`settle`);
/// once reaped, its group is never signalled again.
pub(crate) struct Child {
    inner: std::process::Child,
    helped: bool,
    /// The helper ended, its group was stopped and it was reaped.
    settled: bool,
    /// How many times its group was signalled (the tests').
    #[cfg(test)]
    group_signals: u32,
}

/// How long a stop waits for the helper to pass it on before it stops the helper itself.
const PASS_ON: std::time::Duration = std::time::Duration::from_secs(2);

impl Child {
    pub(crate) fn new(inner: std::process::Child, helped: bool) -> Child {
        Child {
            inner,
            helped,
            settled: false,
            #[cfg(test)]
            group_signals: 0,
        }
    }

    /// The helper's PID, or the program's when it has none.
    pub(crate) fn id(&self) -> u32 {
        self.inner.id()
    }

    /// The helper's group stopped with KILL. Only while the helper is not reaped.
    fn signal_group(&mut self) {
        debug_assert!(!self.settled);
        #[cfg(test)]
        {
            self.group_signals += 1;
        }
        // SAFETY: a signal to the group of our own child, which is not reaped yet, so its PID
        // still holds the group's ID; refused when the group is empty.
        unsafe { libc::killpg(self.inner.id() as libc::pid_t, libc::SIGKILL) };
    }

    /// Whether the helper has ended: when it has, its group is stopped and then it is reaped,
    /// once. With `block`, waits for it to end.
    fn settle(&mut self, block: bool) -> std::io::Result<bool> {
        if self.settled {
            return Ok(true);
        }
        // SAFETY: a `siginfo_t` of our own, which `waitid` fills; `WNOWAIT` leaves the child
        // unreaped.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOWAIT | if block { 0 } else { libc::WNOHANG };
        loop {
            if unsafe { libc::waitid(libc::P_PID, self.inner.id() as libc::id_t, &mut info, flags) } == 0 {
                break;
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        if info.si_pid == 0 {
            return Ok(false);
        }
        self.signal_group();
        self.inner.wait()?;
        self.settled = true;
        Ok(true)
    }

    /// Stopped: by its own PID, which is not reaped until `wait`, so it names no other process.
    /// A helper that has not ended within `PASS_ON` of its TERM is stopped with KILL, with
    /// its group.
    pub(crate) fn kill(&mut self) -> std::io::Result<()> {
        if !self.helped {
            return self.inner.kill();
        }
        if self.settle(false)? {
            return Ok(());
        }
        // SAFETY: a signal to our own child, not yet reaped.
        if unsafe { libc::kill(self.inner.id() as libc::pid_t, libc::SIGTERM) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let until = std::time::Instant::now() + PASS_ON;
        while std::time::Instant::now() < until {
            if self.settle(false)? {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        self.stop_group()
    }

    /// The helper's group stopped with KILL, the helper and the program in it, unless the
    /// helper has ended (then `settle` has stopped the group already).
    fn stop_group(&mut self) -> std::io::Result<()> {
        if !self.settle(false)? {
            self.signal_group();
        }
        Ok(())
    }

    /// `s` in words: through the helper, an exit code above 128 is most likely the signal of
    /// that number less 128, as a shell gives it, and said so.
    pub(crate) fn said(&self, s: std::process::ExitStatus) -> String {
        match s.code() {
            Some(c) if self.helped && c > 128 => format!("{s}, probably signal {}", c - 128),
            _ => s.to_string(),
        }
    }

    pub(crate) fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        if self.helped {
            self.settle(true)?;
        }
        self.inner.wait()
    }

    pub(crate) fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        if self.helped && !self.settle(false)? {
            return Ok(None);
        }
        self.inner.try_wait()
    }
}

/// The physical footprint of `pid` and its children: the program's, under its helper.
/// The helper's watcher, a copy of the helper (the same program), is left out; its `sleep` of a
/// second, a few hundred kilobytes, is not. Left out by its path, so a program that is itself
/// the helper's shell would not be counted: safe only while no shell starts in the sandbox (the
/// profile lets a program run nothing but its own entry).
pub(crate) fn footprint(pid: u32) -> Option<u64> {
    let own = crate::process_limits::resident(pid)?;
    let theirs = path_of(pid as libc::pid_t);
    Some(children(pid as libc::pid_t).into_iter().filter(|k| theirs.is_none() || path_of(*k) != theirs).filter_map(|k| crate::process_limits::resident(k as u32)).fold(own, u64::saturating_add))
}

/// The processor time taken and the threads held by the program under the helper `pid`, and by
/// what else it started, its watcher left out as in `footprint`.
// `libc` would have its clock's names taken from another crate.
#[allow(deprecated)]
pub(crate) fn used(pid: u32) -> Option<(std::time::Duration, u64)> {
    let theirs = path_of(pid as libc::pid_t);
    let mut all = None;
    for k in children(pid as libc::pid_t).into_iter().filter(|k| theirs.is_none() || path_of(*k) != theirs) {
        // SAFETY: a struct of plain numbers of our own, and its size.
        let mut t: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of_val(&t) as libc::c_int;
        if unsafe { libc::proc_pidinfo(k, libc::PROC_PIDTASKINFO, 0, (&raw mut t).cast(), size) } == size {
            let (cpu, threads) = all.unwrap_or_default();
            all = Some((cpu + t.pti_total_user + t.pti_total_system, threads + t.pti_threadnum.max(0) as u64));
        }
    }
    let (cpu, threads): (u64, u64) = all?;
    // Its times are in the clock's ticks, 125/3 nanoseconds each on Apple silicon.
    let mut base = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: a struct of our own.
    if unsafe { libc::mach_timebase_info(&mut base) } != 0 || base.numer == 0 {
        return None;
    }
    let ns = u128::from(cpu) * u128::from(base.numer) / u128::from(base.denom.max(1));
    Some((std::time::Duration::from_nanos(u64::try_from(ns).unwrap_or(u64::MAX)), threads))
}

/// `pid`'s children.
fn children(pid: libc::pid_t) -> Vec<libc::pid_t> {
    let mut kids = [0 as libc::pid_t; 16];
    // SAFETY: a buffer of our own, and its size in bytes. Older systems answer in bytes, newer
    // in PIDs, so the PIDs are taken as the entries it filled, which are never 0.
    unsafe { libc::proc_listchildpids(pid, kids.as_mut_ptr().cast(), std::mem::size_of_val(&kids) as libc::c_int) };
    kids.into_iter().filter(|k| *k > 0).collect()
}

/// The program `pid` runs, by its path.
fn path_of(pid: libc::pid_t) -> Option<std::path::PathBuf> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: a buffer of our own and its size.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| {
        buf.truncate(n as usize);
        std::path::PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(buf))
    })
}

#[cfg(test)]
mod tests {
    use super::{Child, PROFILE, SANDBOX_EXEC};

    /// `sleep` in the sandbox through the helper, with the program's PID, once the helper has
    /// started it: its child that runs `/bin/sleep` for 600 seconds, not the watcher (a copy of
    /// the helper) or the watcher's own `sleep` of a second, whose parent is the watcher.
    fn sleeping() -> (Child, libc::pid_t) {
        let mut c = super::command(std::path::Path::new("/bin/sleep"), std::path::Path::new("/bin")).unwrap();
        c.env_clear().arg("600");
        let child = Child::new(c.spawn().unwrap(), true);
        let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        loop {
            let sleep = Some(std::path::PathBuf::from("/bin/sleep"));
            if let Some(k) = super::children(child.id() as libc::pid_t).into_iter().find(|k| super::path_of(*k) == sleep) {
                return (child, k);
            }
            assert!(std::time::Instant::now() < until, "the helper started no program");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Whether `pid` has gone, waited for: it is reaped by launchd once its helper is gone.
    fn gone(pid: libc::pid_t) -> bool {
        let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        while std::time::Instant::now() < until {
            // SAFETY: only asks whether the process is there.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    /// A stop reaches the program through its helper (#1745), and the helper ends as if killed.
    #[test]
    fn a_stop_through_the_helper_ends_the_program() {
        let (mut c, pid) = sleeping();
        c.kill().unwrap();
        let s = c.wait().unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&s), Some(libc::SIGKILL), "{s}");
        assert!(gone(pid), "the program {pid} outlived its helper");
    }

    /// Coxswain gone (here a shell that started the helper, which ends once its stdin does),
    /// the helper stops the program. The program says its PID on a handle of its own (4), then
    /// becomes a `sleep` of 600 seconds; the shell stays until that line is read.
    #[test]
    fn the_program_ends_when_coxswain_is_gone() {
        use std::io::BufRead as _;
        let mut parent = Command::new(super::SH)
            .env_clear()
            .args([
                "-c",
                r#"/bin/sh -c "$1" sh $$ /bin/sh -c 'echo $$ >&4; exec 4>&-; exec /bin/sleep 600' 4>&1 </dev/null >/dev/null 2>&1 & read -r _"#,
                "sh",
                super::HELPER,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // Read by a thread, so a helper that starts nothing fails the test instead of holding it.
        let out = parent.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = tx.send(std::io::BufReader::new(out).read_line(&mut line).map(|_| line));
        });
        let line = rx.recv_timeout(crate::test_limit(std::time::Duration::from_secs(10))).expect("the helper started no program").unwrap();
        let program: libc::pid_t = line.trim().parse().unwrap_or_else(|_| panic!("no PID: {line:?}"));
        // SAFETY: only asks whether the process is there.
        assert_eq!(unsafe { libc::kill(program, 0) }, 0, "the program {program} is not running");
        drop(parent.stdin.take());
        parent.wait().unwrap();
        assert!(gone(program), "the program {program} outlived Coxswain");
    }

    /// Its group is signalled once, as the helper ends and before it is reaped: a stop after
    /// that, or a second one, signals no group, whose ID another could have by then.
    #[test]
    fn a_reaped_helpers_group_is_never_signalled() {
        let mut c = super::command(std::path::Path::new("/usr/bin/true"), std::path::Path::new("/usr/bin")).unwrap();
        c.env_clear();
        let mut c = Child::new(c.spawn().unwrap(), true);
        assert!(c.wait().unwrap().success());
        assert_eq!(c.group_signals, 1);
        c.kill().unwrap();
        c.kill().unwrap();
        assert!(c.try_wait().unwrap().is_some());
        assert_eq!(c.group_signals, 1, "a group signalled after its helper was reaped");
    }

    /// A helper that does not pass a stop on is stopped with its group, the program with it.
    #[test]
    fn the_program_ends_with_its_helpers_group() {
        let (mut c, pid) = sleeping();
        c.stop_group().unwrap();
        c.wait().unwrap();
        assert!(gone(pid), "the program {pid} outlived its helper");
    }

    /// The program's own end is passed on: its exit code.
    #[test]
    fn the_programs_exit_code_comes_through_the_helper() {
        let mut c = super::command(std::path::Path::new("/usr/bin/false"), std::path::Path::new("/usr/bin")).unwrap();
        c.env_clear();
        let s = Child::new(c.spawn().unwrap(), true).wait().unwrap();
        assert_eq!(s.code(), Some(1), "{s}");
        // An exit code above 128 stays one: not raised again as a signal (145 would stop the
        // helper, as SIGSTOP). The helper alone, as a shell does not start in the sandbox.
        let mut c = Command::new(super::SH);
        c.env_clear().arg("-c").arg(super::HELPER).arg("sh").arg(std::process::id().to_string()).args(["/bin/sh", "-c", "exit 145"]);
        // A group of its own, as `command` gives it, which the helper's end stops.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let s = Child::new(c.spawn().unwrap(), true).wait().unwrap();
        assert_eq!(s.code(), Some(145), "{s}");
    }
    use std::io::Write as _;
    use std::process::Command;
    use std::process::Stdio;

    /// The sample program's start and a call, under the profile with each kind of thing added
    /// in turn, and once without the sandbox: which one it needs, for a start that fails in the
    /// sandbox (#1683). Says what each got and never fails; CI runs it when the plugin tests failed on macOS.
    #[test]
    #[ignore = "a report for CI's log: COXSWAIN_SANDBOX_REPORT"]
    fn what_the_sample_needs_in_the_sandbox() {
        if std::env::var_os("COXSWAIN_SANDBOX_REPORT").is_none() {
            return;
        }
        let name = "plugin_program";
        let test = std::env::current_exe().unwrap();
        let Some(entry) = test
            .ancestors()
            .map(|a| a.join("examples").join(name))
            .find(|e| e.is_file())
        else {
            eprintln!("no {name} built");
            return;
        };
        let entry = std::fs::canonicalize(entry).unwrap();
        let dir = entry.parent().unwrap().to_path_buf();
        // `open-text` of a file of 5 bytes, its size and read answered, then `text`.
        let call: &[u8] = b"{\"call\":\"open-text\",\"kind\":\"lines\"}\n{\"size\":5}\n{\"read\":5}\nabcd\n{\"call\":\"text\"}\n";
        let added: &[(&str, &str)] = &[
            ("as it is", ""),
            ("mach-lookup", "(allow mach-lookup)"),
            ("file-read* everywhere", "(allow file-read*)"),
            (
                "file-map-executable everywhere",
                "(allow file-map-executable)",
            ),
            (
                "/dev",
                "(allow file-read* file-write* file-ioctl (subpath \"/dev\"))",
            ),
            ("file-ioctl", "(allow file-ioctl)"),
            ("file-write*", "(allow file-write*)"),
            ("iokit", "(allow iokit-open iokit-get-properties)"),
            ("sysctl-read everywhere", "(allow sysctl-read)"),
            ("sysctl-write", "(allow sysctl-write)"),
            (
                "ipc-posix",
                "(allow ipc-posix-shm-read-data ipc-posix-shm-write-data ipc-posix-shm-read-metadata ipc-posix-sem)",
            ),
            (
                "process-fork, process-info*, signal",
                "(allow process-fork process-info* signal)",
            ),
            ("process-exec", "(allow process-exec)"),
            ("user-preference-read", "(allow user-preference-read)"),
            (
                "system-socket, system-fsctl, system-info",
                "(allow system-socket system-fsctl system-info)",
            ),
            ("network*", "(allow network*)"),
            ("allow default", "(allow default)"),
        ];
        let mut runs: Vec<(String, Option<String>, bool)> = Vec::new();
        for (what, more) in added {
            runs.push((
                format!("profile + {what}"),
                Some(format!("{PROFILE}{more}\n")),
                true,
            ));
        }
        runs.push((
            "profile as it is, no memory limit".into(),
            Some(PROFILE.to_string()),
            false,
        ));
        runs.push((
            "profile + allow default, no memory limit".into(),
            Some(format!("{PROFILE}(allow default)\n")),
            false,
        ));
        runs.push(("no sandbox".into(), None, true));
        for (what, profile, limit) in runs {
            for input in [&b""[..], call] {
                let mut c = match &profile {
                    Some(p) => {
                        let mut c = Command::new(SANDBOX_EXEC);
                        c.arg("-D")
                            .arg(format!("ENTRY={}", entry.display()))
                            .arg("-D")
                            .arg(format!("DIR={}", dir.display()))
                            .arg("-p")
                            .arg(p)
                            .arg(&entry);
                        c
                    }
                    None => Command::new(&entry),
                };
                c.env_clear()
                    .current_dir(&dir)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                if limit {
                    // SAFETY: only setrlimit, between fork and exec, as the plugin code does.
                    unsafe {
                        std::os::unix::process::CommandExt::pre_exec(&mut c, || {
                            let r = libc::rlimit {
                                rlim_cur: crate::plugins::program::MEMORY as libc::rlim_t,
                                rlim_max: crate::plugins::program::MEMORY as libc::rlim_t,
                            };
                            libc::setrlimit(libc::RLIMIT_AS, &r);
                            Ok(())
                        });
                    }
                }
                let mut child = c.spawn().unwrap();
                let mut stdin = child.stdin.take().unwrap();
                let _ = stdin.write_all(input);
                drop(stdin);
                let o = child.wait_with_output().unwrap();
                let tail = |b: &[u8]| {
                    let s = String::from_utf8_lossy(b);
                    let s: Vec<char> = s.trim().chars().collect();
                    s[s.len().saturating_sub(600)..]
                        .iter()
                        .collect::<String>()
                        .replace('\n', " | ")
                };
                eprintln!(
                    "SANDBOX {what}, {}: {} out: {} err: {}",
                    if input.is_empty() {
                        "start only"
                    } else {
                        "a call"
                    },
                    o.status,
                    tail(&o.stdout),
                    tail(&o.stderr)
                );
            }
        }
    }
}
