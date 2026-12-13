//! Plugins (#863): readers of file formats Coxswain does not read itself, as sealed WebAssembly
//! components or, later, separate programs. Behind the cargo feature `plugins`, off by default
//! until #1206: no release carries it yet.
//!
//! The contract is `wit/plugin.wit` in this crate.

#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod cache;
/// No engine, so nothing compiled to keep (#1198).
#[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
pub mod cache {
    pub fn forget(_wasm: &[u8]) {}
}
pub mod content;
pub mod install;
pub mod limits;
pub mod manifest;
pub mod registry;
pub mod run;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
mod wasi;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
mod wasm;

pub use content::Preview;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub use wasm::Plugin;

/// First thing in each app's `main`: a run started to compile a plugin (#1201) compiles and
/// exits; any other makes the app the program that compiles plugins in a child process.
pub fn start() {
    #[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
    cache::start();
}

/// What one call may use.
#[derive(Debug, Clone)]
pub struct Limits {
    /// The plugin's memory, all its memories together at their largest, in bytes.
    pub memory: usize,
    /// WebAssembly instructions, roughly one fuel each; reads cost fuel by their size.
    pub fuel: u64,
    /// The `.wasm` file's size, refused before it is compiled.
    pub wasm_bytes: usize,
    /// Wall time for one call, against what fuel cannot count (slow disks, costly host work).
    /// Checked in the plugin's code only: a host read that blocks (a hung network file system)
    /// holds the call until it returns.
    pub deadline: std::time::Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            memory: 256 * 1024 * 1024,
            fuel: 5_000_000_000,
            wasm_bytes: 64 * 1024 * 1024,
            deadline: std::time::Duration::from_secs(10),
        }
    }
}

/// What one call used, against its `Limits`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub fuel: u64,
    /// All the plugin's memories together, at their largest.
    pub memory: usize,
    /// What the plugin wrote to stdout and stderr (WASI), its first 64 KiB as written, and how
    /// many bytes past them were dropped.
    pub output: Vec<u8>,
    pub output_dropped: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// This system has no WebAssembly engine built in yet (OpenBSD and NetBSD, #1198).
    NoEngine,
    /// The `.wasm` file is larger than the limit.
    TooLarge,
    /// Not a component, or one that imports what the contract does not give.
    Load(String),
    /// It could not be loaded for a reason that may pass (the compile ran out of time, the
    /// compiler could not be started, Coxswain was updated while it ran): tried again later.
    Again(String),
    /// A handed file could not be read.
    Io(String),
    OutOfFuel,
    /// The call ran past its deadline.
    TimedOut,
    OutOfMemory,
    /// The plugin stopped: a panic, `unreachable`, a stack overflow, a bad read.
    Trap(String),
    /// The plugin said why it cannot read the file.
    Plugin(String),
    /// What the plugin returned breaks the contract's limits or shapes: every rule it broke, at
    /// most `content::MAX_PROBLEMS`.
    Contract(Vec<String>),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NoEngine => write!(f, "plugins cannot run on this system yet"),
            Error::TooLarge => write!(f, "the plugin's file is too large"),
            Error::Load(m) => write!(f, "the plugin cannot be loaded: {m}"),
            Error::Again(m) => write!(f, "the plugin cannot be loaded now: {m}"),
            Error::Io(m) => write!(f, "the file cannot be read: {m}"),
            Error::OutOfFuel => write!(f, "the plugin ran out of fuel"),
            Error::TimedOut => write!(f, "the plugin took too long"),
            Error::OutOfMemory => write!(f, "the plugin ran out of memory"),
            Error::Trap(m) => write!(f, "the plugin stopped: {m}"),
            Error::Plugin(m) => write!(f, "{m}"),
            // The first reason and how many more, in English like the rest: one short line for
            // a preview; `--plugin test` lists them all.
            Error::Contract(m) => {
                write!(f, "the plugin broke the contract")?;
                match m.as_slice() {
                    [] => Ok(()),
                    [one] => write!(f, ": {one}"),
                    [one, more @ ..] => write!(f, ": {one} (and {} more)", more.len()),
                }
            }
        }
    }
}

impl std::error::Error for Error {}

/// No engine on these systems yet (#1198): loading says so.
#[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
pub struct Plugin(());

#[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
impl Plugin {
    pub fn load(_wasm: &[u8], _limits: &Limits) -> Result<Plugin, Error> {
        Err(Error::NoEngine)
    }
    pub fn load_cached(_wasm: &[u8], _limits: &Limits) -> Result<Plugin, Error> {
        Err(Error::NoEngine)
    }
    pub fn preview(
        &self,
        _kind: &str,
        _files: Vec<std::fs::File>,
        _limits: &Limits,
    ) -> Result<Preview, Error> {
        Err(Error::NoEngine)
    }
    pub fn preview_measured(
        &self,
        _kind: &str,
        _files: Vec<std::fs::File>,
        _limits: &Limits,
    ) -> (Result<Preview, Error>, Usage) {
        (Err(Error::NoEngine), Usage::default())
    }
}

#[cfg(test)]
#[test]
fn a_broken_contract_reads_as_one_short_line() {
    let e = |m: &[&str]| Error::Contract(m.iter().map(|s| s.to_string()).collect()).to_string();
    assert_eq!(e(&[]), "the plugin broke the contract");
    assert_eq!(e(&["a"]), "the plugin broke the contract: a");
    assert_eq!(
        e(&["a", "b", "c"]),
        "the plugin broke the contract: a (and 2 more)"
    );
}

#[cfg(all(test, not(any(target_os = "openbsd", target_os = "netbsd"))))]
mod tests;
