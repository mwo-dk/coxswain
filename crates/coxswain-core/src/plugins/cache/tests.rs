//! The compiled cache: only our own whole files are taken, the folder stays under its cap, and a
//! compile that hangs is stopped. The tests that compile use the sample plugin
//! (COXSWAIN_SAMPLE_PLUGIN, as `plugins::tests`).

use super::super::{Limits, Plugin, wasm};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder of its own under the temporary folder, removed when dropped.
struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "coxswain-plugin-cache-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn engine() -> wasmtime::Engine {
    wasmtime::Engine::default()
}

fn sample() -> Vec<u8> {
    let path = std::env::var_os("COXSWAIN_SAMPLE_PLUGIN")
        .expect("COXSWAIN_SAMPLE_PLUGIN: build the sample with plugins/build.sh and set it to the path it prints");
    std::fs::read(path).expect("read the sample plugin")
}

#[test]
fn a_file_is_taken_back_only_when_whole_and_under_its_own_key() {
    let d = Dir::new();
    let (a, b) = (
        Key::new(&engine(), b"plugin a"),
        Key::new(&engine(), b"plugin b"),
    );
    write(&d.0, &a, b"compiled a").unwrap();
    assert_eq!(read(&d.0, &a).as_deref(), Some(&b"compiled a"[..]));
    assert_eq!(read(&d.0, &b), None);

    // A body changed after it was written: refused and deleted.
    let path = d.0.join(a.name());
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(read(&d.0, &a), None);
    assert!(!path.exists(), "a damaged file is deleted");

    // Another key's file under this key's name: refused.
    write(&d.0, &b, b"compiled b").unwrap();
    std::fs::rename(d.0.join(b.name()), &path).unwrap();
    assert_eq!(read(&d.0, &a), None);

    // A file not written by us (no header), a short one, and one cut short.
    for junk in [
        &b"\x7fELF not ours at all, long enough to pass for a header, surely, yes........."[..],
        b"CXPLGC01",
    ] {
        std::fs::write(&path, junk).unwrap();
        assert_eq!(read(&d.0, &a), None);
    }
    write(&d.0, &a, b"compiled a").unwrap();
    let whole = std::fs::read(&path).unwrap();
    std::fs::write(&path, &whole[..whole.len() - 1]).unwrap();
    assert_eq!(read(&d.0, &a), None);
}

#[cfg(unix)]
#[test]
fn a_link_in_the_cache_is_never_followed() {
    let d = Dir::new();
    let a = Key::new(&engine(), b"plugin a");
    write(&d.0, &a, b"compiled a").unwrap();
    let real = d.0.join("elsewhere");
    std::fs::rename(d.0.join(a.name()), &real).unwrap();
    std::os::unix::fs::symlink(&real, d.0.join(a.name())).unwrap();
    assert_eq!(read(&d.0, &a), None);
    assert!(real.exists(), "what the link pointed at is left alone");
}

#[test]
fn the_key_names_the_plugin_and_the_engine_settings() {
    let e = engine();
    assert_eq!(Key::new(&e, b"x").full, Key::new(&e, b"x").full);
    assert_ne!(Key::new(&e, b"x").full, Key::new(&e, b"y").full);
    let mut c = wasmtime::Config::new();
    c.consume_fuel(true);
    assert_ne!(
        Key::new(&wasmtime::Engine::new(&c).unwrap(), b"x").full,
        Key::new(&e, b"x").full
    );
    assert!(
        Key::new(&e, b"x")
            .name()
            .starts_with(&hex(&Sha256::digest(b"x")))
    );
}

#[test]
fn compiling_on_every_core_keeps_the_key() {
    // The child compiles in parallel, the app does not: the same files must serve both.
    let one = wasm::engine_with(false).unwrap();
    let all = wasm::engine_with(true).unwrap();
    assert_eq!(Key::new(&one, b"x").full, Key::new(&all, b"x").full);
}

#[test]
fn the_oldest_go_when_the_folder_is_past_its_cap() {
    let d = Dir::new();
    let keys: Vec<Key> = (0..4u8).map(|i| Key::new(&engine(), &[i])).collect();
    for (i, k) in keys.iter().enumerate() {
        write(&d.0, k, &[0; 1000]).unwrap();
        // Ages apart, oldest first, whatever the file system's clock resolution.
        let f = std::fs::File::options()
            .write(true)
            .open(d.0.join(k.name()))
            .unwrap();
        f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000 + i as u64))
            .unwrap();
    }
    std::fs::write(d.0.join(".tmp-1-1"), b"left by a stopped writer").unwrap();
    let f = std::fs::File::options()
        .write(true)
        .open(d.0.join(".tmp-1-1"))
        .unwrap();
    f.set_modified(std::time::UNIX_EPOCH).unwrap();
    trim(&d.0, 2 * (1000 + HEADER as u64), &keys[0].name());
    let left: Vec<bool> = keys.iter().map(|k| d.0.join(k.name()).exists()).collect();
    assert_eq!(
        left,
        [true, false, false, true],
        "the newest stays, and the one just written"
    );
    assert!(!d.0.join(".tmp-1-1").exists());
}

/// Not a test on its own: the child the tests below start, this test binary run on this test
/// alone, told by `CHILD` what to be.
#[test]
fn child_entry() {
    match std::env::var("COXSWAIN_TEST_COMPILE_CHILD").as_deref() {
        Ok("hang") => loop {
            std::thread::sleep(Duration::from_secs(1));
        },
        Ok("compile") => std::process::exit(child()),
        _ => {}
    }
}

fn child_command(what: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args([
        "--exact",
        "plugins::cache::tests::child_entry",
        "--test-threads=1",
    ])
    .env("COXSWAIN_TEST_COMPILE_CHILD", what);
    c
}

#[test]
fn a_compile_that_hangs_is_stopped_at_its_deadline() {
    let got = run_child(child_command("hang"), b"\0asm", Duration::from_millis(300)).unwrap();
    assert!(
        matches!(&got, Err(Error::Load(m)) if m.contains("longer")),
        "{got:?}"
    );
}

#[test]
fn a_compile_in_the_child_is_kept_and_loaded_from_the_cache() {
    let wasm = sample();
    let dir = folder().unwrap();
    let key = Key::new(&wasm::engine_with(false).unwrap(), &wasm);
    drop_file(&dir, &key);
    let got = run_child(child_command("compile"), &wasm, crate::test_limit(DEADLINE)).unwrap();
    assert_eq!(got, Ok(()));
    let file = dir.join(key.name());
    assert!(file.exists(), "the child wrote the cache file");
    let written = std::fs::metadata(&file).unwrap().modified().unwrap();
    Plugin::load_cached(&wasm, &Limits::default()).unwrap();
    assert_eq!(
        std::fs::metadata(&file).unwrap().modified().unwrap(),
        written,
        "loaded from the cache, not compiled again"
    );

    // Damaged: compiled again (in this process, no child registered), and kept whole.
    let mut bytes = std::fs::read(&file).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xff;
    std::fs::write(&file, &bytes).unwrap();
    Plugin::load_cached(&wasm, &Limits::default()).unwrap();
    assert!(read(&dir, &key).is_some(), "a whole file again");

    // A plugin's removal takes its compiled code.
    forget(&wasm);
    assert!(!file.exists());
}

#[test]
fn a_child_refuses_what_the_contract_does_not_give() {
    let got = run_child(
        child_command("compile"),
        b"not wasm",
        crate::test_limit(DEADLINE),
    )
    .unwrap();
    assert!(matches!(got, Err(Error::Load(_))), "{got:?}");
}
