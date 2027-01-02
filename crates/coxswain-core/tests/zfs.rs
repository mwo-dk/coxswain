//! ZFS from end to end, on a pool of its own in a file: a dataset, two snapshots, the list of
//! snapshots, a file as a snapshot has it, its diff against now, a copy restored out of it, and
//! the refusals to write there; moves and copies that want one name at once; a tree with NFSv4 ACLs
//! moved to another dataset. Needs root and ZFS, so it runs only when COXSWAIN_ZFS_E2E=1
//! (the FreeBSD and illumos jobs in CI set it); otherwise it passes at once.

#![cfg(unix)]

use coxswain_core::{flags, fs as cfs, zfs};
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(cmd: &str, args: &[&str]) {
    let s = Command::new(cmd)
        .args(args)
        .status()
        .unwrap_or_else(|e| panic!("{cmd}: {e}"));
    assert!(s.success(), "{cmd} {args:?}: {s}");
}

/// The pool, destroyed again however the test ends.
struct Pool {
    name: String,
    file: PathBuf,
}

impl Drop for Pool {
    fn drop(&mut self) {
        let _ = Command::new("zpool")
            .args(["destroy", "-f", &self.name])
            .status();
        let _ = std::fs::remove_file(&self.file);
    }
}

#[test]
fn zfs_snapshots_end_to_end() {
    if std::env::var("COXSWAIN_ZFS_E2E").as_deref() != Ok("1") {
        return;
    }
    let id = std::process::id();
    let base = std::env::temp_dir().join(format!("coxswain-zfs-e2e-{id}"));
    std::fs::create_dir_all(&base).unwrap();
    let pool = Pool {
        name: format!("coxswain_e2e_{id}"),
        file: base.join("pool.img"),
    };
    if cfg!(any(target_os = "illumos", target_os = "solaris")) {
        run("mkfile", &["128m", pool.file.to_str().unwrap()]);
    } else {
        run("truncate", &["-s", "128M", pool.file.to_str().unwrap()]);
    }
    let root = base.join("mnt");
    run(
        "zpool",
        &[
            "create",
            "-m",
            root.to_str().unwrap(),
            &pool.name,
            pool.file.to_str().unwrap(),
        ],
    );
    let ds = format!("{}/home", pool.name);
    run(
        "zfs",
        &["create", "-o", "compression=lz4", "-o", "quota=64M", &ds],
    );
    let home = root.join("home");
    std::fs::create_dir(home.join("docs")).unwrap();
    std::fs::write(home.join("docs/note.md"), "one\ntwo\n").unwrap();
    run("zfs", &["snapshot", &format!("{ds}@first")]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(home.join("docs/note.md"), "one\nthree\n").unwrap();
    run("zfs", &["snapshot", &format!("{ds}@second")]);

    // The dataset of a folder, and its facts.
    let docs = home.join("docs");
    assert_eq!(zfs::dataset_of(&docs).map(|d| d.name), Some(ds.clone()));
    let f = zfs::facts(&docs).unwrap();
    assert_eq!((f.compression.as_str(), f.quota), ("lz4", 64 << 20));
    assert!(f.available > 0 && !f.compressratio.is_empty());

    // The list: newest first, each leading to the folder in that snapshot.
    let list = cfs::list(&zfs::path(&docs), true).unwrap();
    let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["..", "second", "first"]);
    assert_eq!(list[0].path, docs);
    let first = &list[2].path;
    assert_eq!(first, &home.join(".zfs/snapshot/first/docs"));
    assert!(list[2].referenced > 0);

    // Inside a snapshot: the file as it was, `..` at the top back to the list.
    let in_first = cfs::list(first, true).unwrap();
    assert!(in_first.iter().any(|e| e.name == "note.md"));
    let top = cfs::list(&home.join(".zfs/snapshot/first"), true).unwrap();
    assert_eq!(top[0].path, zfs::path(&home));
    let old = first.join("note.md");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "one\ntwo\n");
    let at = zfs::at(first).unwrap();
    assert_eq!(
        (at.dataset.as_str(), at.snapshot.as_deref()),
        (ds.as_str(), Some("first"))
    );

    // What changed since, and a copy restored.
    let d = zfs::diff(&old).unwrap();
    assert!(d.contains("-two") && d.contains("+three"), "{d}");
    let restore = base.join("restore");
    std::fs::create_dir(&restore).unwrap();
    let got = cfs::copy(&old, &restore).unwrap();
    assert_eq!(std::fs::read_to_string(got).unwrap(), "one\ntwo\n");

    // Read-only: nothing is made, moved or deleted there.
    for e in [
        cfs::mkdir(&first.join("new")),
        cfs::delete(&old),
        cfs::rename(&old, &restore).map(drop),
        cfs::copy(&restore, first).map(drop),
    ] {
        assert_eq!(e.unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    }
    assert!(zfs::is_read_only(&zfs::path(&docs)));

    moved_at_once(&home);
    acls_come_over(&root, &home);
    a_failed_copy_others_could_get_into_stays(&home);

    // File flags, where the system has them.
    if cfg!(any(target_os = "freebsd", target_os = "macos")) {
        let live = home.join("docs/note.md");
        // ZFS keeps nodump and hidden for users; uchg it does not keep.
        flags::set_user(&live, &["nodump", "hidden"]).unwrap();
        let f = flags::read(&live).unwrap();
        assert!(
            f.set.contains(&"nodump") && f.set.contains(&"hidden"),
            "{:?}",
            f.set
        );
        assert_eq!(
            flags::set_user(&live, &["uchg"]).unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
        flags::set_user(&live, &[]).unwrap();
        assert!(!flags::read(&live).unwrap().set.contains(&"nodump"));
    }
    drop(pool);
    let _ = std::fs::remove_dir_all(Path::new(&base));
}

/// A copy that fails takes its unfinished folder away again; not where the folder it is copied
/// into hands down an entry that lets someone else add to it: then it stays, and the error names it.
fn a_failed_copy_others_could_get_into_stays(home: &Path) {
    let from = home.join("odd");
    std::fs::create_dir_all(from.join("sub")).unwrap();
    // A pipe is not copied, so the copy fails once there is something in its folder: an empty one
    // always goes.
    run("mkfifo", &[from.join("sub/pipe").to_str().unwrap()]);
    for lets_in in [false, true] {
        let to = home.join(format!("into-{lets_in}"));
        std::fs::create_dir(&to).unwrap();
        let at = to.to_str().unwrap();
        if lets_in && cfg!(any(target_os = "illumos", target_os = "solaris")) {
            run("/usr/bin/chmod", &["A+user:nobody:add_subdirectory:file_inherit/dir_inherit:allow", at]);
        } else if lets_in {
            run("setfacl", &["-m", "user:nobody:add_subdirectory:file_inherit/dir_inherit:allow", at]);
        }
        let e = cfs::copy(&from, &to).unwrap_err().to_string();
        let left: Vec<_> = std::fs::read_dir(&to).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(left.len(), usize::from(lets_in), "{e}");
        assert!(left.iter().all(|p| e.contains(p.to_str().unwrap())), "{e}");
    }
}

/// A folder with an entry its files inherit, moved to another dataset, keeps its ACL and mode, and
/// so does the file in it; closed to writing too, which root moves without opening it (#1922).
fn acls_come_over(from: &Path, home: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let illumos = cfg!(target_os = "illumos");
    let state = |p: &Path| {
        let out = if illumos { Command::new("ls").arg("-dV").arg(p).output() } else { Command::new("getfacl").arg("-qn").arg(p).output() }.unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let entries = text.lines().skip(usize::from(illumos)).map(str::to_string).collect::<Vec<_>>();
        assert!(entries.iter().any(|e| e.contains("4242") && e.contains("deny")), "{text}");
        (std::fs::metadata(p).unwrap().permissions().mode(), entries)
    };
    for mode in [0o755, 0o555] {
        let (src, to) = (from.join(format!("team{mode:o}")), home.join(format!("team{mode:o}")));
        std::fs::create_dir(&src).unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(mode)).unwrap();
        let dir = src.to_str().unwrap();
        if illumos {
            run("chmod", &["A+user:4242:read_data:file_inherit/dir_inherit:deny", dir]);
        } else {
            run("setfacl", &["-a", "0", "u:4242:read_data:fd:deny", dir]);
        }
        std::fs::write(src.join("a.txt"), "a").unwrap();
        let before = [state(&src), state(&src.join("a.txt"))];
        cfs::rename(&src, &to).unwrap();
        assert!(!src.exists());
        assert_eq!([state(&to), state(&to.join("a.txt"))], before);
    }
}

/// Two moves, and two copies of a folder, to one free name at the same moment, over and over: all
/// end (ZFS's rename that replaces nothing once hung on an error), and on FreeBSD 15.1, which has
/// that rename, one wins each time and the other is refused, its source whole (#1526). That the
/// system's own rename refuses is `the_systems_no_replace_is_used`'s to prove: here the look before
/// it may have.
fn moved_at_once(home: &Path) {
    let kernel = Command::new("uname").arg("-K").output().unwrap().stdout;
    let kernel: u32 = String::from_utf8_lossy(&kernel).trim().parse().unwrap_or(0);
    let sure = cfg!(target_os = "freebsd") && kernel >= 1_501_000;
    let dir = home.join("race");
    let mut refused = 0;
    for n in 0..500 {
        std::fs::create_dir(&dir).unwrap();
        // A file, a folder, and a folder's copy, whose last rename is its passing name's.
        let (folder, copied) = (n % 3 > 0, n % 3 == 2);
        let from = ["a", "b"].map(|who| dir.join(who));
        for f in &from {
            let who = f.file_name().unwrap();
            if folder {
                std::fs::create_dir(f).unwrap();
                std::fs::write(f.join("who"), who.as_encoded_bytes()).unwrap();
            } else {
                std::fs::write(f, who.as_encoded_bytes()).unwrap();
            }
        }
        let to = dir.join("to");
        let start = std::sync::Barrier::new(2);
        let won = std::thread::scope(|s| {
            let go = from.each_ref().map(|f| {
                let (start, to) = (&start, &to);
                s.spawn(move || {
                    start.wait();
                    if copied { cfs::copy(f, to) } else { cfs::rename(f, to) }
                })
            });
            go.map(|t| t.join().unwrap())
        });
        // A folder moved or copied onto one that is there goes into it: no race was met.
        let into = won.iter().flatten().any(|at| *at != to);
        if sure && !into {
            assert_eq!(won.iter().filter(|r| r.is_ok()).count(), 1, "{won:?}");
            for (f, r) in from.iter().zip(&won) {
                let at = if r.is_ok() { &to } else { f };
                let at = if folder { at.join("who") } else { at.clone() };
                assert_eq!(std::fs::read(at).unwrap(), f.file_name().unwrap().as_encoded_bytes());
                refused += usize::from(r.is_err());
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(!sure || refused > 0, "none was refused");
}
