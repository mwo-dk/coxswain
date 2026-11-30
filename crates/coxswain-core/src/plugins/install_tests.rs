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

fn toml(version: &str) -> String {
    format!(
        "[plugin]\nid = \"foo\"\nname = \"Foo\"\npublisher = \"Me\"\nversion = \"{version}\"\ncontract = \"0.1\"\nkind = \"wasm\"\nentry = \"foo.wasm\"\n\n[[reads]]\nid = \"foo\"\nname = \"Foo files\"\nextensions = [\"foo\"]\n"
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
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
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
    // A separate program, not installable yet.
    fs::write(
        p.join("plugin.toml"),
        toml("1.0.0")
            .replace("kind = \"wasm\"", "kind = \"program\"")
            .replace("foo.wasm", "foo")
            .replace("[[reads]]", "arch = [\"x86_64\"]\n\n[[reads]]"),
    )
    .unwrap();
    assert!(Package::read(&p).is_err());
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
