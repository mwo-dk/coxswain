//! The host against a real component: plugins/sample, built by plugins/build.sh, its path in
//! COXSWAIN_SAMPLE_PLUGIN (the CI job *Plugins* builds it). Each test hands it a file whose first
//! line picks what the sample does.

use super::content::{Content, PictureFormat};
use super::*;
use std::fs::File;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Held by every test that installs or removes plugins in the tests' one home: they share its
/// plugins folder and the compiled cache.
pub(super) static INSTALLS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn sample() -> &'static Plugin {
    static P: OnceLock<Plugin> = OnceLock::new();
    P.get_or_init(|| {
        let path = std::env::var_os("COXSWAIN_SAMPLE_PLUGIN")
            .expect("COXSWAIN_SAMPLE_PLUGIN: build the sample with plugins/build.sh and set it to the path it prints");
        Plugin::load(&std::fs::read(path).expect("read the sample plugin"), &Limits::default()).expect("load the sample plugin")
    })
}

/// A file holding `body`, already deleted from its folder: nothing is left behind.
fn file(name: &str, body: &str) -> File {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "coxswain-plugin-test-{}-{n}-{name}",
        std::process::id()
    ));
    std::fs::write(&path, body).unwrap();
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    // Windows deletes an open file only when it was opened to allow that.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut open, 7);
    let f = open.open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    f
}

fn run_with(what: &str, limits: &Limits) -> Result<Preview, Error> {
    sample().preview(
        "sample",
        vec![file(what, &format!("SAMPLE1 {what}\na\tb\n1\t2\n"))],
        limits,
    )
}

fn run(what: &str) -> Result<Preview, Error> {
    run_with(what, &Limits::default())
}

#[test]
fn a_table_comes_back_typed() {
    let p = run("table").unwrap();
    assert_eq!(p.title, "sample");
    assert_eq!(p.text, "sample text");
    let Content::Table(t) = p.content else {
        panic!("{:?}", p.content)
    };
    assert_eq!(t.columns, vec!["a", "b"]);
    assert_eq!(t.rows, vec![vec!["1".to_string(), "2".to_string()]]);
    assert_eq!(t.total, Some(1));
}

#[test]
fn every_kind_comes_back_typed() {
    assert!(matches!(run("text").unwrap().content, Content::Text(t) if t == "a\tb\n1\t2"));
    let Content::Tree(n) = run("tree").unwrap().content else {
        panic!()
    };
    assert_eq!((n.len(), n[1].depth, n[1].detail.as_str()), (2, 1, "1 KiB"));
    let Content::Picture(p) = run("picture").unwrap().content else {
        panic!()
    };
    assert_eq!(
        (p.format, p.alt.as_str()),
        (PictureFormat::Png, "four squares")
    );
    // An SVG: refused, for now, with a plain line.
    let Err(Error::Contract(why)) = run("svg") else {
        panic!("an SVG passed")
    };
    assert!(why.iter().any(|w| w == content::SVG_REFUSED), "{why:?}");
    let Content::Game(g) = run("game").unwrap().content else {
        panic!()
    };
    assert_eq!(g.positions.len(), g.moves.len() + 1);
    assert_eq!(
        (g.pieces.as_slice(), g.positions[1].squares.as_slice()),
        (&["wK".to_string()][..], &[0u8, 1][..])
    );
}

#[test]
fn a_plugins_error_is_one_plain_line() {
    let Err(Error::Plugin(m)) = run("error") else {
        panic!()
    };
    assert!(
        m.starts_with("cannot") && !m.contains('\n') && !m.contains('\u{202E}'),
        "{m:?}"
    );
}

#[test]
fn a_loop_runs_out_of_fuel() {
    let limits = Limits {
        fuel: 50_000_000,
        ..Limits::default()
    };
    assert_eq!(run_with("loop", &limits), Err(Error::OutOfFuel));
}

#[test]
fn growing_memory_stops_at_the_cap_and_the_next_call_starts_afresh() {
    let limits = Limits {
        memory: 16 * 1024 * 1024,
        ..Limits::default()
    };
    assert_eq!(run_with("grow", &limits), Err(Error::OutOfMemory));
    // A fresh instance: the same plugin reads the next file as if nothing happened.
    assert!(run_with("table", &limits).is_ok());
}

#[test]
fn a_panic_is_an_error_not_a_crash() {
    assert!(
        matches!(run("panic"), Err(Error::Trap(_))),
        "{:?}",
        run("panic")
    );
}

#[test]
fn too_many_rows_break_the_contract() {
    let Err(Error::Contract(m)) = run("rows") else {
        panic!()
    };
    assert!(m.iter().any(|m| m.contains("1000 rows")), "{m:?}");
}

#[test]
fn a_result_past_its_budget_is_refused_while_it_is_lifted() {
    for what in ["wide", "tiny", "long"] {
        let r = run(what);
        assert_eq!(
            r,
            Err(Error::Contract(vec![
                "the result, or what the plugin handed the host, is larger than 64 MiB".into()
            ])),
            "{what}"
        );
    }
}

/// Windows opens no folder as a `File`; elsewhere one can be handed in by mistake.
#[cfg(unix)]
#[test]
fn only_regular_files_are_handed_in() {
    let r = sample().preview(
        "sample",
        vec![File::open(std::env::temp_dir()).unwrap()],
        &Limits::default(),
    );
    assert!(matches!(r, Err(Error::Io(_))), "{r:?}");
}

#[test]
fn a_deep_plugin_traps_without_overflowing_the_thread() {
    let Err(Error::Trap(m)) = run("deep") else {
        panic!("{:?}", run("deep"))
    };
    assert!(m.contains("stack"), "{m}");
    // The same from a thread with a small stack: the call runs on a thread of its own.
    let r = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| run("deep"))
        .unwrap()
        .join()
        .unwrap();
    assert!(matches!(r, Err(Error::Trap(_))), "{r:?}");
}

#[test]
fn a_call_past_its_deadline_is_stopped() {
    // Fuel for minutes, so only the deadline can end the loop.
    let limits = Limits {
        fuel: 1_000_000_000_000,
        deadline: std::time::Duration::from_millis(300),
        ..Limits::default()
    };
    assert_eq!(run_with("loop", &limits), Err(Error::TimedOut));
}

pub(super) fn leb(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// A component holding one core module with one function of `nops` nops.
pub(super) fn component_with_a_function_of(nops: usize) -> Vec<u8> {
    let mut body = vec![0];
    body.extend(std::iter::repeat_n(0x01, nops));
    body.push(0x0b);
    component_with_body(&body)
}

/// A component holding one core module with one function () -> () of this body (its locals
/// and code).
pub(super) fn component_with_body(body: &[u8]) -> Vec<u8> {
    let mut code = vec![1];
    leb(body.len(), &mut code);
    code.extend_from_slice(body);
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    module.extend_from_slice(&[1, 4, 1, 0x60, 0, 0, 3, 2, 1, 0, 10]);
    leb(code.len(), &mut module);
    module.extend_from_slice(&code);
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    b.push(1);
    leb(module.len(), &mut b);
    b.extend_from_slice(&module);
    b
}

#[test]
fn a_function_too_large_to_compile_quickly_is_refused_before_compiling() {
    let Err(Error::Load(m)) = Plugin::load(
        &component_with_a_function_of(200 * 1024),
        &Limits::default(),
    ) else {
        panic!()
    };
    assert!(m.starts_with("a function of 200 KiB"), "{m}");
    // A small one passes the screen and fails only on the missing contract.
    let Err(Error::Load(m)) = Plugin::load(&component_with_a_function_of(10), &Limits::default())
    else {
        panic!()
    };
    assert!(m.contains("coxswain:plugin/reader"), "{m}");
}

#[test]
fn reads_stay_inside_the_files_handed_in() {
    let body = "SAMPLE1 far\n";
    let files = vec![file("far", body), file("far.idx", "companion")];
    let p = sample()
        .preview("sample", files, &Limits::default())
        .unwrap();
    let Content::Text(t) = p.content else {
        panic!()
    };
    assert_eq!(
        t,
        "at end Some(0), past end None, near end Some(3), file 7 None None, file 1 Some(\"companion\")"
    );
    // Handed no companion, file 1 is not there.
    let p = sample()
        .preview("sample", vec![file("far2", body)], &Limits::default())
        .unwrap();
    let Content::Text(t) = p.content else {
        panic!()
    };
    assert!(t.ends_with("file 1 None"), "{t}");
}

#[test]
fn a_read_larger_than_the_contract_allows_stops_the_plugin() {
    let Err(Error::Trap(m)) = run("huge") else {
        panic!("{:?}", run("huge"))
    };
    assert!(m.contains("at most 1048576"), "{m}");
}

#[test]
fn reads_cost_fuel() {
    // Enough fuel for the sample's own work on a small file, not for 64 KiB reads of a large one.
    let limits = Limits {
        fuel: 2_000_000,
        ..Limits::default()
    };
    assert!(run_with("table", &limits).is_ok());
    let big = format!("SAMPLE1 text\n{}", "x".repeat(32 * 1024 * 1024));
    let r = sample().preview("sample", vec![file("big", &big)], &limits);
    assert_eq!(r, Err(Error::OutOfFuel));
}

/// A component whose only content is an import of `name`: an instance with one function `f`
/// (an instance with nothing in it would be satisfied by anything).
pub(super) fn component_importing(name: &str) -> Vec<u8> {
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    // Type section: one instance type declaring a function type () -> () and exporting `f` of it.
    let instance = [
        0x42, 2, 0x01, 0x40, 0x00, 0x01, 0x00, 0x04, 0x00, 1, b'f', 0x01, 0,
    ];
    b.extend_from_slice(&[7, instance.len() as u8 + 1, 1]);
    b.extend_from_slice(&instance);
    // Import section: `name` as an instance of that type.
    let mut import = vec![1, 0, name.len() as u8];
    import.extend_from_slice(name.as_bytes());
    import.extend_from_slice(&[0x05, 0]);
    b.push(10);
    b.push(import.len() as u8);
    b.extend_from_slice(&import);
    b
}

#[test]
fn a_component_importing_anything_else_is_refused_when_loaded() {
    for name in [
        "wasi:cli/environment@0.2.0",
        "wasi:filesystem/preopens@0.2.0",
        "wasi:sockets/tcp@0.2.0",
        "coxswain:plugin/secret@0.1.0",
    ] {
        let Err(Error::Load(m)) = Plugin::load(&component_importing(name), &Limits::default())
        else {
            panic!("{name} loaded")
        };
        assert!(m.contains(name) && m.contains("import"), "{name}: {m}");
    }
}

/// A component holding one core module with two memories.
fn component_with_two_memories() -> Vec<u8> {
    let module = b"\0asm\x01\0\0\0\x05\x05\x02\x00\x01\x00\x01";
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    b.push(1);
    b.push(module.len() as u8);
    b.extend_from_slice(module);
    b
}

#[test]
fn a_second_memory_is_refused_when_loaded() {
    let Err(Error::Load(m)) = Plugin::load(&component_with_two_memories(), &Limits::default())
    else {
        panic!()
    };
    assert!(m.contains("memor"), "{m}");
}

#[test]
fn what_is_no_component_or_too_large_is_refused() {
    assert!(matches!(
        Plugin::load(b"\0asm\x01\0\0\0", &Limits::default()),
        Err(Error::Load(_))
    ));
    assert!(matches!(
        Plugin::load(b"not wasm", &Limits::default()),
        Err(Error::Load(_))
    ));
    let small = Limits {
        wasm_bytes: 10,
        ..Limits::default()
    };
    assert_eq!(Plugin::load(&[0; 11], &small).err(), Some(Error::TooLarge));
}

/// The SDK's builders (plugins/sdk) keep within the limits the host checks: the sample pushes far
/// more than fits through them, and the host takes what they kept.
#[test]
fn what_the_sdk_builds_passes_the_host() {
    let Content::Table(t) = run("full-table").unwrap().content else {
        panic!()
    };
    assert_eq!(t.columns.len(), content::MAX_COLUMNS);
    assert_eq!(t.rows[0][0].len(), content::MAX_CELL);
    assert!(t.rows.len() > 1 && t.rows.len() < content::MAX_ROWS);
    assert_eq!(t.total, Some(1501));
    let Content::Tree(n) = run("full-tree").unwrap().content else {
        panic!()
    };
    assert!(n.len() > 1000 && n.len() < 10_000);
    assert!(n.iter().all(|n| n.label.len() == content::MAX_LABEL));
}

/// `coxswain --plugin test`'s run of one file: the sample's own manifest picks the read by its
/// magic, hands in the companion beside it, and says what the call used.
#[test]
fn a_file_is_tried_as_coxswain_would_read_it() {
    let toml = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/sample/plugin.toml"),
    )
    .unwrap();
    let m = manifest::parse(&toml).unwrap();
    let dir = std::env::temp_dir().join(format!("coxswain-plugin-try-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("a.any");
    std::fs::write(&f, "SAMPLE1 far\n").unwrap();
    let limits = Limits::default();
    // No companion: said, and the plugin gets file 0 only.
    let t = install::try_file(&m, sample(), &f, &limits);
    assert_eq!(t.read.as_deref(), Some("sample"));
    assert_eq!(t.missing, vec!["a.idx".to_string()]);
    let Content::Text(text) = t.result.unwrap().content else {
        panic!()
    };
    assert!(text.ends_with("file 1 None"), "{text}");
    assert!(t.usage.fuel > 0 && t.usage.fuel < limits.fuel);
    assert!(t.usage.memory > 0 && t.usage.memory <= limits.memory);
    std::fs::write(dir.join("a.idx"), "companion").unwrap();
    let t = install::try_file(&m, sample(), &f, &limits);
    assert!(t.missing.is_empty());
    let Content::Text(text) = t.result.unwrap().content else {
        panic!()
    };
    assert!(text.ends_with("Some(\"companion\")"), "{text}");
    // A file no read takes is not handed to the plugin.
    std::fs::write(&f, "NOT A SAMPLE").unwrap();
    let t = install::try_file(&m, sample(), &f, &limits);
    assert!(t.read.is_none() && t.result.is_err() && t.usage.fuel == 0);
    // What breaks the contract comes back as the contract's error, with what it used.
    std::fs::write(&f, "SAMPLE1 rows\n").unwrap();
    let t = install::try_file(&m, sample(), &f, &limits);
    assert!(
        matches!(t.result, Err(Error::Contract(_))),
        "{:?}",
        t.result.err()
    );
    assert!(t.usage.fuel > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// plugins/samples/tinygo, built by its build.sh, its path in COXSWAIN_TINYGO_PLUGIN: a component
/// from another language's toolchain, which imports WASI for its runtime (#1205). CI builds it on
/// Linux only, so elsewhere these tests pass without it.
fn tinygo() -> Option<&'static Plugin> {
    static P: OnceLock<Option<Plugin>> = OnceLock::new();
    P.get_or_init(|| {
        let Some(path) = std::env::var_os("COXSWAIN_TINYGO_PLUGIN") else {
            if cfg!(target_os = "linux") {
                panic!("COXSWAIN_TINYGO_PLUGIN: build plugins/samples/tinygo/build.sh and set it to the path it prints");
            }
            return None;
        };
        Some(Plugin::load(&std::fs::read(path).expect("read the TinyGo sample"), &Limits::default()).expect("load the TinyGo sample"))
    })
    .as_ref()
}

fn tinygo_run(kind: &str, body: &str) -> Option<(Result<Preview, Error>, Usage)> {
    Some(tinygo()?.preview_measured(kind, vec![file("a.tsv", body)], &Limits::default()))
}

fn text_of(p: Result<Preview, Error>) -> String {
    match p.unwrap().content {
        Content::Text(t) => t,
        c => panic!("{c:?}"),
    }
}

#[test]
fn a_tinygo_component_previews_a_file() {
    let Some((p, _)) = tinygo_run("tsv", "name\tsize\na\t1\nb\t2\n") else {
        return;
    };
    let Content::Table(t) = p.unwrap().content else {
        panic!()
    };
    assert_eq!(t.columns, vec!["name", "size"]);
    assert_eq!(t.rows, vec![vec!["a", "1"], vec!["b", "2"]]);
    assert_eq!(t.total, Some(2));
}

#[test]
fn wasi_reaches_nothing_outside() {
    let Some((p, _)) = tinygo_run("probe", "") else {
        return;
    };
    let got = text_of(p);
    let lines: Vec<&str> = got.lines().collect();
    let say = |what: &str| {
        lines
            .iter()
            .find_map(|l| l.strip_prefix(&format!("{what}: ")))
            .unwrap_or_else(|| panic!("{what} missing from\n{got}"))
    };
    assert!(!got.contains("GOT IT"), "{got}");
    assert_eq!(say("preopens"), "0");
    for what in ["read /etc/passwd", "list /", "list .", "write /tmp"] {
        assert!(say(what).starts_with("refused"), "{what}: {got}");
    }
    assert_eq!(say("environment"), "0");
    assert_eq!(say("arguments"), "0");
    assert!(say("stdin").starts_with("0 bytes, EOF"), "{got}");
    for what in ["tcp socket", "udp socket", "name lookup"] {
        assert_eq!(say(what), "refused: access-denied", "{what}");
    }
    // The wall clock is frozen; randomness comes from the system.
    assert_eq!(say("wall clock"), "2000-01-01T00:00:00Z");
    assert!(say("random").starts_with("<nil> "), "{got}");
}

#[test]
fn stdout_and_stderr_are_kept_up_to_a_bound() {
    let Some((p, usage)) = tinygo_run("print", "") else {
        return;
    };
    assert_eq!(text_of(p), "printed");
    assert_eq!(usage.output.len(), wasi::OUTPUT_KEPT);
    assert!(usage.output.starts_with(b"xxx"));
    // 4 MiB to each, all but what was kept dropped.
    assert_eq!(usage.output_dropped, (8 << 20) - wasi::OUTPUT_KEPT as u64);
}

#[test]
fn a_sleep_passes_at_once_on_the_plugins_own_clock() {
    // An hour on its clock, none on ours: the default deadline would stop a real one.
    let Some((p, _)) = tinygo_run("sleep", "") else {
        return;
    };
    let got = text_of(p);
    assert!(got.starts_with("slept 1h0m0.0000"), "{got}");
}

#[test]
fn the_sealed_wasi_keeps_its_limits() {
    let trap = |kind: &str, why: &str| {
        let Some((p, _)) = tinygo_run(kind, "") else {
            return;
        };
        let Err(Error::Trap(m)) = p else {
            panic!("{kind}: {p:?}")
        };
        assert!(m.contains(why), "{kind}: {m}");
    };
    trap("handles", "more than 10000 WASI handles");
    trap("random", "random bytes asked for");
    trap("exit", "the plugin exited");
    // WASI calls cost fuel: a loop of them ends as a loop in WebAssembly does.
    let Some(t) = tinygo() else { return };
    let limits = Limits {
        fuel: 50_000_000,
        ..Limits::default()
    };
    let (p, usage) = t.preview_measured("spin", vec![file("a.tsv", "")], &limits);
    assert_eq!(p, Err(Error::OutOfFuel));
    assert!(usage.fuel >= limits.fuel, "{usage:?}");
}

/// #1199: the sample installed (in the tests' own home) shows a sample file once its type is
/// given to it (a text file stays Coxswain's until then); the preview runs through it.
#[test]
fn an_installed_plugin_shows_and_reads_a_file_it_claims() {
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    let wasm = std::path::PathBuf::from(
        std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").expect("COXSWAIN_SAMPLE_PLUGIN"),
    );
    let pkg = install::Package::read(&wasm.with_file_name("sample-plugin"))
        .expect("the sample's package beside it");
    pkg.load().unwrap();
    pkg.install(true).unwrap();
    let dir = std::env::temp_dir().join(format!("coxswain-plugin-claim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("numbers.smp");
    std::fs::write(&f, "SAMPLE1 table\na\tb\n1\t2\n").unwrap();
    let other = dir.join("notes.smp");
    std::fs::write(&other, "just words\n").unwrap();
    assert!(
        registry::claim(&f).is_none(),
        "text: Coxswain's until its type is given to the plugin"
    );
    let mut cfg = crate::config::PluginsConfig::default();
    cfg.types.insert("smp".into(), "sample/smp".into());
    registry::set(&cfg);
    let c = registry::claim(&f).expect("the sample claims it, chosen for .smp");
    assert!(registry::claim(&other).is_none(), "not its bytes");
    let p = run::preview(&f, &c).unwrap();
    assert!(matches!(p.content, Content::Table(_)), "{p:?}");
    assert!(
        content::lines(&p).contains("a │ b\n──┼──\n1 │ 2"),
        "{}",
        content::lines(&p)
    );
    assert_eq!(p.text, "smp text", "the read the type was given to");
    // The part turned off: the choice no longer stands.
    cfg.off.push("sample/smp".into());
    registry::set(&cfg);
    assert!(registry::claim(&f).is_none());
    registry::set(&crate::config::PluginsConfig::default());

    // #1288, Find and Ask: the store reads a file through the plugin only once it may take it,
    // reads again only what it can take, gives the files back to Coxswain's reader when the
    // plugin goes, and stops giving a plugin files after five failures in a scan.
    use crate::store::{Store, scan};
    use std::sync::atomic::AtomicBool;
    let docs = dir.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let launches = docs.join("launches.smp");
    std::fs::write(&launches, "SAMPLE1 table\nmission\tcrew\nOrbit\t3\n").unwrap();
    let note = docs.join("note.smp");
    std::fs::write(&note, "just plain words\n").unwrap();
    let words = docs.join("words.txt");
    std::fs::write(&words, "harbour schedule\n").unwrap();
    // A sample file inside an archive: read by Coxswain, never through a plugin.
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("packed.smp"),
        "SAMPLE1 table\nvoyage\tcrew\nSea\t2\n",
    )
    .unwrap();
    crate::archive::create(&docs.join("bundle.zip"), &[src.join("packed.smp")]).unwrap();
    let store = Store::open(&dir.join("search.db")).unwrap();
    let scfg = crate::config::SearchConfig {
        text_roots: vec![docs.clone()],
        archives: true,
        ..Default::default()
    };
    let go = AtomicBool::new(false);
    let names = |q: &str| {
        store
            .search(q, None, 10)
            .hits
            .iter()
            .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(
        names("mission"),
        ["launches.smp"],
        "Coxswain's own text first"
    );
    assert!(names("smp").is_empty());
    store.put_chunk(&note);
    // Not chosen: the plugin may take only files without text, so nothing with text is read again.
    store.plugin_readers(&registry::readers().unwrap()).unwrap();
    assert_eq!(
        (store.read_state(&launches), store.read_state(&words)),
        (Some(true), Some(true)),
        "a text file is not read again on install"
    );
    // Chosen for .smp: its text files are read through it.
    let mut chosen = crate::config::PluginsConfig::default();
    chosen.types.insert("smp".into(), "sample/smp".into());
    registry::set(&chosen);
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(
        names("smp"),
        ["launches.smp"],
        "the plugin's text, and none of the archive's member"
    );
    assert!(names("mission").is_empty());
    assert_eq!(names("voyage").len(), 1, "the member read by Coxswain");
    assert_eq!(names("harbour"), ["words.txt"], "the rest as it was");
    assert_eq!(store.part_of(&launches).as_deref(), Some("sample/smp"));
    assert_eq!(
        (store.part_of(&note), store.chunks_of(&note)),
        (None, 1),
        "read again, not taken by the plugin: its vectors kept"
    );
    // Compare and a mail's attachments never run a plugin.
    assert!(crate::extract::text_of(&launches, 40, 1 << 20).is_some_and(|t| t.contains("mission")));
    // What plugins show not known (the plugins folder cannot be listed, config.toml did not
    // load): what they read stays as it is.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = install::folder().unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(&root).is_ok();
        scan(&store, &scfg, &go).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        // (A test run as root reads it anyway: nothing to prove then.)
        if !readable {
            assert_eq!(
                names("smp"),
                ["launches.smp"],
                "kept while the folder cannot be listed"
            );
        }
    }
    // A file of its type that comes while not known is left unread, so the plugin gets it once
    // it is known again (Coxswain's reader would keep it from the plugin for good); the store
    // says why, once a scan.
    let fresh = docs.join("fresh.smp");
    std::fs::write(
        &fresh,
        "SAMPLE1 table
rocket	crew
Lift	4
",
    )
    .unwrap();
    registry::set_unknown();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(
        names("smp"),
        ["launches.smp"],
        "kept while config.toml does not load"
    );
    assert_eq!(store.read_state(&fresh), None, "left for a scan that knows");
    // The sample's part told by first bytes takes only files that are not text: a text file is
    // read by Coxswain still, one that is not waits.
    let plain = docs.join("notes.txt");
    std::fs::write(&plain, "rocket notes\n").unwrap();
    let blob = docs.join("blob.zzq");
    std::fs::write(&blob, [0u8, 159, 146, 150, 0, 1, 2, 255, 254, 0]).unwrap();
    assert_eq!(crate::viewers::kind_of("blob.zzq", false), "text");
    registry::set_unknown();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(
        store.read_state(&plain),
        Some(true),
        "a text file is read by Coxswain"
    );
    assert_eq!(store.read_state(&blob), None, "one that is not text waits");
    std::fs::remove_file(&plain).unwrap();
    std::fs::remove_file(&blob).unwrap();
    assert!(
        store
            .noted()
            .iter()
            .any(|(p, w)| p.is_none() && w == crate::store::NOTED[4].0),
        "{:?}",
        store.noted()
    );
    // A plugin's plugin.toml that cannot be read: not known either.
    let broken = install::folder().unwrap().join("broken").join("1.0.0");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("plugin.toml"), "not a manifest").unwrap();
    registry::set(&chosen);
    assert!(registry::readers().is_none());
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(
        store.read_state(&fresh),
        None,
        "left while a plugin.toml cannot be read"
    );
    std::fs::remove_dir_all(broken.parent().unwrap()).unwrap();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(
        store.part_of(&fresh).as_deref(),
        Some("sample/smp"),
        "read through the plugin once known"
    );
    std::fs::remove_file(&fresh).unwrap();
    // The manifest's content raised: what the part read is read again, its passages dropped.
    store.put_chunk(&launches);
    let raised = dir.join("raised");
    std::fs::create_dir_all(&raised).unwrap();
    let pkg_dir = wasm.with_file_name("sample-plugin");
    std::fs::copy(pkg_dir.join("sample.wasm"), raised.join("sample.wasm")).unwrap();
    let toml = std::fs::read_to_string(pkg_dir.join("plugin.toml"))
        .unwrap()
        .replace("kind = \"wasm\"", "kind = \"wasm\"\ncontent = 2");
    std::fs::write(raised.join("plugin.toml"), toml).unwrap();
    install::Package::read(&raised)
        .unwrap()
        .install(true)
        .unwrap();
    store.plugin_readers(&registry::readers().unwrap()).unwrap();
    assert_eq!(
        (store.chunks_of(&launches), store.read_state(&launches)),
        (0, None),
        "dropped and waiting to be read"
    );
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(names("smp"), ["launches.smp"]);
    // Five fuel loops and a sixth: the sixth is left unread, the plugin named once.
    for i in 0..6 {
        std::fs::write(docs.join(format!("loop{i}.smp")), "SAMPLE1 loop\n").unwrap();
    }
    scan(&store, &scfg, &go).unwrap();
    let unread = (0..6)
        .filter(|i| {
            store
                .read_state(&docs.join(format!("loop{i}.smp")))
                .is_none()
        })
        .count();
    assert_eq!(
        unread, 2,
        "the fifth failure and the sixth file wait for the next scan"
    );
    assert!(
        store
            .noted()
            .iter()
            .any(|(p, w)| p.as_deref() == Some("Sample reader") && w == crate::store::NOTED[3].0),
        "{:?}",
        store.noted()
    );
    // A plugin's quick refusals do not count against it: five files it declines, then one it
    // reads, in one scan.
    let c = registry::claim(&launches).unwrap();
    run::scan_started();
    for i in 0..5 {
        let no = docs.join(format!("no{i}.smp"));
        std::fs::write(&no, "SAMPLE1 error\n").unwrap();
        assert_eq!(run::text(&no, &c), run::Text::Read(None));
    }
    assert!(
        matches!(run::text(&launches, &c), run::Text::Read(Some(_))),
        "the good one is read"
    );
    for i in 0..5 {
        std::fs::remove_file(docs.join(format!("no{i}.smp"))).unwrap();
    }
    // Files gone: their rows go; a file coming after (its id may be reused) has none.
    let rows = store.plugin_rows();
    for i in 0..6 {
        std::fs::remove_file(docs.join(format!("loop{i}.smp"))).unwrap();
    }
    scan(&store, &scfg, &go).unwrap();
    assert!(
        store.plugin_rows() < rows,
        "{} of {rows}",
        store.plugin_rows()
    );
    let later = docs.join("later.txt");
    std::fs::write(&later, "afterwards\n").unwrap();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(store.part_of(&later), None);
    // The plugin removed: its files go back to Coxswain's reader.
    install::remove("sample").unwrap();
    registry::set(&crate::config::PluginsConfig::default());
    scan(&store, &scfg, &go).unwrap();
    assert!(names("smp").is_empty(), "its text gone");
    assert_eq!(names("mission"), ["launches.smp"], "Coxswain's text again");
    let _ = std::fs::remove_dir_all(&dir);
}
