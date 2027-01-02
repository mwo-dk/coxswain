//! Plugins (#863): previews of file formats Coxswain does not read itself, as sealed WebAssembly
//! components or separate programs. Behind the cargo feature `plugins`, on by default (#1206).
//!
//! The contract is `wit/preview.wit` in this crate (`coxswain:preview@0.2.0`): a plugin opens a
//! session on a file and answers each user event with the next view, in the blocks both apps
//! draw (`crate::preview`), or a sealed web view in the desktop app.
//!
//! Two engines run them, with the same contract, seal and limits: wasmtime, which compiles them,
//! and on OpenBSD and NetBSD, where it does not run, wasmi, which interprets them (#1198,
//! `interp`; `cfg(wasmtime)` is made by `build.rs`). A program carries the one of its system; the
//! tests have wasmi everywhere, so it is tested on every system too.

#[cfg(wasmtime)]
pub mod cache;
#[cfg(any(test, not(wasmtime)))]
mod cabi;
pub mod check;
pub mod content;
mod engine;
mod handed;
pub mod install;
#[cfg(any(test, not(wasmtime)))]
mod interp;
pub mod limits;
pub mod manifest;
pub mod parallel;
mod process;
pub mod registry;
pub mod run;
mod screen;
pub mod session;
pub mod svg;
mod types;
#[cfg(wasmtime)]
mod wasi;
#[cfg(any(test, not(wasmtime)))]
mod wasi_interp;
#[cfg(wasmtime)]
mod wasm;
pub mod program;
#[cfg(unix)]
mod by_path;
pub mod sandbox;
mod watched;

pub use engine::Plugin;
pub use session::{KIND, Live, MAX_SESSIONS, kind_of, plugin_kind};

#[cfg(test)]
thread_local! {
    /// How many engines this thread made, of either kind.
    static ENGINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// First thing in each app's `main`: a run started to compile a plugin (#1201) compiles and
/// exits, one started to draw a plugin's SVG (#1289) draws and exits; any other makes the app
/// the program that does both in a child process.
pub fn start() {
    svg::start();
    #[cfg(wasmtime)]
    cache::start();
}

/// What one call may use.
#[derive(Debug, Clone)]
pub struct Limits {
    /// The plugin's memory, all its memories together at their largest, in bytes.
    pub memory: usize,
    /// WebAssembly instructions, roughly one fuel each with wasmtime (with wasmi, sized for
    /// interpreters: `interp::SCALE`); reads cost fuel by their size.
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
    /// many bytes past them were dropped; a program's stderr, its last 64 KiB and how many bytes
    /// before them.
    pub output: Vec<u8>,
    pub output_dropped: u64,
    /// Of `fuel`, what calls to the host (reads, WASI) cost, for tests that weigh the
    /// WebAssembly part alone.
    #[cfg(test)]
    pub host: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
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
            // a preview and `--plugin test` alike.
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

#[cfg(test)]
#[test]
fn a_broken_contract_reads_as_one_short_line() {
    let e = |m: &[&str]| Error::Contract(m.iter().map(|s| s.to_string()).collect()).to_string();
    assert_eq!(e(&[]), "the plugin broke the contract");
    assert_eq!(e(&["a"]), "the plugin broke the contract: a");
    assert_eq!(e(&["a", "b", "c"]), "the plugin broke the contract: a (and 2 more)");
}

#[cfg(test)]
mod tests;
