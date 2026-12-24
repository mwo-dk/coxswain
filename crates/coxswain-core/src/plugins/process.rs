//! The limits a plugin's child processes set on themselves, and the watch their parent keeps:
//! shared with SQL's child (`crate::process_limits`).

pub(super) use crate::process_limits::limit_process;
// The parent's watch: macOS's, and the tests'.
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
pub(super) use crate::process_limits::past;
#[cfg(target_os = "macos")]
pub(super) use crate::process_limits::resident;
