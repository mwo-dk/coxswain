//! The compiled cache: only whole files of this user's alone are taken, the folder stays under
//! its cap, a compile that hangs is stopped, and a function that would make Cranelift take
//! gigabytes is refused before it is compiled. The tests that compile use the sample plugin
//! (COXSWAIN_SAMPLE_PLUGIN, as `plugins::tests`).

use super::super::tests::{
    component_importing, component_with_a_function_of, component_with_body, leb,
};
use super::super::{Limits, Plugin, wasm};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder of its own under the temporary folder, removed when dropped.
struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "coxswain-plugin-cache-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        Tmp(d)
    }
    fn dir(&self) -> Dir {
        Dir::open(&self.0, true).unwrap()
    }
}
impl Drop for Tmp {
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

fn age(path: &Path, secs: u64) {
    let f = File::options().write(true).open(path).unwrap();
    f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000 + secs))
        .unwrap();
}

#[test]
fn a_file_is_taken_back_only_when_whole_and_under_its_own_key() {
    let t = Tmp::new();
    let d = t.dir();
    let (a, b) = (
        Key::new(&engine(), b"plugin a"),
        Key::new(&engine(), b"plugin b"),
    );
    write(&d, &a, b"compiled a").unwrap();
    assert_eq!(read(&d, &a).as_deref(), Some(&b"compiled a"[..]));
    assert_eq!(read(&d, &b), None);

    // A body changed after it was written: refused and deleted.
    let path = t.0.join(a.name());
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(read(&d, &a), None);
    assert!(!path.exists(), "a damaged file is deleted");

    // Another key's file under this key's name: refused.
    write(&d, &b, b"compiled b").unwrap();
    std::fs::rename(t.0.join(b.name()), &path).unwrap();
    assert_eq!(read(&d, &a), None);

    // A file not written by us (no header), a header alone, and one cut short.
    for junk in [
        &b"\x7fELF not ours at all, long enough to pass for a header, surely, yes........."[..],
        b"CXPLGC01",
    ] {
        std::fs::write(&path, junk).unwrap();
        assert_eq!(read(&d, &a), None);
    }
    write(&d, &a, b"compiled a").unwrap();
    let whole = std::fs::read(&path).unwrap();
    std::fs::write(&path, &whole[..whole.len() - 1]).unwrap();
    assert_eq!(read(&d, &a), None);
}

#[cfg(unix)]
#[test]
fn only_files_of_this_users_alone_are_taken() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let d = t.dir();
    let a = Key::new(&engine(), b"plugin a");
    let path = t.0.join(a.name());
    let set = |p: &Path, mode| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
    };

    // A link: never followed, and what it points at is left alone.
    write(&d, &a, b"compiled a").unwrap();
    let real = t.0.join("elsewhere");
    std::fs::rename(&path, &real).unwrap();
    std::os::unix::fs::symlink(&real, &path).unwrap();
    assert_eq!(read(&d, &a), None);
    assert!(real.exists());
    std::fs::remove_file(&path).unwrap();

    // A second name (a hard link from elsewhere), and a file others may write.
    write(&d, &a, b"compiled a").unwrap();
    std::fs::hard_link(&path, real.with_extension("hard")).unwrap();
    assert_eq!(read(&d, &a), None);
    write(&d, &a, b"compiled a").unwrap();
    set(&path, 0o666);
    assert_eq!(read(&d, &a), None);

    // A folder others may write, or a link in its place: not used at all.
    set(&t.0, 0o777);
    assert!(Dir::open(&t.0, false).is_err());
    set(&t.0, 0o700);
    let link = t.0.with_extension("link");
    std::os::unix::fs::symlink(&t.0, &link).unwrap();
    assert!(Dir::open(&link, false).is_err());
    std::fs::remove_file(&link).unwrap();

    // What this module writes only this user may read.
    write(&d, &a, b"compiled a").unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
        0
    );
}

#[test]
fn the_key_names_the_plugin_the_version_and_the_engine_settings() {
    let e = engine();
    assert_eq!(Key::new(&e, b"x").full, Key::new(&e, b"x").full);
    assert_ne!(Key::new(&e, b"x").full, Key::new(&e, b"y").full);
    assert_ne!(
        Key::of(&e, b"x", "1.0.0").full,
        Key::of(&e, b"x", "1.0.1").full
    );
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
fn the_least_recently_used_go_when_a_write_passes_the_cap() {
    let t = Tmp::new();
    let d = t.dir();
    let keys: Vec<Key> = (0..4u8).map(|i| Key::new(&engine(), &[i])).collect();
    for (i, k) in keys.iter().enumerate() {
        write(&d, k, &[0; 1000]).unwrap();
        age(&t.0.join(k.name()), i as u64);
    }
    // The oldest, read now, is the most recently used.
    assert!(read(&d, &keys[0]).is_some());
    // A temporary file counts, and one a stopped writer left long ago goes.
    std::fs::write(t.0.join(".tmp-1-1"), [0; 500]).unwrap();
    std::fs::write(t.0.join(".tmp-1-2"), [0; 100]).unwrap();
    age(&t.0.join(".tmp-1-2"), 0);
    let new = Key::new(&engine(), b"new");
    let each = 1000 + HEADER as u64;
    write_capped(&d, &new, &[0; 1000], 3 * each + 500).unwrap();
    let left: Vec<bool> = keys.iter().map(|k| t.0.join(k.name()).exists()).collect();
    assert_eq!(
        left,
        [true, false, false, true],
        "used last and newest stay"
    );
    assert!(t.0.join(new.name()).exists(), "the one just written stays");
    assert!(t.0.join(".tmp-1-1").exists() && !t.0.join(".tmp-1-2").exists());
}

/// A function of `locals` i32 locals and `ifs` blocks, each reading local 0.
fn many_locals(locals: u32, ifs: usize) -> Vec<u8> {
    let mut body = vec![1];
    leb(locals as usize, &mut body);
    body.push(0x7f);
    for _ in 0..ifs {
        body.extend_from_slice(&[0x20, 0x00, 0x04, 0x40, 0x0b]);
    }
    body.push(0x0b);
    component_with_body(&body)
}

#[test]
fn a_function_that_would_take_gigabytes_to_compile_is_refused_unread_by_cranelift() {
    // 50,000 locals: 16 KiB of such a function took Cranelift 0.25 GB, 64 KiB 3.5 GB.
    for caps in [&wasm::IN_PROCESS, &wasm::CHILD] {
        let m = wasm::screen(&many_locals(50_000, 3_000), caps).unwrap_err();
        assert!(m.contains("more than 4096 locals"), "{m}");
        let m = wasm::screen(&many_locals(1_000, 10_000), caps).unwrap_err();
        assert!(m.contains("1000 locals and more than 2000 blocks"), "{m}");
        // Few locals, but blocks enough for Cranelift's time to grow past a minute.
        let m = wasm::screen(&many_locals(1, 20_000), caps).unwrap_err();
        assert!(m.contains("more than 20000 blocks"), "{m}");
        // The largest real ones: componentize-py's 271 locals in 249 blocks, componentize-js's
        // 44 in 4,309.
        wasm::screen(&many_locals(271, 249), caps).unwrap();
        wasm::screen(&many_locals(44, 4_309), caps).unwrap();
    }
}

#[test]
fn the_child_compiles_what_this_process_would_refuse() {
    // A function between 128 and 512 KiB.
    let big = component_with_a_function_of(200 * 1024);
    assert!(wasm::screen(&big, &wasm::IN_PROCESS).is_err());
    assert!(wasm::screen(&big, &wasm::CHILD).is_ok());
    // A file between 8 and 64 MiB: too large here, read there (and refused as no component).
    let file = vec![0; 9 * 1024 * 1024];
    assert!(matches!(
        wasm::compile(&file, &wasm::IN_PROCESS),
        Err(Error::TooLarge)
    ));
    assert!(matches!(
        wasm::compile(&file, &wasm::CHILD),
        Err(Error::Load(_))
    ));
}

/// Not a test on its own: the child the tests below start, this test binary run on this test
/// alone, told by `COXSWAIN_TEST_COMPILE_CHILD` what to be.
#[test]
fn child_entry() {
    match std::env::var("COXSWAIN_TEST_COMPILE_CHILD").as_deref() {
        Ok("hang") => {
            // Half a cache file, as a compile stopped in its write leaves.
            let dir = Dir::open(&folder().unwrap(), true).unwrap();
            dir.create(&format!(".tmp-{}-1", std::process::id()))
                .unwrap();
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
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
        // Its stderr is the child's own, not captured by the test harness.
        "--nocapture",
    ])
    .env("COXSWAIN_TEST_COMPILE_CHILD", what);
    c
}

fn cache_dir() -> Dir {
    Dir::open(&folder().unwrap(), true).unwrap()
}

#[test]
fn a_compile_that_hangs_is_stopped_at_its_deadline_and_its_half_file_removed() {
    let dir = cache_dir();
    let key = Key::new(&engine(), b"hangs");
    let got = run_child(
        child_command("hang"),
        &dir,
        &key,
        b"\0asm",
        Duration::from_secs(3),
    );
    assert!(
        matches!(&got, Err(Error::Load(m)) if m.contains("longer")),
        "{got:?}"
    );
    assert!(
        !dir.entries()
            .iter()
            .any(|(n, ..)| n.starts_with(".tmp-") && n.ends_with("-1")),
        "the stopped child's temporary file is gone"
    );
}

#[cfg(unix)]
fn ino(p: &Path) -> u64 {
    std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap())
}
#[cfg(not(unix))]
fn ino(p: &Path) -> u64 {
    std::fs::metadata(p)
        .unwrap()
        .created()
        .unwrap()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
}

#[test]
fn a_compile_in_the_child_is_kept_loaded_from_the_cache_and_removed_with_its_plugin() {
    let wasm = sample();
    let dir = cache_dir();
    let key = Key::new(&wasm::engine_with(false).unwrap(), &wasm);
    drop_file(&dir, &key);
    assert_eq!(
        run_child(
            child_command("compile"),
            &dir,
            &key,
            &wasm,
            crate::test_limit(deadline())
        ),
        Ok(())
    );
    let file = folder().unwrap().join(key.name());
    assert!(file.exists(), "the child wrote the cache file");

    // Taken from the cache: the same file (no compile renamed a new one over it), its use noted.
    age(&file, 0);
    let before = ino(&file);
    Plugin::load_cached(&wasm, &Limits::default()).unwrap();
    assert_eq!(ino(&file), before);
    assert!(
        std::fs::metadata(&file).unwrap().modified().unwrap()
            > SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000)
    );

    // Damaged: compiled again (in this process, no compiler registered) and kept whole.
    let mut bytes = std::fs::read(&file).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xff;
    std::fs::write(&file, &bytes).unwrap();
    Plugin::load_cached(&wasm, &Limits::default()).unwrap();
    assert!(read(&dir, &key).is_some(), "a whole file again");

    // A child of another version refuses to write under a key it would not make.
    let other = Key::of(&wasm::engine_with(false).unwrap(), &wasm, "0.0.1");
    let got = run_child(
        child_command("compile"),
        &dir,
        &other,
        &wasm,
        crate::test_limit(deadline()),
    );
    assert!(
        matches!(&got, Err(Error::Load(m)) if m.contains("updated")),
        "{got:?}"
    );

    // Installed and removed: its compiled code goes with it.
    let pkg_dir = Path::new(&std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").unwrap())
        .parent()
        .unwrap()
        .join("sample-plugin");
    let pkg = super::super::install::Package::read(&pkg_dir).unwrap();
    pkg.load().unwrap();
    pkg.install(true).unwrap();
    assert!(file.exists());
    super::super::install::remove(&pkg.manifest.id).unwrap();
    assert!(!file.exists(), "removed with its plugin");
}

#[test]
fn a_child_refuses_a_component_importing_what_the_contract_does_not_give() {
    let wasm = component_importing("coxswain:plugin/secret@0.1.0");
    let key = Key::new(&engine(), &wasm);
    let got = run_child(
        child_command("compile"),
        &cache_dir(),
        &key,
        &wasm,
        crate::test_limit(deadline()),
    );
    assert!(
        matches!(&got, Err(Error::Load(m)) if m.contains("coxswain:plugin/secret")),
        "{got:?}"
    );
}
