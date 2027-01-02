//! Install, list and remove in a folder of the test's own; the package's entry is not loaded
//! here (the host's tests load the sample).

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn root() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let r = std::env::temp_dir().join(format!(
        "coxswain-plugin-install-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&r);
    fs::create_dir_all(&r).unwrap();
    r
}

fn install_in(root: &Path, p: &Package, replace: bool) -> Result<PathBuf, String> {
    super::install_in(root, p, replace, |_| Ok(()))
}

fn toml(version: &str) -> String {
    format!(
        "[plugin]\nid = \"foo\"\nname = \"Foo\"\npublisher = \"Me\"\nversion = \"{version}\"\ncontract = \"0.2\"\nkind = \"wasm\"\nentry = \"foo.wasm\"\n\n[[reads]]\nid = \"foo\"\nname = \"Foo files\"\nextensions = [\"foo\"]\n"
    )
}

fn package(dir: &Path, version: &str, entry: &[u8]) -> PathBuf {
    let p = dir.join(format!("pkg-{version}"));
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("plugin.toml"), toml(version)).unwrap();
    fs::write(p.join("foo.wasm"), entry).unwrap();
    p
}

#[test]
fn a_package_installs_lists_replaces_and_removes() {
    let (src, root) = (root(), root());
    let one = Package::read(&package(&src, "1.0.0", b"one")).unwrap();
    let at = install_in(&root, &one, false).unwrap();
    assert_eq!(at, root.join("foo").join("1.0.0"));
    assert_eq!(fs::read(at.join("foo.wasm")).unwrap(), b"one");
    // Read back through its plugin.toml path too.
    let two = Package::read(&package(&src, "2.0.0", b"two").join("plugin.toml")).unwrap();
    let e = install_in(&root, &two, false).unwrap_err();
    assert!(e.contains("1.0.0"), "{e}");
    assert_eq!(fs::read(at.join("foo.wasm")).unwrap(), b"one");
    install_in(&root, &two, true).unwrap();
    let all = list_in(&root);
    assert_eq!(all.len(), 1);
    let (m, dir) = all[0].as_ref().unwrap();
    assert_eq!(
        (m.version.as_str(), dir),
        ("2.0.0", &root.join("foo").join("2.0.0"))
    );
    assert!(!root.join("foo").join("1.0.0").exists());
    // Nothing of the work left beside it.
    assert_eq!(left(&root), ["foo"]);
    remove_in(&root, "foo").unwrap();
    assert!(list_in(&root).is_empty());
    assert!(remove_in(&root, "foo").is_err());
    assert!(remove_in(&root, "..").is_err());
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_package_is_checked_before_anything_is_written() {
    let src = root();
    let p = package(&src, "1.0.0", b"x");
    // An entry larger than a plugin may be.
    fs::write(
        p.join("foo.wasm"),
        vec![0u8; Limits::default().wasm_bytes + 1],
    )
    .unwrap();
    assert!(Package::read(&p).is_err());
    // A manifest the parser refuses, naming its field.
    fs::write(p.join("foo.wasm"), b"x").unwrap();
    fs::write(p.join("plugin.toml"), toml("1.0").as_bytes()).unwrap();
    assert!(Package::read(&p).err().unwrap().contains("plugin.version"));
    // A folder without a manifest.
    assert!(Package::read(&src).is_err());
    let _ = fs::remove_dir_all(&src);
}

#[cfg(unix)]
#[test]
fn links_are_refused() {
    let src = root();
    let p = package(&src, "1.0.0", b"x");
    fs::remove_file(p.join("foo.wasm")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", p.join("foo.wasm")).unwrap();
    assert!(Package::read(&p).is_err());
    fs::remove_file(p.join("foo.wasm")).unwrap();
    fs::write(p.join("foo.wasm"), b"x").unwrap();
    fs::rename(p.join("plugin.toml"), src.join("real.toml")).unwrap();
    std::os::unix::fs::symlink(src.join("real.toml"), p.join("plugin.toml")).unwrap();
    assert!(Package::read(&p).is_err());
    // An installed id that is a link is never followed or removed.
    let root = root();
    std::os::unix::fs::symlink(&src, root.join("foo")).unwrap();
    assert!(remove_in(&root, "foo").is_err());
    assert!(src.join("real.toml").exists());
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_plugin_names_the_systems_it_runs_on() {
    let mut m = manifest::parse(toml("1.0.0").as_bytes()).unwrap();
    assert!(not_here(&m).is_none());
    m.systems = Some(vec!["none-such".into()]);
    assert!(not_here(&m).unwrap().contains("none-such"));
}

#[test]
fn a_bare_plugin_toml_names_the_folder_it_is_in() {
    assert_eq!(package_dir(Path::new("plugin.toml")), Path::new("."));
    assert_eq!(package_dir(Path::new("a/plugin.toml")), Path::new("a"));
    assert_eq!(package_dir(Path::new("a")), Path::new("a"));
}

/// An install stopped between its two moves left the old copy aside: the next puts it back.
#[test]
fn an_install_stopped_halfway_is_mended_by_the_next() {
    let (src, root) = (root(), root());
    let one = Package::read(&package(&src, "1.0.0", b"one")).unwrap();
    install_in(&root, &one, false).unwrap();
    fs::rename(root.join("foo"), root.join(".old-foo")).unwrap();
    let two = Package::read(&package(&src, "2.0.0", b"two")).unwrap();
    assert!(install_in(&root, &two, false).is_err());
    assert_eq!(fs::read(root.join("foo/1.0.0/foo.wasm")).unwrap(), b"one");
    assert!(!root.join(".old-foo").exists());
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

/// #1337: both apps installing the same plugin at once. Each install that says it is done was
/// whole when it said so, and what is left is one of them, whole.
#[test]
fn two_installs_at_once_leave_a_whole_one() {
    let (src, root) = (root(), root());
    let big = |b: u8| vec![b; 3 << 20];
    let pkgs = [("1.0.0", b'1'), ("2.0.0", b'2')].map(|(v, b)| Package::read(&package(&src, v, &big(b))).unwrap());
    for _ in 0..20 {
        let done: Vec<Result<PathBuf, String>> = std::thread::scope(|s| {
            let all: Vec<_> = pkgs.iter().map(|p| s.spawn(|| install_in(&root, p, true))).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for d in done {
            d.expect("the second waits for the first");
        }
        let all = list_in(&root);
        assert_eq!(all.len(), 1, "{all:?}");
        let (m, dir) = all[0].as_ref().unwrap();
        assert_eq!(fs::read(dir.join("foo.wasm")).unwrap(), big(m.version.as_bytes()[0]));
        assert_eq!(left(&root), ["foo"]);
    }
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

/// Held for good by another program (a stopped app): said, nothing touched.
#[test]
fn an_install_under_way_elsewhere_is_waited_for_then_said() {
    let (src, root) = (root(), root());
    let one = Package::read(&package(&src, "1.0.0", b"one")).unwrap();
    install_in(&root, &one, false).unwrap();
    let held = alone(&root, Duration::ZERO).unwrap();
    assert_eq!(alone(&root, Duration::ZERO).unwrap_err(), t!("plugin.busy"));
    drop(held);
    assert!(alone(&root, Duration::ZERO).is_ok(), "let go");
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

fn manifest(name: &str, publisher: &str, version: &str, extensions: &str) -> Manifest {
    let toml = format!(
        "[plugin]\nid = \"foo\"\nname = \"{name}\"\npublisher = \"{publisher}\"\nversion = \"{version}\"\ncontract = \"0.2\"\nkind = \"wasm\"\nentry = \"foo.wasm\"\n\n[[reads]]\nid = \"foo\"\nname = \"Foo files\"\nextensions = [{extensions}]\n"
    );
    manifest::parse(toml.as_bytes()).unwrap()
}

fn chosen() -> PluginsConfig {
    PluginsConfig { types: [("foo".to_string(), "foo/foo".to_string())].into(), text: vec!["foo/foo".into()], off: vec!["foo/old".into()], ..Default::default() }
}

/// #1512: a file's name in a package reaches a message, and so the terminal, plain: no escape
/// codes, no direction characters.
#[cfg(unix)]
#[test]
fn a_hostile_file_name_is_shown_plain() {
    let src = root();
    let p = package(&src, "1.0.0", b"one");
    let toml = toml("1.0.0").replace("entry =", "kinds = [\"web\", \"blocks\"]\nentry =");
    fs::write(p.join("plugin.toml"), toml).unwrap();
    fs::create_dir_all(p.join("web")).unwrap();
    fs::write(p.join("web").join("\u{1b}]0;owned\u{7}\u{202e}"), b"x").unwrap();
    let e = Package::read(&p).err().unwrap();
    assert!(e.contains("owned") && !e.chars().any(|c| c.is_control() || c == '\u{202e}'), "{e:?}");
    let e = Package::read(&p.join("no\u{1b}[31m")).err().unwrap();
    assert!(!e.contains('\u{1b}'), "{e:?}");
    let _ = fs::remove_dir_all(&src);
}

/// #1509: what a replacement changes is shown with what it was, and that the user's choices go.
#[test]
fn a_replacement_shows_what_it_changes() {
    let old = manifest("Foo", "Me", "1.0.0", "\"foo\"");
    let ask = |new: &Manifest| asked(new, Some(Ok((old.clone(), PathBuf::new()))), &chosen(), &[]);
    let was = |a: &Asked| a.fields.iter().filter_map(|f| Some((f.0, f.3.clone()?))).collect::<Vec<_>>();
    let a = ask(&manifest("Foo", "Me", "1.1.0", "\"foo\""));
    assert_eq!((a.old.as_deref(), was(&a), a.warnings.len()), (Some("1.0.0"), vec![("version", "1.0.0".to_string())], 0), "an update as it should be");
    let a = ask(&manifest("Foo", "Another", "1.1.0", "\"foo\", \"key\""));
    let reads = "Foo files (.foo)".to_string();
    assert_eq!(was(&a), [("publisher", "Me".to_string()), ("version", "1.0.0".into()), ("reads", reads)]);
    assert_eq!(a.warnings, [t!("plugin.choices_go")]);
    // Nothing chosen: nothing to say. An installed one that cannot be read: the choices go.
    assert!(asked(&manifest("Bar", "Me", "1.0.0", "\"foo\""), Some(Ok((old.clone(), PathBuf::new()))), &PluginsConfig::default(), &[]).warnings.is_empty());
    let a = asked(&old, Some(Err("broken".into())), &chosen(), &[]);
    assert_eq!((a.old.as_deref(), a.warnings), (Some("?"), vec![t!("plugin.choices_go")]));
}

/// #1509: an install stopped halfway left the plugin only in `.old-foo`: it is put back before
/// the dialog, which then asks to replace it, as the install will.
#[test]
fn a_plugin_left_aside_is_put_back_before_the_question() {
    let (src, root) = (root(), root());
    let one = Package::read(&package(&src, "1.0.0", b"one")).unwrap();
    let two = Package::read(&package(&src, "2.0.0", b"two")).unwrap();
    install_in(&root, &one, false).unwrap();
    fs::rename(root.join("foo"), root.join(".old-foo")).unwrap();
    let a = two.asked_in(&root, &PluginsConfig::default());
    assert_eq!(a.old.as_deref(), Some("1.0.0"));
    assert_eq!(left(&root), ["foo"]);
    install_in(&root, &two, a.old.is_some()).unwrap();
    // Both there: the one in place is the plugin, the other is the next install's to clear.
    fs::create_dir_all(root.join(".old-foo/1.0.0")).unwrap();
    assert_eq!(two.asked_in(&root, &PluginsConfig::default()).old.as_deref(), Some("2.0.0"));
    for d in [src, root] {
        let _ = fs::remove_dir_all(d);
    }
}

/// #1512: a plugin that calls itself Coxswain is said not to be.
#[test]
fn a_plugin_naming_coxswain_is_said_not_to_be_it() {
    for name in ["Coxswain", "COXSWAIN tools", "C0xsw4in".replace('4', "a").as_str(), "\u{441}\u{43e}xswain", "Cox swain", "Ｃｏｘｓｗａｉｎ"] {
        assert!(names_coxswain(name), "{name}");
    }
    assert!(!names_coxswain("Cox files") && !names_coxswain("Swain"));
    let a = asked(&manifest("Foo", "Coxswain", "1.0.0", "\"foo\""), None, &PluginsConfig::default(), &[]);
    assert_eq!((a.old, a.warnings), (None, vec![t!("plugin.not_coxswain")]));
    // Its id too, which Settings and `--plugin list` show (#1528).
    let mut m = manifest("Foo", "Foo", "1.0.0", "\"foo\"");
    m.id = "c0xswain-tools".into();
    let a = asked(&m, None, &PluginsConfig::default(), &[]);
    assert_eq!(a.warnings, vec![t!("plugin.not_coxswain")]);
}

/// #1509: the choices are dropped before the new version is in place, a part turned off stays
/// off, and a config.toml that cannot be changed stops the install.
#[test]
fn choices_go_before_another_plugin_takes_the_id() {
    let dir = root();
    let config = dir.join("config.toml");
    let text = "[plugins]\ntext = [\"foo/foo\", \"bar/x\"]\noff = [\"foo/old\"]\n\n[plugins.types]\nfoo = \"foo/foo\"\nbar = \"bar/x\"\n";
    fs::write(&config, text).unwrap();
    let (cfg, dropped) = registry::drop_choices(&config, "foo", false).unwrap();
    assert!(dropped);
    assert_eq!((cfg.plugins.text, cfg.plugins.off), (vec!["bar/x".to_string()], vec!["foo/old".to_string()]));
    assert_eq!(cfg.plugins.types.into_iter().collect::<Vec<_>>(), [("bar".to_string(), "bar/x".to_string())]);
    assert!(!registry::drop_choices(&config, "foo", false).unwrap().1, "nothing left to drop");

    let (src, plugins) = (root(), root());
    let one = Package::read(&package(&src, "1.0.0", b"one")).unwrap();
    let two = Package::read(&package(&src, "2.0.0", b"two")).unwrap();
    install_in(&plugins, &one, false).unwrap();
    let e = super::install_in(&plugins, &two, true, |old| {
        assert_eq!(old.unwrap().version, "1.0.0");
        assert!(plugins.join("foo/1.0.0").exists(), "the old one is still in place");
        Err("no".into())
    });
    assert_eq!(e.unwrap_err(), "no");
    assert_eq!(left(&plugins), ["foo"]);
    assert!(plugins.join("foo/1.0.0/foo.wasm").exists());
    for d in [dir, src, plugins] {
        let _ = fs::remove_dir_all(d);
    }
}

/// A virus scanner still reads a file just written when its folder gets its name: the install
/// waits for it, a new one and a replace (#2022).
#[cfg(windows)]
#[test]
fn an_install_waits_for_a_reader_of_what_it_wrote() {
    use std::os::windows::fs::OpenOptionsExt;
    let (src, plugins) = (root(), root());
    for (version, replace) in [("1.0.0", false), ("2.0.0", true)] {
        let p = Package::read(&package(&src, version, version.as_bytes())).unwrap();
        let at = super::install_in(&plugins, &p, replace, |_| {
            let held = fs::OpenOptions::new().read(true).share_mode(1).open(plugins.join(".new-foo").join(version).join("foo.wasm")).unwrap();
            crate::fs::ON_HELD.set(Some(Box::new(move || drop(held))));
            Ok(())
        });
        assert_eq!(fs::read(at.unwrap().join("foo.wasm")).unwrap(), version.as_bytes());
        assert!(crate::fs::ON_HELD.take().is_none(), "it waited");
        assert_eq!(left(&plugins), ["foo"]);
    }
    for d in [src, plugins] {
        let _ = fs::remove_dir_all(d);
    }
}

/// What is in the plugins folder but its lock.
fn left(root: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n != LOCK).collect();
    all.sort();
    all
}

/// A replace whose old copy could not be deleted (a reader holding a file of it) leaves it
/// aside; removing the plugin takes that too, so a fresh install later does not bring it back.
#[test]
fn a_removed_plugin_does_not_come_back_from_an_old_copy() {
    let (src, root) = (root(), root());
    let one = Package::read(&package(&src, "1.0.0", b"one")).unwrap();
    install_in(&root, &one, false).unwrap();
    fs::create_dir_all(root.join(".old-foo/1.0.0")).unwrap();
    fs::create_dir_all(root.join(".new-foo")).unwrap();
    remove_in(&root, "foo").unwrap();
    assert_eq!(left(&root), [""; 0]);
    let two = Package::read(&package(&src, "2.0.0", b"two")).unwrap();
    install_in(&root, &two, false).unwrap();
    assert_eq!(fs::read(root.join("foo/2.0.0/foo.wasm")).unwrap(), b"two");
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

/// A file a system or a tool leaves in the plugins folder (`desktop.ini`, `.DS_Store`) is no
/// plugin and no broken one: listing it as an error would keep Find from learning what
/// plugins read (`registry::readers`).
#[test]
fn a_stray_file_in_the_plugins_folder_is_not_listed() {
    let (src, root) = (root(), root());
    install_in(&root, &Package::read(&package(&src, "1.0.0", b"one")).unwrap(), false).unwrap();
    fs::write(root.join("desktop.ini"), b"").unwrap();
    fs::write(root.join("Thumbs.db"), b"").unwrap();
    let all = list_in(&root);
    assert_eq!(all.len(), 1);
    assert!(all[0].is_ok());
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

/// A plugin's folder without a version in it, or with another plugin's manifest, is not
/// listed as a plugin, and install replaces it when asked.
#[test]
fn a_broken_plugin_folder_is_said_and_can_be_replaced() {
    let (src, root) = (root(), root());
    fs::create_dir_all(root.join("foo")).unwrap();
    assert!(matches!(installed_in(&root, "foo"), Some(Err(_))));
    let one = Package::read(&package(&src, "1.0.0", b"one")).unwrap();
    assert!(install_in(&root, &one, false).is_err());
    install_in(&root, &one, true).unwrap();
    assert!(matches!(installed_in(&root, "foo"), Some(Ok(_))));
    // Copied by hand under another name: not what it says it is.
    fs::rename(root.join("foo"), root.join("bar")).unwrap();
    assert!(matches!(installed_in(&root, "bar"), Some(Err(_))));
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_pipe_is_not_waited_on() {
    let src = root();
    let p = package(&src, "1.0.0", b"x");
    fs::remove_file(p.join("plugin.toml")).unwrap();
    let fifo = std::ffi::CString::new(p.join("plugin.toml").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    assert!(Package::read(&p).is_err());
    let _ = fs::remove_dir_all(&src);
}

/// A folder of the test's own, removed when it is dropped.
struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Tmp {
        Tmp(root())
    }
    /// A `.zip` of `entries` (name, bytes; a name ending in `/` a folder) in it, as `name`.
    fn zip(&self, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        self.zip_with(name, |w| {
            for (n, b) in entries {
                add(w, n, b);
            }
        })
    }
    fn zip_with(&self, name: &str, f: impl FnOnce(&mut zip::ZipWriter<fs::File>)) -> PathBuf {
        let p = self.0.join(name);
        let mut w = zip::ZipWriter::new(fs::File::create(&p).unwrap());
        f(&mut w);
        w.finish().unwrap();
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn add(w: &mut zip::ZipWriter<fs::File>, name: &str, bytes: &[u8]) {
    let o = zip::write::SimpleFileOptions::default();
    match name.strip_suffix('/') {
        Some(d) => w.add_directory(d, o).unwrap(),
        None => {
            w.start_file(name, o).unwrap();
            std::io::Write::write_all(w, bytes).unwrap();
        }
    }
}

/// `from` made `to` (the same length) in the file at `p`: every time, or only the `which`th
/// (0 the first, -1 the last).
fn patch_at(p: &Path, from: &[u8], to: &[u8], which: Option<isize>) {
    assert_eq!(from.len(), to.len());
    let mut b = fs::read(p).unwrap();
    let at: Vec<usize> = (0..=b.len() - from.len())
        .filter(|&i| &b[i..i + from.len()] == from)
        .collect();
    assert!(!at.is_empty(), "{from:?} not in the zip");
    let chosen: Vec<usize> = match which {
        None => at,
        Some(i) if i < 0 => vec![at[at.len() - i.unsigned_abs()]],
        Some(i) => vec![at[i as usize]],
    };
    for i in chosen {
        b[i..i + to.len()].copy_from_slice(to);
    }
    fs::write(p, b).unwrap();
}

fn patch(p: &Path, from: &[u8], to: &[u8]) {
    patch_at(p, from, to, None)
}

fn refusal(p: &Path) -> String {
    Package::read(p).err().expect("refused")
}

#[test]
fn a_zip_package_reads_from_its_top_or_one_folder() {
    let d = Tmp::new();
    let t = toml("1.0.0");
    let top = Package::read(&d.zip(
        "a.zip",
        &[
            ("plugin.toml", t.as_bytes()),
            ("foo.wasm", b"one"),
            ("README.md", b"hi"),
        ],
    ))
    .unwrap();
    assert_eq!(
        (top.manifest.id.as_str(), top.entry.as_slice()),
        ("foo", &b"one"[..])
    );
    // In one folder, the extension in capitals.
    let p = Package::read(&d.zip(
        "B.ZIP",
        &[
            ("foo-1/", b""),
            ("foo-1/plugin.toml", t.as_bytes()),
            ("foo-1/foo.wasm", b"two"),
        ],
    ))
    .unwrap();
    assert_eq!(p.entry, b"two");
    let root = Tmp::new();
    let at = install_in(&root.0, &p, false).unwrap();
    assert_eq!(fs::read(at.join("foo.wasm")).unwrap(), b"two");
    assert_eq!(
        fs::read_dir(&at).unwrap().count(),
        2,
        "only plugin.toml and its entry"
    );
    // Exactly the most entries, folders counted.
    let names: Vec<String> = (0..MAX_ENTRIES - 3).map(|i| format!("f{i}")).collect();
    let mut many: Vec<(&str, &[u8])> = vec![
        ("plugin.toml", t.as_bytes()),
        ("foo.wasm", b"x"),
        ("docs/", b""),
    ];
    many.extend(names.iter().map(|n| (n.as_str(), &b""[..])));
    assert_eq!(many.len(), MAX_ENTRIES);
    Package::read(&d.zip("full.zip", &many)).unwrap();
    // Two folders deep, the entry not beside it, two manifests, none: no package.
    for (name, bad) in [
        (
            "deep",
            vec![
                ("a/b/plugin.toml", t.as_bytes()),
                ("a/b/foo.wasm", &b"x"[..]),
            ],
        ),
        (
            "apart",
            vec![("a/plugin.toml", t.as_bytes()), ("foo.wasm", b"x")],
        ),
        (
            "two",
            vec![
                ("plugin.toml", t.as_bytes()),
                ("a/plugin.toml", t.as_bytes()),
                ("foo.wasm", b"x"),
            ],
        ),
        ("none", vec![("foo.wasm", b"x")]),
    ] {
        let e = refusal(&d.zip(&format!("{name}.zip"), &bad));
        assert!(e.contains("plugin.toml"), "{name}: {e}");
    }
}

#[test]
fn a_hostile_name_is_refused_before_anything_is_unpacked() {
    let d = Tmp::new();
    let t = toml("1.0.0");
    // Each 16 bytes, written over a placeholder: no name that could be a path on some system,
    // refuses the whole package, though only plugin.toml and its entry would be unpacked.
    for name in [
        "../evil_________",
        "a/../../evil____",
        "/etc/evil_______",
        "a//b____________",
        "./a_____________",
        "C:evil__________",
        "a\\..\\evil_______",
        "NUL.x___________",
        "con.txt_________",
        "lpt1/x__________",
        "aux/____________",
        "COM0.txt________",
        "conin$.x________",
        "____________a./b",
        "______________b ",
        "_____________x<y",
        "______________\u{e9}",
        "\u{1b}[2J____________",
        "a\u{202e}txt.exe_____",
    ] {
        assert_eq!(name.len(), 16, "{name:?}");
        let z = d.zip(
            "n.zip",
            &[
                ("plugin.toml", t.as_bytes()),
                ("foo.wasm", b"x"),
                ("placeholder-name", b"y"),
            ],
        );
        patch(&z, b"placeholder-name", name.as_bytes());
        let e = refusal(&z);
        assert!(
            e.contains("is no safe path") && !e.contains('\u{1b}') && !e.contains('\u{202e}'),
            "{name:?}: {e:?}"
        );
    }
}

#[test]
fn a_hostile_entry_is_refused_before_anything_is_unpacked() {
    let d = Tmp::new();
    let t = toml("1.0.0");
    let two = |w: &mut zip::ZipWriter<fs::File>| {
        add(w, "plugin.toml", t.as_bytes());
        add(w, "foo.wasm", b"x");
    };
    // The same name twice, also in another case (one file on a case-blind disk), and a file
    // that is another entry's folder.
    for (twin, at) in [
        (&b"plugin.toml"[..], "plugin.tomx"),
        (b"PLUGIN.TOML", "plugin.tomx"),
    ] {
        let z = d.zip(
            "t.zip",
            &[
                ("plugin.toml", t.as_bytes()),
                ("foo.wasm", b"x"),
                (at, b"y"),
            ],
        );
        patch(&z, at.as_bytes(), twin);
        assert!(refusal(&z).contains("twice"));
    }
    let z = d.zip(
        "p.zip",
        &[
            ("plugin.toml", t.as_bytes()),
            ("foo.wasm", b"x"),
            ("a", b"y"),
            ("a/b", b"z"),
        ],
    );
    assert!(refusal(&z).contains("twice"));
    // A link, a device and a pipe by their type bits; the bits count whichever system wrote it.
    for (mode, host) in [
        (0o120777u32, 3u8),
        (0o020644, 3),
        (0o010644, 3),
        (0o120777, 0),
    ] {
        let z = d.zip_with("m.zip", |w| {
            two(w);
            w.start_file(
                "odd",
                zip::write::SimpleFileOptions::default().unix_permissions(0o644),
            )
            .unwrap();
        });
        // The last entry's external attributes, in the directory after every local header.
        patch_at(
            &z,
            &(0o100644u32 << 16).to_le_bytes(),
            &(mode << 16).to_le_bytes(),
            Some(-1),
        );
        if host == 0 {
            // Its "made by" byte: the directory's last entry is `odd`'s.
            let b = fs::read(&z).unwrap();
            let at = (0..b.len() - 4)
                .rev()
                .find(|&i| &b[i..i + 4] == b"PK\x01\x02")
                .unwrap();
            let mut b = b;
            b[at + 5] = host;
            fs::write(&z, b).unwrap();
        }
        let e = refusal(&z);
        assert!(
            e.contains("link, a device or a pipe"),
            "{mode:o} {host}: {e}"
        );
    }
    let z = d.zip_with("l.zip", |w| {
        two(w);
        w.add_symlink("x", "/etc/passwd", zip::write::SimpleFileOptions::default())
            .unwrap();
    });
    assert!(refusal(&z).contains("link, a device or a pipe"));
    // A folder by its name with a file's type bits.
    let z = d.zip_with("f.zip", |w| {
        two(w);
        w.add_directory(
            "dir",
            zip::write::SimpleFileOptions::default().unix_permissions(0o755),
        )
        .unwrap();
    });
    let b = fs::read(&z).unwrap();
    let mode = (0..b.len() - 4)
        .rev()
        .find(|&i| &b[i..i + 4] == b"PK\x01\x02")
        .map(|at| u32::from_le_bytes(b[at + 38..at + 42].try_into().unwrap()))
        .unwrap();
    assert_eq!(
        mode >> 16 & 0o170000,
        0o040000,
        "the zip crate writes a folder's type"
    );
    patch_at(
        &z,
        &mode.to_le_bytes(),
        &((mode & !(0o170000 << 16)) | (0o100000 << 16)).to_le_bytes(),
        Some(-1),
    );
    assert!(refusal(&z).contains("a folder by its name"));
    // Locked.
    let z = d.zip_with("k.zip", |w| {
        add(w, "plugin.toml", t.as_bytes());
        let o = zip::write::SimpleFileOptions::default()
            .with_aes_encryption(zip::AesMode::Aes256, "pw");
        w.start_file("foo.wasm", o).unwrap();
        std::io::Write::write_all(w, b"x").unwrap();
    });
    let e = refusal(&z);
    assert!(
        e.contains("locked with a password") && e.contains("foo.wasm"),
        "{e}"
    );
    // One entry more than the most, folders counted.
    let names: Vec<String> = (0..MAX_ENTRIES - 1).map(|i| format!("d{i}/")).collect();
    let mut many: Vec<(&str, &[u8])> = vec![("plugin.toml", t.as_bytes()), ("foo.wasm", b"x")];
    many.extend(names.iter().map(|n| (n.as_str(), &b""[..])));
    let e = refusal(&d.zip("many.zip", &many));
    assert!(e.contains(&format!("more than {MAX_ENTRIES}")), "{e}");
}

#[test]
fn a_zip_read_two_ways_is_refused() {
    let d = Tmp::new();
    let t = toml("1.0.0");
    let plain = || {
        d.zip(
            "z.zip",
            &[
                ("plugin.toml", t.as_bytes()),
                ("foo.wasm", b"x"),
                ("other", b"y"),
            ],
        )
    };
    Package::read(&plain()).unwrap();
    // The local header names another file than the directory does.
    let z = plain();
    patch_at(&z, b"foo.wasm", b"evil.exe", Some(0));
    assert!(refusal(&z).contains("two headers"), "{}", refusal(&z));
    // The end record counts fewer entries than the directory holds: the third is not hidden.
    let z = plain();
    let b = fs::read(&z).unwrap();
    let end = (0..b.len() - 4)
        .rev()
        .find(|&i| &b[i..i + 4] == b"PK\x05\x06")
        .unwrap();
    let mut b = b;
    b[end + 8..end + 12].copy_from_slice(&[2, 0, 2, 0]);
    fs::write(&z, b).unwrap();
    assert!(refusal(&z).contains("no plain zip"));
    // Bytes before it, or after its end record.
    for (before, after) in [(&b"MZ junk"[..], &b""[..]), (b"", b"trailing")] {
        let z = plain();
        let b = [before, &fs::read(&z).unwrap(), after].concat();
        fs::write(&z, b).unwrap();
        assert!(refusal(&z).contains("no plain zip"));
    }
    // Another zip's local records put before it, every offset moved past them: the directory
    // reads the same, but bytes before the first record would be another tool's entries.
    let z = plain();
    let evil = d.zip("evil.zip", &[("foo.wasm", b"EVIL")]);
    let e = fs::read(&evil).unwrap();
    let e_dir = u32::from_le_bytes(e[e.len() - 6..e.len() - 2].try_into().unwrap()) as usize;
    let prefix = &e[..e_dir];
    let mut b = fs::read(&z).unwrap();
    let end = b.len() - 22;
    let dir = u32::from_le_bytes(b[end + 16..end + 20].try_into().unwrap()) as usize;
    let mut i = dir;
    while b[i..i + 4] == *b"PK\x01\x02" {
        let at = u32::from_le_bytes(b[i + 42..i + 46].try_into().unwrap()) + prefix.len() as u32;
        b[i + 42..i + 46].copy_from_slice(&at.to_le_bytes());
        let n = |o: usize| u16::from_le_bytes([b[i + o], b[i + o + 1]]) as usize;
        i += 46 + n(28) + n(30) + n(32);
    }
    b[end + 16..end + 20].copy_from_slice(&((dir + prefix.len()) as u32).to_le_bytes());
    fs::write(&z, [prefix, &b].concat()).unwrap();
    assert!(refusal(&z).contains("no plain zip"), "{}", refusal(&z));
    // A local extra field that gives a name of its own (Info-ZIP's Unicode path).
    let z = d.zip_with("x.zip", |w| {
        add(w, "plugin.toml", t.as_bytes());
        let mut o = zip::write::FullFileOptions::default();
        o.add_extra_field(0x6666, [0u8; 8], false).unwrap();
        w.start_file("foo.wasm", o).unwrap();
        std::io::Write::write_all(w, b"x").unwrap();
    });
    Package::read(&z).unwrap();
    patch_at(&z, &[0x66, 0x66, 8, 0], &[0x75, 0x70, 8, 0], Some(0));
    assert!(refusal(&z).contains("two headers"), "{}", refusal(&z));
    // A name that is no UTF-8: the directory reader is unsure of it.
    let z = plain();
    patch(&z, b"other", b"ot\xffer");
    assert!(refusal(&z).contains("no plain zip"));
}

#[test]
fn a_zip_bomb_unpacks_no_more_than_the_caps() {
    let d = Tmp::new();
    let t = toml("1.0.0");
    let cap = Limits::default().wasm_bytes;
    // 9 MiB of zeros packs to a few KiB: its stated size refuses it before it is unpacked.
    let big = vec![0u8; cap + 1024 * 1024];
    let z = d.zip(
        "b.zip",
        &[("plugin.toml", t.as_bytes()), ("foo.wasm", &big)],
    );
    assert!(fs::metadata(&z).unwrap().len() < 100_000);
    let e = refusal(&z);
    assert!(e.contains("foo.wasm") && e.contains("larger than"), "{e}");
    // Its stated size (in both headers) lowered to 1 byte: unpacking stops at the cap all the
    // same, before the size or CRC is compared.
    patch(&z, &(big.len() as u32).to_le_bytes(), &1u32.to_le_bytes());
    let e = refusal(&z);
    assert!(e.contains("foo.wasm") && e.contains("larger than"), "{e}");
    // Under the cap but larger than stated: unpacked in full, then refused on its size.
    let small = vec![0u8; 4096];
    let z = d.zip(
        "s.zip",
        &[("plugin.toml", t.as_bytes()), ("foo.wasm", &small)],
    );
    patch(&z, &4096u32.to_le_bytes(), &4095u32.to_le_bytes());
    assert!(refusal(&z).contains("two headers"));
    // A package holds any entry the host takes, stored unpacked (#1293).
    assert!(MAX_ZIP > Limits::default().wasm_bytes);
    // A file over the package's own cap is not read at all.
    let huge = d.0.join("huge.zip");
    fs::File::create(&huge)
        .unwrap()
        .set_len(MAX_ZIP as u64 + 1)
        .unwrap();
    assert!(refusal(&huge).contains("larger than"));
}

/// One entry of a zip written byte by byte (`raw_zip`), for what no zip writer makes.
struct Raw {
    name: &'static str,
    method: u16,
    flags: u16,
    crc: u32,
    packed: Vec<u8>,
    size: u32,
    /// CRC, packed and size as the local header gives them.
    local: (u32, u32, u32),
    /// What follows the packed bytes (a descriptor).
    after: Vec<u8>,
}

fn crc(b: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(b);
    c.sum()
}

/// `bytes` deflated, its headers in agreement, no descriptor.
fn raw(name: &'static str, bytes: &[u8]) -> Raw {
    use std::io::Write;
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).unwrap();
    let packed = e.finish().unwrap();
    let (c, p, s) = (crc(bytes), packed.len() as u32, bytes.len() as u32);
    Raw {
        name,
        method: 8,
        flags: 0,
        crc: c,
        packed,
        size: s,
        local: (c, p, s),
        after: vec![],
    }
}

fn raw_zip(entries: &[Raw]) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    let u16s = |v: &mut Vec<u8>, xs: &[u16]| {
        xs.iter()
            .for_each(|x| v.extend_from_slice(&x.to_le_bytes()))
    };
    let u32s = |v: &mut Vec<u8>, xs: &[u32]| {
        xs.iter()
            .for_each(|x| v.extend_from_slice(&x.to_le_bytes()))
    };
    for e in entries {
        let at = out.len() as u32;
        out.extend_from_slice(b"PK\x03\x04");
        u16s(&mut out, &[20, e.flags, e.method, 0, 0]);
        u32s(&mut out, &[e.local.0, e.local.1, e.local.2]);
        u16s(&mut out, &[e.name.len() as u16, 0]);
        out.extend_from_slice(e.name.as_bytes());
        out.extend_from_slice(&e.packed);
        out.extend_from_slice(&e.after);
        dir.extend_from_slice(b"PK\x01\x02");
        u16s(&mut dir, &[20, 20, e.flags, e.method, 0, 0]);
        u32s(&mut dir, &[e.crc, e.packed.len() as u32, e.size]);
        u16s(&mut dir, &[e.name.len() as u16, 0, 0, 0, 0]);
        u32s(&mut dir, &[0, at]);
        dir.extend_from_slice(e.name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend_from_slice(&dir);
    out.extend_from_slice(b"PK\x05\x06");
    u16s(
        &mut out,
        &[0, 0, entries.len() as u16, entries.len() as u16],
    );
    u32s(&mut out, &[dir.len() as u32, start]);
    u16s(&mut out, &[0]);
    out
}

#[test]
fn a_descriptor_must_say_what_the_directory_says() {
    let d = Tmp::new();
    let t = toml("1.0.0");
    let read = |entry: Raw| {
        let p = d.0.join("r.zip");
        fs::write(&p, raw_zip(&[raw("plugin.toml", t.as_bytes()), entry])).unwrap();
        Package::read(&p)
    };
    let wasm = b"a plugin's entry, packed".as_slice();
    // Agreeing headers, and a descriptor with and without its signature: read.
    assert_eq!(read(raw("foo.wasm", wasm)).unwrap().entry, wasm);
    let later = |sig: bool, fix: &dyn Fn(&mut Raw)| {
        let mut e = raw("foo.wasm", wasm);
        e.flags = 0b1000;
        e.local = (0, 0, 0);
        if sig {
            e.after.extend_from_slice(b"PK\x07\x08");
        }
        for v in [e.crc, e.packed.len() as u32, e.size] {
            e.after.extend_from_slice(&v.to_le_bytes());
        }
        fix(&mut e);
        e
    };
    assert_eq!(read(later(true, &|_| {})).unwrap().entry, wasm);
    assert_eq!(read(later(false, &|_| {})).unwrap().entry, wasm);
    let headers = |r: Result<Package, String>| {
        let e = r.err().expect("refused");
        assert!(e.contains("two headers"), "{e}");
    };
    // The descriptor's CRC, or its sizes, not the directory's.
    headers(read(later(true, &|e| e.after[4] ^= 1)));
    headers(read(later(false, &|e| e.after[4] ^= 1)));
    headers(read(later(true, &|e| e.after[12] ^= 1)));
    // With bit 3, a local CRC or size that is given but differs.
    headers(read(later(true, &|e| e.local.0 = e.crc ^ 1)));
    headers(read(later(true, &|e| e.local.2 = e.size + 1)));
    // Bit 3 on a stored entry, whose end only its stated size could tell: a text of its own.
    let e = read(later(true, &|e| {
        e.method = 0;
        e.packed = wasm.to_vec();
        e.crc = crc(wasm);
        e.after.clear();
        e.after.extend_from_slice(b"PK\x07\x08");
        for v in [e.crc, wasm.len() as u32, wasm.len() as u32] {
            e.after.extend_from_slice(&v.to_le_bytes());
        }
    }))
    .err()
    .expect("refused");
    assert!(e.contains("stored with its sizes written after it"), "{e}");
    // An empty file stored so (Info-ZIP's zip and ditto write them), beside the two: read.
    let p = d.0.join("e.zip");
    let mut empty = raw("empty.txt", b"");
    (
        empty.method,
        empty.flags,
        empty.packed,
        empty.crc,
        empty.local,
    ) = (0, 0b1000, vec![], 0, (0, 0, 0));
    empty.after = [&b"PK\x07\x08"[..], &[0; 12]].concat();
    fs::write(
        &p,
        raw_zip(&[
            raw("plugin.toml", t.as_bytes()),
            raw("foo.wasm", wasm),
            empty,
        ]),
    )
    .unwrap();
    assert_eq!(Package::read(&p).unwrap().entry, wasm);
    // A deflate stream that ends before its packed bytes do: the rest is never read as data.
    let mut e = raw("foo.wasm", wasm);
    e.packed.extend_from_slice(b"hidden");
    e.local.1 = e.packed.len() as u32;
    headers(read(e));
    // A wrong CRC in both headers.
    let mut e = raw("foo.wasm", wasm);
    e.crc ^= 1;
    e.local.0 = e.crc;
    headers(read(e));
}

/// A separate program (#1203): read and loaded without being run, installed runnable by its
/// owner alone; on Windows only an `.exe`.
#[test]
fn a_program_installs_runnable_and_an_exe_on_windows() {
    let src = root();
    let p = src.join("prog");
    fs::create_dir_all(&p).unwrap();
    let manifest = |entry: &str| {
        toml("1.0.0").replace("kind = \"wasm\"", "kind = \"program\"").replace("foo.wasm", entry).replace("[[reads]]", &format!("arch = [\"{}\"]\n\n[[reads]]", std::env::consts::ARCH))
    };
    fs::write(p.join("foo.exe"), b"MZ").unwrap();
    fs::write(p.join("foo"), b"#!/bin/sh\n").unwrap();
    fs::write(p.join("plugin.toml"), manifest("foo")).unwrap();
    let pkg = Package::read(&p).unwrap();
    // No program on a system without a sandbox for them (#1703).
    if !crate::plugins::sandbox::HAS {
        let why = t!("plugins.untrusted", "name" => pkg.manifest.name);
        assert_eq!(pkg.load().err(), Some(why.clone()));
        assert!(pkg.asked(&PluginsConfig::default()).warnings.contains(&why));
        let _ = fs::remove_dir_all(&src);
        return;
    }
    match pkg.load() {
        Err(e) if cfg!(windows) => assert!(e.contains("foo"), "{e}"),
        Ok(Loaded::Program) if !cfg!(windows) => {}
        _ => panic!("loads as a program, refused on Windows without .exe"),
    }
    fs::write(p.join("plugin.toml"), manifest("foo.exe")).unwrap();
    let pkg = Package::read(&p).unwrap();
    assert!(matches!(pkg.load(), Ok(Loaded::Program)));
    let warning = if crate::plugins::registry::sandbox_ready() { t!("plugin.program_sandboxed") } else { t!("plugin.program_trust") };
    assert!(pkg.asked(&PluginsConfig::default()).warnings.contains(&warning));
    let dest = root();
    let at = install_in(&dest, &pkg, false).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(at.join("foo.exe")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(at.join("plugin.toml")).unwrap().permissions().mode() & 0o100, 0, "only the entry runs");
    }
    let _ = at;
    let _ = fs::remove_dir_all(&src);
    let _ = fs::remove_dir_all(&dest);
}
