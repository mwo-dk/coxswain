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
    let at: Vec<usize> = (0..=b.len() - from.len()).filter(|&i| &b[i..i + from.len()] == from).collect();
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
    let top = Package::read(&d.zip("a.zip", &[("plugin.toml", t.as_bytes()), ("foo.wasm", b"one"), ("README.md", b"hi")])).unwrap();
    assert_eq!((top.manifest.id.as_str(), top.entry.as_slice()), ("foo", &b"one"[..]));
    // In one folder, the extension in capitals.
    let p = Package::read(&d.zip("B.ZIP", &[("foo-1/", b""), ("foo-1/plugin.toml", t.as_bytes()), ("foo-1/foo.wasm", b"two")])).unwrap();
    assert_eq!(p.entry, b"two");
    let root = Tmp::new();
    let at = install_in(&root.0, &p, false).unwrap();
    assert_eq!(fs::read(at.join("foo.wasm")).unwrap(), b"two");
    assert_eq!(fs::read_dir(&at).unwrap().count(), 2, "only plugin.toml and its entry");
    // Exactly the most entries, folders counted.
    let names: Vec<String> = (0..MAX_ENTRIES - 3).map(|i| format!("f{i}")).collect();
    let mut many: Vec<(&str, &[u8])> = vec![("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), ("docs/", b"")];
    many.extend(names.iter().map(|n| (n.as_str(), &b""[..])));
    assert_eq!(many.len(), MAX_ENTRIES);
    Package::read(&d.zip("full.zip", &many)).unwrap();
    // Two folders deep, the entry not beside it, two manifests, none: no package.
    for (name, bad) in [
        ("deep", vec![("a/b/plugin.toml", t.as_bytes()), ("a/b/foo.wasm", &b"x"[..])]),
        ("apart", vec![("a/plugin.toml", t.as_bytes()), ("foo.wasm", b"x")]),
        ("two", vec![("plugin.toml", t.as_bytes()), ("a/plugin.toml", t.as_bytes()), ("foo.wasm", b"x")]),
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
        "../evil_________", "a/../../evil____", "/etc/evil_______", "a//b____________", "./a_____________",
        "C:evil__________", "a\\..\\evil_______", "NUL.x___________", "con.txt_________", "lpt1/x__________",
        "aux/____________", "COM0.txt________", "conin$.x________", "____________a./b", "______________b ",
        "_____________x<y", "______________\u{e9}", "\u{1b}[2J____________", "a\u{202e}txt.exe_____",
    ] {
        assert_eq!(name.len(), 16, "{name:?}");
        let z = d.zip("n.zip", &[("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), ("placeholder-name", b"y")]);
        patch(&z, b"placeholder-name", name.as_bytes());
        let e = refusal(&z);
        assert!(e.contains("is no safe path") && !e.contains('\u{1b}') && !e.contains('\u{202e}'), "{name:?}: {e:?}");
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
    for (twin, at) in [(&b"plugin.toml"[..], "plugin.tomx"), (b"PLUGIN.TOML", "plugin.tomx")] {
        let z = d.zip("t.zip", &[("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), (at, b"y")]);
        patch(&z, at.as_bytes(), twin);
        assert!(refusal(&z).contains("twice"));
    }
    let z = d.zip("p.zip", &[("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), ("a", b"y"), ("a/b", b"z")]);
    assert!(refusal(&z).contains("twice"));
    // A link, a device and a pipe by their type bits; the bits count whichever system wrote it.
    for (mode, host) in [(0o120777u32, 3u8), (0o020644, 3), (0o010644, 3), (0o120777, 0)] {
        let z = d.zip_with("m.zip", |w| {
            two(w);
            w.start_file("odd", zip::write::SimpleFileOptions::default().unix_permissions(0o644)).unwrap();
        });
        // The last entry's external attributes, in the directory after every local header.
        patch_at(&z, &(0o100644u32 << 16).to_le_bytes(), &(mode << 16).to_le_bytes(), Some(-1));
        if host == 0 {
            // Its "made by" byte: the directory's last entry is `odd`'s.
            let b = fs::read(&z).unwrap();
            let at = (0..b.len() - 4).rev().find(|&i| &b[i..i + 4] == b"PK\x01\x02").unwrap();
            let mut b = b;
            b[at + 5] = host;
            fs::write(&z, b).unwrap();
        }
        let e = refusal(&z);
        assert!(e.contains("link, a device or a pipe"), "{mode:o} {host}: {e}");
    }
    let z = d.zip_with("l.zip", |w| {
        two(w);
        w.add_symlink("x", "/etc/passwd", zip::write::SimpleFileOptions::default()).unwrap();
    });
    assert!(refusal(&z).contains("link, a device or a pipe"));
    // A folder by its name with a file's type bits.
    let z = d.zip_with("f.zip", |w| {
        two(w);
        w.add_directory("dir", zip::write::SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
    });
    let b = fs::read(&z).unwrap();
    let mode = (0..b.len() - 4).rev().find(|&i| &b[i..i + 4] == b"PK\x01\x02").map(|at| u32::from_le_bytes(b[at + 38..at + 42].try_into().unwrap())).unwrap();
    assert_eq!(mode >> 16 & 0o170000, 0o040000, "the zip crate writes a folder's type");
    patch_at(&z, &mode.to_le_bytes(), &((mode & !(0o170000 << 16)) | (0o100000 << 16)).to_le_bytes(), Some(-1));
    assert!(refusal(&z).contains("a folder by its name"));
    // Locked.
    let z = d.zip_with("k.zip", |w| {
        add(w, "plugin.toml", t.as_bytes());
        let o = zip::write::SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "pw");
        w.start_file("foo.wasm", o).unwrap();
        std::io::Write::write_all(w, b"x").unwrap();
    });
    let e = refusal(&z);
    assert!(e.contains("locked with a password") && e.contains("foo.wasm"), "{e}");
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
    let plain = || d.zip("z.zip", &[("plugin.toml", t.as_bytes()), ("foo.wasm", b"x"), ("other", b"y")]);
    Package::read(&plain()).unwrap();
    // The local header names another file than the directory does.
    let z = plain();
    patch_at(&z, b"foo.wasm", b"evil.exe", Some(0));
    assert!(refusal(&z).contains("two headers"), "{}", refusal(&z));
    // The end record counts fewer entries than the directory holds: the third is not hidden.
    let z = plain();
    let b = fs::read(&z).unwrap();
    let end = (0..b.len() - 4).rev().find(|&i| &b[i..i + 4] == b"PK\x05\x06").unwrap();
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
        o.add_extra_data(0x6666, vec![0; 8].into_boxed_slice(), false).unwrap();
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
    let z = d.zip("b.zip", &[("plugin.toml", t.as_bytes()), ("foo.wasm", &big)]);
    assert!(fs::metadata(&z).unwrap().len() < 100_000);
    let e = refusal(&z);
    assert!(e.contains("foo.wasm") && e.contains("larger than"), "{e}");
    // Its stated size (in both headers) lowered to 1 byte: the zip crate unpacks no more than
    // that and its CRC no longer matches, so it is refused unread.
    patch(&z, &(big.len() as u32).to_le_bytes(), &1u32.to_le_bytes());
    let e = refusal(&z);
    assert!(e.contains("cannot be read as a zip"), "{e}");
    // A file over the package's own cap is not read at all.
    let huge = d.0.join("huge.zip");
    fs::File::create(&huge).unwrap().set_len(MAX_ZIP as u64 + 1).unwrap();
    assert!(refusal(&huge).contains("larger than"));
}
