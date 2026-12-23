//! Plugins (#863): previews of file formats Coxswain does not read itself, as sealed WebAssembly
//! components or, later, separate programs. Behind the cargo feature `plugins`, off by default
//! until #1206: no release carries it yet.
//!
//! The contract is `wit/preview.wit` in this crate (`coxswain:preview@0.2.0`): a plugin opens a
//! session on a file and answers each user event with the next view, in the blocks both apps
//! draw (`crate::preview`), or a sealed web view in the desktop app.

#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod cache;
/// No engine, so nothing compiled to keep (#1198).
#[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
pub mod cache {
    pub static UNUSABLE: std::sync::Mutex<Option<(std::path::PathBuf, String)>> = std::sync::Mutex::new(None);
    pub fn forget(_wasm: &[u8]) {}
}
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod check;
pub mod content;
pub mod install;
pub mod limits;
pub mod manifest;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod parallel;
pub mod registry;
pub mod run;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
mod wasi;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod session;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod svg;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
mod wasm;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod program;
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub mod sandbox;

#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub use session::{KIND, Live, MAX_SESSIONS, kind_of, plugin_kind};
#[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
pub use wasm::Plugin;

/// First thing in each app's `main`: a run started to compile a plugin (#1201) compiles and
/// exits, one started to draw a plugin's SVG (#1289) draws and exits; any other makes the app
/// the program that does both in a child process.
pub fn start() {
    #[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
    {
        svg::start();
        cache::start();
    }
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
    /// many bytes past them were dropped; a program's stderr, its last 64 KiB and how many bytes
    /// before them.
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

/// No engine on these systems yet (#1198): loading says so, and no session ever opens.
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
}

#[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
pub use stub::{KIND, Live, MAX_SESSIONS, kind_of, plugin_kind};

/// A plugin's session where there is no engine: none can be made.
#[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
mod stub {
    use crate::preview::{Arena, Error, Event, Files, Kind, Next, Offer, Preview, Want};
    pub const KIND: &str = "plugin";
    pub const MAX_SESSIONS: usize = 4;
    pub fn kind_of(id: &str) -> String {
        format!("{KIND}:{id}")
    }
    pub fn plugin_kind(kind: &str) -> Option<Option<&str>> {
        if kind == KIND {
            return Some(None);
        }
        kind.strip_prefix(KIND).and_then(|r| r.strip_prefix(':')).map(Some)
    }
    #[derive(Debug)]
    pub enum Live {}
    impl Live {
        pub fn plugin(&self) -> &str {
            match *self {}
        }
        pub fn web_folder(&self) -> &std::path::Path {
            match *self {}
        }
        pub fn open_text_with(_: &super::Plugin, _: &super::registry::Claim, _: Files, _: &super::Limits) -> Result<Live, super::Error> {
            Err(super::Error::NoEngine)
        }
        pub fn all_text(&mut self) -> Result<String, super::Error> {
            match *self {}
        }
    }
    impl Preview for Live {
        fn open(_: Files, _: &str, _: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
            Err(Error::Failed(super::Error::NoEngine.to_string()))
        }
        fn open_text(_: Files, _: &str) -> Result<Self, Error> {
            Err(Error::Failed(super::Error::NoEngine.to_string()))
        }
        fn event(&mut self, _: Event<'_>) -> Result<Next, Error> {
            match *self {}
        }
        fn view<'s>(&'s self, _: &mut Arena<'s>) {
            match *self {}
        }
        fn fetch(&mut self, _: u32, _: u32, _: Want) -> Result<(), Error> {
            match *self {}
        }
        fn chunk<'s>(&'s self, _: &mut Arena<'s>) {
            match *self {}
        }
        fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
            match *self {}
        }
    }
}

#[cfg(test)]
#[test]
fn a_broken_contract_reads_as_one_short_line() {
    let e = |m: &[&str]| Error::Contract(m.iter().map(|s| s.to_string()).collect()).to_string();
    assert_eq!(e(&[]), "the plugin broke the contract");
    assert_eq!(e(&["a"]), "the plugin broke the contract: a");
    assert_eq!(e(&["a", "b", "c"]), "the plugin broke the contract: a (and 2 more)");
}

#[cfg(all(test, not(any(target_os = "openbsd", target_os = "netbsd"))))]
mod tests;
