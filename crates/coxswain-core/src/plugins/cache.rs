//! Compiled plugins kept per Coxswain version (#1201): Cranelift's code for a component, made
//! once (at install, or at first use when it is missing) in a child process stopped on a
//! deadline, and loaded from the cache folder after that.
//!
//! wasmtime's `deserialize` runs whatever machine code it is given, so a cache file is trusted
//! only when it is wholly ours: a plain file (no link) in our own folder, named by its key, with
//! our header (magic, the full key, the body's length and SHA-256) checked in full before
//! wasmtime sees a byte. The key covers the plugin's SHA-256, Coxswain's version and the
//! engine's settings (wasmtime's compatibility hash), so another plugin, another version or
//! another engine never meets the file. Anything else in its place is deleted and compiled
//! again. Files are written to a temporary name and renamed, so a reader never sees half of
//! one. The folder is capped: the oldest files go first.

use super::Error;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The hidden argument the apps start themselves with to compile one plugin: the `.wasm` on
/// stdin; the child writes its cache file, which the parent then checks like any other.
pub const ARG: &str = "--plugin-compile";
const MAGIC: &[u8; 8] = b"CXPLGC01";
const HEADER: usize = 8 + 32 + 8 + 32;
/// One compiled plugin at most, and the folder at most: the oldest go past it.
const MAX_FILE: u64 = 256 * 1024 * 1024;
pub const MAX_FOLDER: u64 = 1024 * 1024 * 1024;
/// A compile in the child process at most; it is stopped past this.
pub const DEADLINE: Duration = Duration::from_secs(60);
/// Temporary files a stopped writer left are deleted after this.
const STALE: Duration = Duration::from_secs(24 * 3600);
const SUFFIX: &str = ".cwasm";

/// Where compiled plugins are kept: the cache folder's `plugins/` (Disk use lists it).
pub fn folder() -> Option<PathBuf> {
    crate::helper::folder().map(|d| d.join("plugins"))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What a compiled plugin is for: this plugin, this Coxswain, this engine.
#[derive(Clone)]
pub(super) struct Key {
    wasm: [u8; 32],
    full: [u8; 32],
}

impl Key {
    pub(super) fn new(engine: &wasmtime::Engine, wasm: &[u8]) -> Key {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        engine.precompile_compatibility_hash().hash(&mut h);
        let plugin: [u8; 32] = Sha256::digest(wasm).into();
        let mut k = Sha256::new();
        k.update(b"coxswain plugin cache\0");
        k.update(crate::update::VERSION.as_bytes());
        k.update(b"\0");
        k.update(h.finish().to_le_bytes());
        k.update(plugin);
        Key {
            wasm: plugin,
            full: k.finalize().into(),
        }
    }

    /// The file's name: the plugin's hash first, so removing a plugin finds its files.
    fn name(&self) -> String {
        format!("{}-{}{SUFFIX}", hex(&self.wasm), hex(&self.full[..16]))
    }
}

/// The compiled code for `key` in `dir`, when the file there is wholly ours and whole; a file
/// that is not is deleted.
pub(super) fn read(dir: &Path, key: &Key) -> Option<Vec<u8>> {
    let path = dir.join(key.name());
    let meta = std::fs::symlink_metadata(&path).ok()?;
    let ok = (|| {
        if !meta.is_file() || meta.len() < HEADER as u64 || meta.len() > MAX_FILE {
            return None;
        }
        let mut f = open_plain(&path).ok()?;
        if !f.metadata().ok()?.is_file() {
            return None;
        }
        let mut all = Vec::new();
        (&mut f).take(MAX_FILE + 1).read_to_end(&mut all).ok()?;
        let (head, body) = all.split_at_checked(HEADER)?;
        let len = u64::from_le_bytes(head[40..48].try_into().ok()?);
        let digest: [u8; 32] = Sha256::digest(body).into();
        (head[..8] == MAGIC[..]
            && head[8..40] == key.full
            && len == body.len() as u64
            && head[48..80] == digest)
            .then_some(())?;
        Some(all.split_off(HEADER))
    })();
    if ok.is_none() && !meta.is_dir() {
        let _ = std::fs::remove_file(&path);
    }
    ok
}

/// Opened to read without following a link (and, on Unix, without blocking on a pipe).
fn open_plain(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    o.open(path)
}

/// Writes `body` for `key` into `dir`: to a temporary name, on the disk, then renamed; then the
/// folder is brought back under its cap.
pub(super) fn write(dir: &Path, key: &Key, body: &[u8]) -> std::io::Result<()> {
    if body.len() as u64 > MAX_FILE - HEADER as u64 {
        return Err(std::io::Error::other(
            "the compiled plugin is too large to keep",
        ));
    }
    crate::fs::private(dir, None)?;
    let tmp = dir.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let done = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(MAGIC)?;
        f.write_all(&key.full)?;
        f.write_all(&(body.len() as u64).to_le_bytes())?;
        f.write_all(&Sha256::digest(body))?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, dir.join(key.name()))
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done?;
    trim(dir, MAX_FOLDER, &key.name());
    Ok(())
}

/// Deletes the oldest compiled plugins until `dir` holds at most `cap` bytes, never `keep`, and
/// temporary files older than a day.
fn trim(dir: &Path, cap: u64, keep: &str) {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(m) = e.metadata() else { continue };
        if !m.is_file() {
            continue;
        }
        let when = m.modified().unwrap_or(std::time::UNIX_EPOCH);
        if name.starts_with(".tmp-") {
            if when.elapsed().is_ok_and(|a| a > STALE) {
                let _ = std::fs::remove_file(e.path());
            }
        } else if name.ends_with(SUFFIX) && name != keep {
            files.push((when, m.len(), e.path()));
        } else if name == keep {
            files.push((std::time::SystemTime::now() + STALE, m.len(), e.path()));
        }
    }
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, len, path) in files {
        if total <= cap {
            break;
        }
        if path.file_name().is_some_and(|n| n == keep) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// Deletes every compiled copy of the plugin whose `.wasm` is `wasm` (its removal).
pub fn forget(wasm: &[u8]) {
    let Some(dir) = folder() else { return };
    let prefix = format!("{}-", hex(&Sha256::digest(wasm)));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// How the apps start a compile: themselves, with `ARG`. None in a program that has not
/// registered (a test, a library user): it compiles in its own process, under the tighter
/// caps (`wasm::IN_PROCESS`).
static COMPILER: OnceLock<Box<dyn Fn() -> Command + Send + Sync>> = OnceLock::new();

/// At the start of each app's `main`: when started with `ARG`, compiles and exits; otherwise
/// makes this program the one that compiles.
pub fn start() {
    if std::env::args_os().nth(1).is_some_and(|a| a == ARG) {
        std::process::exit(child());
    }
    if let Ok(exe) = std::env::current_exe() {
        set_compiler(move || {
            let mut c = crate::tools::command(&exe);
            c.arg(ARG);
            c
        });
    }
}

pub(super) fn set_compiler(f: impl Fn() -> Command + Send + Sync + 'static) {
    let _ = COMPILER.set(Box::new(f));
}

/// The child: reads the `.wasm` from stdin, compiles it under the child's caps and writes its
/// cache file. Exit 0 when written; 1 with the reason on stderr.
pub(super) fn child() -> i32 {
    let mut wasm = Vec::new();
    let got = std::io::stdin()
        .take(super::wasm::CHILD.wasm_bytes as u64 + 1)
        .read_to_end(&mut wasm)
        .map_err(|e| Error::Io(e.to_string()))
        .and_then(|_| {
            let dir = folder().ok_or_else(|| Error::Load("no cache folder".into()))?;
            let (engine, body) = super::wasm::compile(&wasm, &super::wasm::CHILD)?;
            write(&dir, &Key::new(&engine, &wasm), &body).map_err(|e| Error::Io(e.to_string()))
        });
    match got {
        Ok(()) => 0,
        Err(e) => {
            // The parent says *cannot be loaded* itself.
            match e {
                Error::Load(m) => eprintln!("{m}"),
                e => eprintln!("{e}"),
            }
            1
        }
    }
}

/// Deletes the cache file for `key` (one wasmtime refused).
pub(super) fn drop_file(dir: &Path, key: &Key) {
    let _ = std::fs::remove_file(dir.join(key.name()));
}

/// Compiles `wasm` in a child process into the cache folder, stopping it (by its own PID) past
/// `deadline`. None when no child can be started here: the caller compiles in its process.
pub(super) fn compile_in_child(wasm: &[u8], deadline: Duration) -> Option<Result<(), Error>> {
    run_child(COMPILER.get()?(), wasm, deadline)
}

/// `compile_in_child` with the child's command given.
pub(super) fn run_child(
    mut c: Command,
    wasm: &[u8],
    deadline: Duration,
) -> Option<Result<(), Error>> {
    c.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = c.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let wasm = wasm.to_vec();
    // A child that stops reading cannot hold the write: it runs on a thread of its own.
    let feeder = std::thread::spawn(move || {
        let _ = stdin.write_all(&wasm);
    });
    let mut stderr = child.stderr.take()?;
    let said = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = (&mut stderr).take(4096).read_to_end(&mut s);
        // The rest is read and dropped, so the child never blocks on a full pipe.
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        String::from_utf8_lossy(&s).into_owned()
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if started.elapsed() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let _ = feeder.join();
    let said = said.join().unwrap_or_default();
    Some(match status {
        None => Err(Error::Load(format!(
            "compiling took longer than {} s",
            deadline.as_secs()
        ))),
        Some(s) if s.success() => Ok(()),
        Some(_) => Err(Error::Load(super::content::plain_error(
            said.lines().next().unwrap_or("the compile stopped"),
        ))),
    })
}

#[cfg(test)]
mod tests;
