//! The compiled cache: only whole files of this user's alone are taken, the folder stays under
//! its cap, a compile that hangs is stopped, and a function that would make Cranelift take
//! gigabytes is refused before it is compiled. The tests that compile use the sample plugin
//! (COXSWAIN_SAMPLE_PLUGIN, as `plugins::tests`).

use super::super::tests::{INSTALLS, component_importing, component_with_a_function_of, leb};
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

#[test]
fn another_builds_code_goes_a_day_after_its_last_use() {
    let t = Tmp::new();
    let d = t.dir();
    let e = engine();
    let ours = Key::new(&e, b"ours");
    let (old, older) = (Key::of(&e, b"x", "0.0.1"), Key::of(&e, b"y", "0.0.1"));
    for k in [&ours, &old, &older] {
        write(&d, k, b"code").unwrap();
    }
    // Ours unused for long stays (only the cap takes it); the other build's goes when unused
    // for a day, not while it may still be in use.
    age(&t.0.join(ours.name()), 0);
    age(&t.0.join(older.name()), 0);
    sweep(&d, &Key::new(&e, b"loading"));
    let left = |k: &Key| t.0.join(k.name()).exists();
    assert_eq!((left(&ours), left(&old), left(&older)), (true, true, false));
}

#[test]
fn a_compile_whose_plugin_was_removed_meanwhile_finds_its_lock_gone() {
    let t = Tmp::new();
    let d = t.dir();
    let key = Key::new(&engine(), b"plugin");
    let held = lock(&d, &key);
    assert!(held.is_some() && still_locked(&d, &key));
    // What `forget` does to a lock held by a compile in flight.
    d.remove(&format!("{}.lock", key.name()));
    assert!(!still_locked(&d, &key));
}

/// A component of one core module with one function of type `params` i32s -> (), its `locals`
/// i32 locals, and `code` (its `end` added).
fn function(params: usize, locals: u32, code: &[u8]) -> Vec<u8> {
    functions(1, params, locals, code)
}

/// `n` such functions, in a module with a table of 10 functions (`call_indirect`, `table.*`).
fn functions(n: usize, params: usize, locals: u32, code: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    if locals == 0 {
        body.push(0);
    } else {
        body.push(1);
        leb(locals as usize, &mut body);
        body.push(0x7f);
    }
    body.extend_from_slice(code);
    body.push(0x0b);
    let mut code = Vec::new();
    leb(n, &mut code);
    for _ in 0..n {
        leb(body.len(), &mut code);
        code.extend_from_slice(&body);
    }
    let mut ty = vec![1, 0x60];
    leb(params, &mut ty);
    ty.extend(std::iter::repeat_n(0x7f, params));
    ty.push(0);
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    module.push(1);
    leb(ty.len(), &mut module);
    module.extend_from_slice(&ty);
    let mut funcs = Vec::new();
    leb(n, &mut funcs);
    funcs.extend(std::iter::repeat_n(0, n));
    module.push(3);
    leb(funcs.len(), &mut module);
    module.extend_from_slice(&funcs);
    // A table of funcref, 10 at least.
    module.extend_from_slice(&[4, 4, 1, 0x70, 0x00, 10]);
    module.push(10);
    leb(code.len(), &mut module);
    module.extend_from_slice(&code);
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    b.push(1);
    leb(module.len(), &mut b);
    b.extend_from_slice(&module);
    b
}

/// `n` times `local.get 0; if; end`.
fn ifs(n: usize) -> Vec<u8> {
    [0x20, 0x00, 0x04, 0x40, 0x0b].repeat(n)
}

/// A function carrying `values` i32s through `n` blocks: it pushes them, then each block takes
/// and gives them all back (a block type (values i32) -> (values i32), type 1), then drops them.
fn carried(values: usize, n: usize) -> Vec<u8> {
    let mut code = [0x41, 0x00].repeat(values);
    code.extend([0x02, 0x01, 0x0b].repeat(n));
    code.extend(std::iter::repeat_n(0x1a, values));
    let mut body = vec![0];
    body.extend_from_slice(&code);
    body.push(0x0b);
    let mut code = vec![1];
    leb(body.len(), &mut code);
    code.extend_from_slice(&body);
    let mut ty = vec![2, 0x60, 0, 0, 0x60];
    for _ in 0..2 {
        leb(values, &mut ty);
        ty.extend(std::iter::repeat_n(0x7f, values));
    }
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    module.push(1);
    leb(ty.len(), &mut module);
    module.extend_from_slice(&ty);
    module.extend_from_slice(&[3, 2, 1, 0, 10]);
    leb(code.len(), &mut module);
    module.extend_from_slice(&code);
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    b.push(1);
    leb(module.len(), &mut b);
    b.extend_from_slice(&module);
    b
}

#[test]
fn a_function_that_would_take_gigabytes_or_minutes_to_compile_is_refused_unread_by_cranelift() {
    let refused = |wasm: &[u8], why: &str| {
        for caps in [&wasm::IN_PROCESS, &wasm::CHILD] {
            let m = wasm::screen(wasm, caps).unwrap_err();
            assert!(m.contains(why), "{m}");
        }
    };
    // 50,000 locals: 16 KiB of such a function took Cranelift 0.25 GB, 64 KiB 3.5 GB.
    refused(&function(0, 50_000, &ifs(3_000)), "variables");
    // 1,000 parameters, no locals, 19,990 ifs: 4 s and 2 GB.
    refused(&function(1_000, 0, &ifs(19_990)), "variables and more than");
    // 1,000 values carried through 19,990 blocks, no locals: past 4 GiB.
    refused(&carried(1_000, 19_990), "taking or giving values");
    refused(&carried(10, 2_001), "taking or giving values");
    // 1,000 values left on the stack while 19,990 ifs pass.
    let mut held = [0x41, 0x00].repeat(1_000);
    held.extend(ifs(19_990));
    held.extend(std::iter::repeat_n(0x1a, 1_000));
    refused(&function(0, 1, &held), "variables and more than");
    // Branches without a block: 4,096 locals and 125,000 br_if took 96 s and 2 GB (488 KiB,
    // a size only the child takes).
    let br_ifs = |n| [0x20, 0x00, 0x0d, 0x00].repeat(n);
    let m = wasm::screen(&function(0, 4_096, &br_ifs(125_000)), &wasm::CHILD).unwrap_err();
    assert!(m.contains("variables"), "{m}");
    refused(&function(0, 4_096, &br_ifs(30_000)), "variables");
    refused(
        &function(0, 4_000, &br_ifs(30_000)),
        "variables and more than",
    );
    refused(
        &function(0, 2, &[0x0c, 0x00].repeat(40_000)),
        "blocks and branches",
    );
    // A br_table's targets are edges too.
    let mut table = vec![0x02, 0x40, 0x20, 0x00, 0x0e];
    leb(40_000, &mut table);
    table.extend(std::iter::repeat_n(0x00, 40_001));
    table.push(0x0b);
    refused(&function(0, 1, &table), "blocks and branches");
    // Few variables, blocks enough for Cranelift's time to grow past a minute.
    refused(
        &function(0, 1, &[0x0c, 0x00].repeat(MAX_TEST_BLOCKS)),
        "blocks and branches",
    );
    let m = wasm::screen(&function(0, 1, &ifs(MAX_TEST_BLOCKS)), &wasm::CHILD).unwrap_err();
    assert!(m.contains("blocks and branches"), "{m}");
    // 4,001 ifs with a result.
    refused(
        &function(
            0,
            1,
            &[
                0x20, 0x00, 0x04, 0x7f, 0x41, 0x01, 0x05, 0x41, 0x02, 0x0b, 0x1a,
            ]
            .repeat(4_001),
        ),
        "taking or giving values",
    );
    // What wasmtime makes several blocks of: 25,000 call_indirect (125 KiB) took 6.5 s, 100,000
    // ran 60 s and 1.8 GB; 25,000 table.copy took 9 s and 0.9 GB.
    let call_indirect = |n| [0x20, 0x00, 0x11, 0x00, 0x00].repeat(n);
    refused(
        &function(0, 1, &call_indirect(8_001)),
        "blocks and branches",
    );
    refused(
        &function(0, 1, &call_indirect(25_000)),
        "blocks and branches",
    );
    let table_copy = [0x20, 0x00, 0x20, 0x00, 0x20, 0x00, 0xfc, 0x0e, 0x00, 0x00].repeat(5_334);
    refused(&function(0, 1, &table_copy), "blocks and branches");
    // Many functions each under the cap: in this process, where nothing else bounds the time,
    // the file's total is capped; the child (bounded by its deadline and memory) takes it.
    let many = functions(60, 0, 1, &call_indirect(7_999));
    let m = wasm::screen(&many, &wasm::IN_PROCESS).unwrap_err();
    assert!(m.contains("in all"), "{m}");
    wasm::screen(&many, &wasm::CHILD).unwrap();
    // The real shapes pass: componentize-py's 280 variables and 16,299 blocks, componentize-js's
    // 186 and 9,531 with 1,254 ifs with a result.
    for caps in [&wasm::IN_PROCESS, &wasm::CHILD] {
        wasm::screen(&function(0, 270, &ifs(7_000)), caps).unwrap();
        let mut js = [
            0x20, 0x00, 0x04, 0x7f, 0x41, 0x01, 0x05, 0x41, 0x02, 0x0b, 0x1a,
        ]
        .repeat(1_254);
        js.extend(ifs(3_000));
        wasm::screen(&function(2, 180, &js), caps).unwrap();
    }
}

const MAX_TEST_BLOCKS: usize = wasm::MAX_BLOCKS as usize;

/// Not run by default: the largest shapes of the components named in COXSWAIN_MEASURE_WASM
/// (paths joined by the system's separator), for setting the caps; each must pass the child's
/// screen.
#[test]
#[ignore = "a measurement: COXSWAIN_MEASURE_WASM"]
fn measure() {
    let Some(paths) = std::env::var_os("COXSWAIN_MEASURE_WASM") else { return };
    for p in std::env::split_paths(&paths) {
        let wasm = std::fs::read(&p).unwrap();
        wasm::screen(&wasm, &wasm::CHILD).unwrap();
        let (mut v, mut b, mut vb, mut bytes, mut c, mut cv) = (0, 0, 0, 0, 0, 0);
        // Each function's blocks once, at its end (a function's first shape has 0 blocks).
        let (mut total, mut last) = (0, 0);
        wasm::walk(&wasm, |s| {
            if s.blocks == 0 {
                total += last;
            }
            last = s.blocks;
            c = c.max(s.typed);
            cv = cv.max(s.carried);
            v = v.max(s.variables);
            b = b.max(s.blocks);
            vb = vb.max(s.variables * s.blocks);
            bytes = bytes.max(s.bytes);
            Ok(())
        })
        .unwrap();
        total += last;
        println!(
            "{}: total blocks {total}, variables {v}, blocks {b}, variables x blocks {vb}, typed blocks {c} carrying {cv}, largest {bytes} bytes",
            p.display()
        );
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

/// A compile in a child, as the apps start it but for the command.
fn compile(dir: &Dir, key: &Key, wasm: &[u8]) -> Result<(), Error> {
    let limit = crate::test_limit(deadline());
    run_child(child_command("compile"), dir, key, wasm, limit, &|_, w| {
        w < limit
    })
}

fn cache_dir() -> Dir {
    Dir::open(&folder().unwrap(), true).unwrap()
}

#[test]
fn a_compile_that_hangs_is_stopped_and_its_half_file_removed() {
    let dir = cache_dir();
    let key = Key::new(&engine(), b"hangs");
    // Waited for until the child has begun its file (a limit only against a hang), then
    // stopped as at its deadline.
    let seen = std::cell::Cell::new(None);
    let limit = crate::test_limit(Duration::from_secs(10));
    let got = run_child(
        child_command("hang"),
        &dir,
        &key,
        b"\0asm",
        limit,
        &|pid, waited| {
            let begun = dir
                .entries()
                .iter()
                .any(|(n, ..)| *n == format!(".tmp-{pid}-1"));
            if begun {
                seen.set(Some(pid));
            }
            !begun && waited < limit
        },
    );
    assert!(
        matches!(&got, Err(Error::Again(m)) if m.contains("longer")),
        "{got:?}"
    );
    let pid = seen
        .get()
        .expect("the child began its file before it was stopped");
    assert!(
        !dir.entries()
            .iter()
            .any(|(n, ..)| *n == format!(".tmp-{pid}-1")),
        "the stopped child's temporary file is gone"
    );
}

/// #1335: a cache folder others may write is not used, and plugins load without it. One past
/// this process's caps needs the folder: that is said, as a fault that may pass.
#[cfg(unix)]
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_cache_folder_that_cannot_be_used_stops_no_plugin() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    t.dir();
    std::fs::set_permissions(&t.0, std::fs::Permissions::from_mode(0o777)).unwrap();
    let limits = Limits::default();
    Plugin::load_kept_in(&t.0, &sample(), &limits).expect("compiled in this process");
    assert_eq!(std::fs::read_dir(&t.0).unwrap().count(), 0, "nothing is written to it");
    let large = component_with_a_function_of(300 * 1024);
    let e = Plugin::load_kept_in(&t.0, &large, &limits).err().unwrap();
    assert!(matches!(&e, Error::Again(m) if m.contains("cannot be used") && m.contains("alone")), "{e:?}");
    // What no folder would mend is said as itself.
    assert!(matches!(Plugin::load_kept_in(&t.0, b"no component", &limits).err().unwrap(), Error::Load(_)));
    // #1528: what a removed plugin left there before goes all the same; nothing else, and no
    // link is followed.
    let prefix = hex(&Sha256::digest(b"gone"));
    let (left, other) = (t.0.join(format!("{prefix}-1-x{SUFFIX}")), t.0.join(format!("{}-1-x{SUFFIX}", hex(&Sha256::digest(b"kept")))));
    std::fs::write(&left, b"code").unwrap();
    std::fs::write(&other, b"code").unwrap();
    let target = Tmp::new();
    std::fs::create_dir_all(&target.0).unwrap();
    std::fs::write(target.0.join("x"), b"theirs").unwrap();
    std::os::unix::fs::symlink(target.0.join("x"), t.0.join(format!("{prefix}-link"))).unwrap();
    forget_in(&t.0, b"gone");
    assert!(!left.exists() && other.exists());
    assert!(t.0.join(format!("{prefix}-link")).symlink_metadata().is_ok(), "a link is left as it is");
    assert_eq!(std::fs::read(target.0.join("x")).unwrap(), b"theirs");
    // The folder itself a link to another: nothing in that other one is touched.
    let elsewhere = Tmp::new();
    std::fs::create_dir_all(&elsewhere.0).unwrap();
    let theirs = elsewhere.0.join(format!("{prefix}-1-x{SUFFIX}"));
    std::fs::write(&theirs, b"code").unwrap();
    let link = Tmp::new();
    std::os::unix::fs::symlink(&elsewhere.0, &link.0).unwrap();
    forget_in(&link.0, b"gone");
    assert!(theirs.exists(), "not through a linked folder");
    let _ = std::fs::remove_file(&link.0);
}

/// #1338: the child says why it gives up; one that ends without a word was ended from outside (on
/// Windows by Task Manager, whose exit code is 1 too) or broke on its own start. Tried again.
#[cfg(unix)]
#[test]
fn a_child_that_ends_without_a_word_is_tried_again() {
    let dir = cache_dir();
    let key = Key::new(&engine(), b"ended");
    let run = |script: &str| {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        let limit = crate::test_limit(Duration::from_secs(10));
        run_child(c, &dir, &key, b"\0asm", limit, &|_, w| w < limit)
    };
    assert!(matches!(run("exit 1"), Err(Error::Again(_))));
    // #1528: twice in a run is no passing fault.
    assert!(matches!(run("exit 1"), Err(Error::Load(_))));
    assert!(matches!(run("echo no such thing >&2; exit 1"), Err(Error::Load(m)) if m == "no such thing"));
    // Stopped by itself on its memory limit: an abort, the plugin's doing.
    assert!(matches!(run("kill -ABRT $$"), Err(Error::Load(_))));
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
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_compile_in_the_child_is_kept_loaded_from_the_cache_and_removed_with_its_plugin() {
    // wasmi compiles nothing to keep.
    if super::super::engine::on_wasmi() {
        return;
    }
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    let wasm = sample();
    let dir = cache_dir();
    let key = Key::new(&wasm::engine_with(false).unwrap(), &wasm);
    drop_file(&dir, &key);
    assert_eq!(compile(&dir, &key, &wasm), Ok(()));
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
    let got = compile(&dir, &other, &wasm);
    assert!(
        matches!(&got, Err(Error::Again(m)) if m.contains("updated")),
        "{got:?}"
    );

    // Installed and removed: its compiled code goes with it.
    let pkg_dir = Path::new(&std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").unwrap())
        .parent()
        .unwrap()
        .join("sample-plugin");
    let pkg = super::super::install::Package::read(&pkg_dir).unwrap();
    pkg.load().unwrap();
    pkg.install(true, None).unwrap();
    assert!(file.exists());
    super::super::install::remove(&pkg.manifest.id).unwrap();
    assert!(!file.exists(), "removed with its plugin");
}

#[test]
fn a_child_refuses_a_component_importing_what_the_contract_does_not_give() {
    let wasm = component_importing("coxswain:plugin/secret@0.1.0");
    let key = Key::new(&wasm::engine_with(false).unwrap(), &wasm);
    let got = compile(&cache_dir(), &key, &wasm);
    assert!(
        matches!(&got, Err(Error::Load(m)) if m.contains("coxswain:plugin/secret")),
        "{got:?}"
    );
}

#[test]
fn a_failed_load_leaves_no_lock() {
    let wasm = component_importing("coxswain:plugin/secret-too@0.1.0");
    let key = Key::new(&wasm::engine_with(false).unwrap(), &wasm);
    assert!(Plugin::load_cached(&wasm, &Limits::default()).is_err());
    let lock = format!("{}.lock", key.name());
    assert!(!cache_dir().entries().iter().any(|(n, ..)| *n == lock));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_replaced_version_takes_its_compiled_code_with_it() {
    // wasmi compiles nothing to keep.
    if super::super::engine::on_wasmi() {
        return;
    }
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    use super::super::install::{self, Package};
    let sample = Path::new(&std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").unwrap())
        .parent()
        .unwrap()
        .join("sample-plugin");
    // Versions of the same plugin under its own id, each with a custom section of its own, so
    // no other test meets their compiled files.
    let t = Tmp::new();
    let pkg = |version: &str, extra: &[u8]| {
        let d = t.0.join(version);
        std::fs::create_dir_all(&d).unwrap();
        let toml = std::fs::read_to_string(sample.join("plugin.toml"))
            .unwrap()
            .replace("id = \"sample\"", "id = \"sample-replaced\"")
            .replace("version = \"0.2.0\"", &format!("version = \"{version}\""))
            // Blocks only: no web/ folder to copy.
            .replace("kinds = [\"web\", \"blocks\"]", "");
        std::fs::write(d.join("plugin.toml"), toml).unwrap();
        let mut wasm = std::fs::read(sample.join("sample.wasm")).unwrap();
        wasm.extend_from_slice(extra);
        std::fs::write(d.join("sample.wasm"), &wasm).unwrap();
        (Package::read(&d).unwrap(), wasm)
    };
    let (one, wasm_one) = pkg("0.1.0", &[0, 2, 1, b'w']);
    // A custom section: id 0, size 2, name of length 1, "x".
    let (two, wasm_two) = pkg("0.2.0", &[0, 2, 1, b'x']);
    let compiled = |wasm: &[u8]| {
        let prefix = format!("{}-", hex(&Sha256::digest(wasm)));
        cache_dir()
            .entries()
            .iter()
            .any(|(n, ..)| n.starts_with(&prefix) && n.ends_with(SUFFIX))
    };
    one.load().unwrap();
    one.install(true, None).unwrap();
    assert!(compiled(&wasm_one));
    two.load().unwrap();
    two.install(true, None).unwrap();
    assert!(compiled(&wasm_two));
    assert!(!compiled(&wasm_one), "the replaced version's code went");
    // An install refused (already installed, not to be replaced) keeps nothing of its own.
    let (three, wasm_three) = pkg("0.3.0", &[0, 2, 1, b'y']);
    three.load().unwrap();
    assert!(three.install(false, None).is_err());
    assert!(!compiled(&wasm_three));
    install::remove("sample-replaced").unwrap();
    assert!(!compiled(&wasm_two));
}

/// #1336: a package shown and not installed (Cancel, Esc, another shown after it, Settings
/// closed) keeps no compiled code, however it is let go.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_package_shown_and_let_go_keeps_no_compiled_code() {
    // wasmi compiles nothing to keep.
    if super::super::engine::on_wasmi() {
        return;
    }
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    use super::super::install::Package;
    let sample = PathBuf::from(std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").unwrap()).with_file_name("sample-plugin");
    let t = Tmp::new();
    std::fs::create_dir_all(&t.0).unwrap();
    let toml = std::fs::read_to_string(sample.join("plugin.toml")).unwrap().replace("id = \"sample\"", "id = \"shown-only\"").replace("kinds = [\"web\", \"blocks\"]", "");
    std::fs::write(t.0.join("plugin.toml"), toml).unwrap();
    let mut wasm = std::fs::read(sample.join("sample.wasm")).unwrap();
    wasm.extend_from_slice(&[0, 2, 1, b'd']);
    std::fs::write(t.0.join("sample.wasm"), &wasm).unwrap();
    let pkg = Package::read(&t.0).unwrap();
    pkg.load().unwrap();
    let prefix = format!("{}-", hex(&Sha256::digest(&wasm)));
    let kept = || cache_dir().entries().iter().any(|(n, ..)| n.starts_with(&prefix));
    assert!(kept());
    drop(pkg);
    assert!(!kept());
}

/// Two plugins with the same entry share its compiled code: removing one keeps it for the other.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn removing_a_plugin_keeps_the_compiled_code_another_still_uses() {
    // wasmi compiles nothing to keep.
    if super::super::engine::on_wasmi() {
        return;
    }
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    use super::super::install::{self, Package};
    let sample = PathBuf::from(std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").unwrap()).with_file_name("sample-plugin");
    let t = Tmp::new();
    let mut wasm = std::fs::read(sample.join("sample.wasm")).unwrap();
    // A custom section of its own, so no other test meets its compiled file.
    wasm.extend_from_slice(&[0, 2, 1, b's']);
    for id in ["shares-a", "shares-b"] {
        let d = t.0.join(id);
        std::fs::create_dir_all(&d).unwrap();
        let toml = std::fs::read_to_string(sample.join("plugin.toml")).unwrap().replace("id = \"sample\"", &format!("id = \"{id}\"")).replace("kinds = [\"web\", \"blocks\"]", "");
        std::fs::write(d.join("plugin.toml"), toml).unwrap();
        std::fs::write(d.join("sample.wasm"), &wasm).unwrap();
        let pkg = Package::read(&d).unwrap();
        pkg.load().unwrap();
        pkg.install(true, None).unwrap();
    }
    let kept = || {
        let prefix = format!("{}-", hex(&Sha256::digest(&wasm)));
        cache_dir().entries().iter().any(|(n, ..)| n.starts_with(&prefix) && n.ends_with(SUFFIX))
    };
    install::remove("shares-a").unwrap();
    assert!(kept(), "the other still uses it");
    install::remove("shares-b").unwrap();
    assert!(!kept());
}

/// #1292: a plugin larger than this process compiles (8 MiB) is compiled at install, in the
/// child, and kept; a preview loads that code, so the plugin shows its files.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_plugin_too_large_for_this_process_shows_files_from_the_code_compiled_at_install() {
    // wasmi compiles nothing to keep.
    if super::super::engine::on_wasmi() {
        return;
    }
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    use super::super::{install, registry};
    let sample = Path::new(&std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").unwrap())
        .parent()
        .unwrap()
        .join("sample-plugin");
    let t = Tmp::new();
    let d = t.0.join("package");
    std::fs::create_dir_all(&d).unwrap();
    let toml = std::fs::read_to_string(sample.join("plugin.toml"))
        .unwrap()
        .replace("id = \"sample\"", "id = \"sample-large\"")
        .replace("kinds = [\"web\", \"blocks\"]", "");
    std::fs::write(d.join("plugin.toml"), toml).unwrap();
    // The sample with a custom section of 9 MiB: id 0, its size, a name of length 1, "p", zeros.
    let mut wasm = std::fs::read(sample.join("sample.wasm")).unwrap();
    let pad = 9 * 1024 * 1024;
    wasm.push(0);
    leb(pad + 2, &mut wasm);
    wasm.extend_from_slice(&[1, b'p']);
    wasm.resize(wasm.len() + pad, 0);
    std::fs::write(d.join("sample.wasm"), &wasm).unwrap();
    assert!(matches!(
        Plugin::load(&wasm, &Limits::default()),
        Err(Error::TooLarge)
    ));
    // The apps compile it in their child when it is installed; here this test binary is that
    // child, and the install finds its code kept.
    let key = Key::new(&wasm::engine_with(false).unwrap(), &wasm);
    assert_eq!(compile(&cache_dir(), &key, &wasm), Ok(()));
    let pkg = install::Package::read(&d).unwrap();
    pkg.load().unwrap();
    pkg.install(true, None).unwrap();

    let f = t.0.join("numbers.smp");
    std::fs::write(&f, "SAMPLE1 table\na\tb\n1\t2\n").unwrap();
    let mut cfg = crate::config::PluginsConfig::default();
    cfg.types.insert("smp".into(), "sample-large/smp".into());
    registry::set(&cfg);
    let shown = registry::claim(&f).map(|c| {
        let offer = crate::preview::Offer::terminal("en-GB", 80, 24);
        super::super::session::Live::open_claimed(&c, crate::preview::Files::path(&f), &offer, None, &Limits::default()).map(|_| ())
    });
    registry::set(&crate::config::PluginsConfig::default());
    install::remove("sample-large").unwrap();
    let p = shown.expect("claimed by the large plugin, chosen for .smp");
    assert!(p.is_ok(), "{p:?}");
}
