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

/// A `.zip` of `entries` (name, bytes; a name ending in `/` a folder) in a folder of its own.
fn zip_of(entries: &[(&str, &[u8])]) -> PathBuf {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let p = root().join("pkg.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&p).unwrap());
    let o = SimpleFileOptions::default();
    for (n, b) in entries {
        if let Some(d) = n.strip_suffix('/') {
            w.add_directory(d, o).unwrap();
        } else {
            w.start_file(*n, o).unwrap();
            w.write_all(b).unwrap();
        }
    }
    w.finish().unwrap();
    p
}

/// Every occurrence of `from` in the file at `p` made `to` (the same length): a name in both
/// headers, or a field.
fn patch(p: &Path, from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    let mut b = fs::read(p).unwrap();
    let mut n = 0;
    let mut i = 0;
    while let Some(at) = b[i..].windows(from.len()).position(|w| w == from) {
        b[i + at..i + at + to.len()].copy_from_slice(to);
        i += at + to.len();
        n += 1;
    }
    assert!(n > 0);
    fs::write(p, b).unwrap();
}

#[test]
fn a_zip_package_reads_from_its_top_or_one_folder() {
    let t = toml("1.0.0");
    let top = Package::read(&zip_of(&[("plugin.toml", t.as_bytes()), ("foo.wasm", b"one"), ("README.md", b"hi")])).unwrap();
    assert_eq!((top.manifest.id.as_str(), top.entry.as_slice()), ("foo", &b"one"[..]));
    let folder = zip_of(&[("foo-1/", b""), ("foo-1/plugin.toml", t.as_bytes()), ("foo-1/foo.wasm", b"two")]);
    // The extension in any case.
    let upper = folder.with_file_name("PKG.ZIP");
    fs::rename(&folder, &upper).unwrap();
    let p = Package::read(&upper).unwrap();
    assert_eq!(p.entry, b"two");
    let root = root();
    let at = install_in(&root, &p, false).unwrap();
    assert_eq!(fs::read(at.join("foo.wasm")).unwrap(), b"two");
    assert_eq!(fs::read_dir(&at).unwrap().count(), 2, "only plugin.toml and its entry");
    // Two folders deep, or the entry not beside it: no package.
    for bad in [
        zip_of(&[("a/b/plugin.toml", t.as_bytes()), ("a/b/foo.wasm", b"x")]),
        zip_of(&[("a/plugin.toml", t.as_bytes()), ("foo.wasm", b"x")]),
        zip_of(&[("plugin.toml", t.as_bytes()), ("a/plugin.toml", t.as_bytes()), ("foo.wasm", b"x")]),
        zip_of(&[("foo.wasm", b"x")]),
    ] {
        assert!(Package::read(&bad).is_err(), "{}", bad.display());
    }
}

#[test]
fn a_hostile_zip_is_refused_before_anything_is_unpacked() {
    let t = toml("1.0.0");
    let ok = |extra: &str| zip_of(&[("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), (extra, b"y")]);
    // Names that are no safe path on some system: each refuses the whole package, though only
    // plugin.toml and its entry would be unpacked.
    for name in ["../evil", "a/../../evil", "/etc/evil", "a//b", "./a", "C:evil", "a\\..\\evil", "NUL.x", "con.txt", "lpt1/x", "aux/"] {
        let z = ok("placeholder-name");
        let padded = format!("{name:-<16}");
        patch(&z, format!("{:-<16}", "placeholder-name").as_bytes(), padded.as_bytes());
        let e = Package::read(&z).err().unwrap_or_else(|| panic!("{name} accepted"));
        assert!(e.contains(".zip") && e.contains(&padded), "{name}: {e}");
    }
    // A terminal escape or a direction override in a name: refused, and never shown raw.
    for name in ["\u{1b}[2Jx", "a\u{202e}txt.exe"] {
        let z = ok("placeholder-name");
        let padded = format!("{name}{}", "-".repeat(16 - name.len()));
        patch(&z, b"placeholder-name", padded.as_bytes());
        let e = Package::read(&z).err().unwrap();
        assert!(e.contains(".zip") && !e.contains('\u{1b}') && !e.contains('\u{202e}'), "{e:?}");
    }
    // The same name twice, also in another case (one file on a case-blind disk).
    for twin in [&b"plugin.toml"[..], b"PLUGIN.TOML"] {
        let z = zip_of(&[("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), ("plugin.tomx", b"y")]);
        patch(&z, b"plugin.tomx", twin);
        let e = Package::read(&z).err().unwrap();
        assert!(e.contains("twice"), "{e}");
    }
    // A name that is no UTF-8: the directory reader is unsure of it, so the package is refused.
    let z = zip_of(&[("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), ("plugin.tomx", b"y")]);
    patch(&z, b"plugin.tomx", b"plugin.to\xffx");
    assert!(Package::read(&z).is_err());
    // A link, a device and a pipe, by their Unix type bits; a file made a folder by its name.
    for mode in [0o120777u32, 0o020644, 0o010644] {
        use zip::write::SimpleFileOptions;
        let p = root().join("pkg.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&p).unwrap());
        for (n, b) in [("plugin.toml", t.as_bytes()), ("foo.wasm", b"x")] {
            w.start_file(n, SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, b).unwrap();
        }
        w.start_file("odd", SimpleFileOptions::default().unix_permissions(0o644)).unwrap();
        w.finish().unwrap();
        // The external attributes' high half is the mode: 0o100644 written, `mode` patched in.
        patch(&p, &(0o100644u32 << 16).to_le_bytes(), &(mode << 16).to_le_bytes());
        let e = Package::read(&p).err().unwrap();
        assert!(e.contains("link, a device or a pipe"), "{mode:o}: {e}");
    }
    let link = {
        let p = root().join("pkg.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&p).unwrap());
        for (n, b) in [("plugin.toml", t.as_bytes()), ("foo.wasm", b"x")] {
            w.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, b).unwrap();
        }
        w.add_symlink("x", "/etc/passwd", zip::write::SimpleFileOptions::default()).unwrap();
        w.finish().unwrap();
        p
    };
    assert!(Package::read(&link).is_err());
    // Locked.
    let locked = {
        let p = root().join("pkg.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&p).unwrap());
        w.start_file("plugin.toml", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut w, t.as_bytes()).unwrap();
        let o = zip::write::SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "pw");
        w.start_file("foo.wasm", o).unwrap();
        std::io::Write::write_all(&mut w, b"x").unwrap();
        w.finish().unwrap();
        p
    };
    assert!(Package::read(&locked).err().unwrap().contains("foo.wasm"));
    // Too many entries.
    let many: Vec<(String, &[u8])> = (0..=MAX_ENTRIES).map(|i| (format!("f{i}"), &b""[..])).collect();
    let many: Vec<(&str, &[u8])> = many.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    assert!(Package::read(&zip_of(&many)).is_err());
}

#[test]
fn a_zip_bomb_unpacks_no_more_than_the_caps() {
    let t = toml("1.0.0");
    let cap = Limits::default().wasm_bytes;
    // 9 MiB of zeros packs to a few KiB: its stated size refuses it before it is unpacked.
    let big = vec![0u8; cap + MIB_TEST];
    let z = zip_of(&[("plugin.toml", t.as_bytes()), ("foo.wasm", &big)]);
    assert!(fs::metadata(&z).unwrap().len() < 100_000);
    assert!(Package::read(&z).err().unwrap().contains("foo.wasm"));
    // The same with its stated sizes lowered to 1 byte: unpacking stops at the cap all the same
    // (or the zip crate refuses it on the sizes it states).
    let stated = (big.len() as u32).to_le_bytes();
    patch(&z, &stated, &1u32.to_le_bytes());
    assert!(Package::read(&z).is_err());
    // A file over the package's own cap is not read at all.
    let huge = root().join("huge.zip");
    fs::File::create(&huge).unwrap().set_len(MAX_ZIP as u64 + 1).unwrap();
    assert!(Package::read(&huge).is_err());
}

const MIB_TEST: usize = 1024 * 1024;
