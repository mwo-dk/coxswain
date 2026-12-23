//! macOS: the system's sandbox, in its profile language, applied by `/usr/bin/sandbox-exec`
//! before it runs the program (the same `sandbox_init` underneath, but in a process of its own:
//! nothing of the sandbox library runs between Coxswain's fork and exec). The profile denies
//! everything, then lets the program read its own folder and the system's libraries, map them
//! to run, and run its own entry once.

use std::path::Path;
use std::process::Command;

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// The profile: `ENTRY` and `DIR` are given as parameters, so no path is written into it. The
/// data volume under `/System` (every user file again, by its firmlink) is denied after the
/// rest, as a later rule wins.
const PROFILE: &str = r#"(version 1)
(deny default)
(allow process-exec (literal (param "ENTRY")))
(allow file-read* file-map-executable
  (subpath (param "DIR"))
  (subpath "/usr/lib")
  (subpath "/System")
  (subpath "/Library/Apple")
  (subpath "/private/var/db/dyld"))
(allow file-read* (subpath "/usr/share") (literal "/dev/null") (literal "/dev/urandom") (literal "/dev/random") (literal "/private/etc/localtime"))
(allow file-read-metadata)
(deny file-read* file-map-executable (subpath "/System/Volumes/Data"))
(allow file-write-data (literal "/dev/null"))
(allow sysctl-read)
(allow process-info* (target self))
(allow signal (target self))
"#;

pub(super) fn ready() -> Result<(), String> {
    if Path::new(SANDBOX_EXEC).is_file() { Ok(()) } else { Err(format!("{SANDBOX_EXEC} is missing")) }
}

/// The command that runs `entry` in `dir`'s sandbox: its paths as the system resolves them
/// (`/var` is `/private/var`), as the profile matches those.
pub(crate) fn command(entry: &Path, dir: &Path) -> std::io::Result<Command> {
    let (entry, dir) = (std::fs::canonicalize(entry)?, std::fs::canonicalize(dir)?);
    let mut c = Command::new(SANDBOX_EXEC);
    let param = |k: &str, p: &Path| {
        let mut s = std::ffi::OsString::from(format!("{k}="));
        s.push(p);
        s
    };
    c.arg("-D").arg(param("ENTRY", &entry)).arg("-D").arg(param("DIR", &dir)).arg("-p").arg(PROFILE).arg(&entry);
    Ok(c)
}
