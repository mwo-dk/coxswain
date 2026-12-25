//! The secrets the settings name by an environment variable (#1745): `[search] meaning_key_env`
//! and `ask_key_env`, and a store's `access_key_id_env`, `secret_key_env`, `session_token_env`
//! and `connection_string_env`. Each is read here, once, and kept in memory.
//!
//! On macOS a program in the sandbox can still read any of the user's processes' arguments and
//! environment (`kern.procargs2`), which the system's sandbox does not cover. What the kernel
//! answers there is the environment block the process was started with, at the top of its
//! stack, not the environment it has since (`setenv` and `unsetenv` leave that block as it
//! was). So on macOS, once a variable is read, its value's bytes in that block are overwritten
//! with zeros, in place, and the variable is removed from the environment, so no program
//! Coxswain starts gets it either. The index helper, which makes vectors with the meaning
//! server's key, is handed the search settings' two keys over its stdin when an app starts it
//! (`hand_to`, `take_handed`), never in its environment; started otherwise (by launchd), it
//! wipes what its own environment holds as the first thing it does.
//!
//! On the other systems nothing is changed: their sandboxes keep a program from other
//! processes' environments (Landlock leaves it no `/proc`, Capsicum no `kern.proc`), and a
//! shell or tool started from Coxswain keeps the variables it had.

use std::collections::BTreeMap;
use std::sync::Mutex;

/// The values read, by variable: None when it was not set (or not text). Only while
/// `hides()`: elsewhere each read asks the environment.
static KEPT: Mutex<BTreeMap<String, Option<String>>> = Mutex::new(BTreeMap::new());

/// For the macOS test that a program in the sandbox cannot read such a secret: the library's
/// own tests read and set variables freely, so they hide only once this is set.
#[cfg(test)]
pub(crate) static HIDE_IN_TESTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn hides() -> bool {
    #[cfg(test)]
    if !HIDE_IN_TESTS.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    cfg!(target_os = "macos")
}

/// The value of the variable `name` (a `*_env` setting), as Coxswain was started with it. On
/// macOS read once and kept: the first read wipes it from the process's environment.
pub fn var(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = kept.get(name) {
        return v.clone();
    }
    if !hides() {
        return std::env::var(name).ok();
    }
    let v = std::env::var(name).ok();
    wipe(name);
    kept.insert(name.to_string(), v.clone());
    v
}

/// Every variable `config` names for a secret read now (and so on macOS wiped): called as the
/// settings are loaded, before Coxswain starts any program.
pub(crate) fn read_named(config: &crate::config::Config) {
    read_search(&config.search);
    for s in &config.storage.stores {
        for n in [&s.access_key_id_env, &s.secret_key_env, &s.session_token_env, &s.connection_string_env] {
            let _ = var(n);
        }
    }
}

/// `read_named` for the search settings alone.
pub(crate) fn read_search(search: &crate::config::SearchConfig) {
    for n in [&search.meaning_key_env, &search.ask_key_env] {
        let _ = var(n);
    }
}

/// The variable that tells the index helper its keys come on its stdin. It holds no secret.
const ON_STDIN: &str = "COXSWAIN_KEYS_ON_STDIN";
/// The most `take_handed` reads.
const MAX_HANDED: u64 = 64 * 1024;

/// The keys `search` names (`meaning_key_env`, `ask_key_env`), set up to be handed to the index
/// helper `c` will start: what to write to its stdin once it has started, which is then a pipe.
/// None, and `c` unchanged, where nothing is wiped (the helper has them in its environment,
/// as the app does) or neither is set.
pub(crate) fn hand_to(c: &mut std::process::Command, search: &crate::config::SearchConfig) -> Option<Vec<u8>> {
    if !hides() {
        return None;
    }
    let keys: BTreeMap<&str, String> = [&search.meaning_key_env, &search.ask_key_env]
        .into_iter()
        .filter_map(|n| Some((n.as_str(), var(n)?)))
        .collect();
    if keys.is_empty() {
        return None;
    }
    c.env(ON_STDIN, "1").stdin(std::process::Stdio::piped());
    serde_json::to_vec(&keys).ok()
}

/// In the index helper, first of all: the keys an app handed it on stdin (`hand_to`), kept as
/// read. Nothing when it was started without them.
pub(crate) fn take_handed() {
    if std::env::var_os(ON_STDIN).is_none() {
        return;
    }
    // SAFETY: the helper's first step, before it starts a thread.
    unsafe { std::env::remove_var(ON_STDIN) };
    let mut text = Vec::new();
    let _ = std::io::Read::read_to_end(&mut std::io::Read::take(std::io::stdin().lock(), MAX_HANDED), &mut text);
    keep_handed(&text);
}

fn keep_handed(text: &[u8]) {
    let Ok(keys) = serde_json::from_slice::<BTreeMap<String, String>>(text) else { return };
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    for (k, v) in keys {
        // Its environment holds none from the app, but one launchd gave it all the same.
        if hides() {
            wipe(&k);
        }
        kept.insert(k, Some(v));
    }
}

/// `name`'s value overwritten with zeros where the process's environment holds it, every copy,
/// then the variable removed. The value's own bytes, not the pointers to them: those are what
/// `kern.procargs2` reads, from the block the process started with.
#[cfg(target_os = "macos")]
fn wipe(name: &str) {
    let prefix = format!("{name}=");
    // SAFETY: `environ` is the null-ended array of the process's variables, each a C string
    // that stays where it is until the variable is changed; only the bytes after `=` are
    // written, each within its own string, before `remove_var` takes the pointer away. Done as
    // the settings are read, at the start; the only reader of these variables is this module.
    unsafe {
        let env = *libc::_NSGetEnviron();
        if !env.is_null() {
            let mut i = 0;
            loop {
                let p = *env.add(i);
                if p.is_null() {
                    break;
                }
                let s = std::ffi::CStr::from_ptr(p).to_bytes();
                if s.starts_with(prefix.as_bytes()) {
                    let v = p.add(prefix.len()).cast::<u8>();
                    for j in 0..s.len() - prefix.len() {
                        std::ptr::write_volatile(v.add(j), 0);
                    }
                }
                i += 1;
            }
        }
        std::env::remove_var(name);
    }
}

#[cfg(not(target_os = "macos"))]
fn wipe(_name: &str) {}

#[cfg(test)]
mod tests {
    /// Handed over, a key is what the helper reads, ahead of its environment.
    #[test]
    fn a_handed_key_is_read_ahead_of_the_environment() {
        let name = "COXSWAIN_TEST_HANDED_KEY_1745";
        assert_eq!(super::var(name), None);
        super::keep_handed(format!("{{\"{name}\":\"handed\"}}").as_bytes());
        assert_eq!(super::var(name).as_deref(), Some("handed"));
        super::keep_handed(b"not json");
        assert_eq!(super::var(name).as_deref(), Some("handed"));
    }
}
