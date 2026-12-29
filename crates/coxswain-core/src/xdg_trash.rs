//! A trash of our own for Termux, where the `trash` crate does not build, and illumos, where it
//! cannot tell the mount points: the freedesktop.org
//! layout in `$XDG_DATA_HOME/Trash` (`~/.local/share/Trash`), `files/<name>` with its
//! `info/<name>.trashinfo`. One on another filesystem (the phone's storage under `~/storage`,
//! another ZFS dataset than the home folder's on illumos) is refused, and the caller asks to
//! delete it for good. On the other freedesktop.org systems (the BSDs, Linux) it is the put into
//! every bin (`put_in_bin`), which moves a file from another disk into the home bin file by
//! file (#997).

#![cfg_attr(
    not(any(target_os = "android", target_os = "illumos", target_os = "solaris")),
    allow(dead_code)
)]

use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// `$XDG_DATA_HOME/Trash`, else `~/.local/share/Trash`.
pub fn dir() -> Option<PathBuf> {
    crate::dirs::data_dir().map(|d| d.join("Trash"))
}

/// The bin `trash` with its `files` and `info`, those made for this user alone (as GLib does):
/// they hold the places the files came from.
pub fn make(trash: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(up) = trash.parent() {
        fs::create_dir_all(up)?;
    }
    use std::os::unix::fs::PermissionsExt;
    let mut b = fs::DirBuilder::new();
    b.recursive(true).mode(0o700);
    b.create(trash.join("files"))?;
    b.create(trash.join("info"))?;
    // One made readable by others before (Coxswain's own before 2.38): closed.
    for d in [trash.to_path_buf(), trash.join("files"), trash.join("info")] {
        if fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o077 != 0) {
            let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

/// Whether `path` is on the trash's filesystem, so it can be renamed in.
pub fn takes(path: &Path) -> bool {
    dir().is_some_and(|t| same_fs(&t, path))
}

/// Move `path` into the trash; the name it has there. `ready` as in `put_in_bin_when`.
pub fn put(path: &Path, ready: &dyn Fn() -> io::Result<()>) -> io::Result<String> {
    let trash = dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))?;
    put_at(&trash, None, path, same_fs, ready)
}

/// Move `path` into the bin `bin` (the home bin, or a disk's `.Trash-<uid>`), from any disk:
/// renamed, else moved across file by file (`crate::fs::bin_move`); the name it has there. A
/// disk's bin names it relative to the disk's top, as the spec asks.
/// A disk's bin takes only what a restore can put back: every folder on the way from the top
/// passes the restore's walk (`fd::way_back`), else it stays where it is, refused with why.
pub fn put_in_bin(bin: &Path, path: &Path) -> io::Result<String> {
    put_in_bin_when(bin, path, &|| Ok(()))
}

/// `put_in_bin`; `ready` is asked right before the move, and its error leaves `path` where it is.
pub fn put_in_bin_when(bin: &Path, path: &Path, ready: &dyn Fn() -> io::Result<()>) -> io::Result<String> {
    let b = crate::bin::fd::Bin::at(bin.to_path_buf());
    let top = (Some(bin) != dir().as_deref()).then_some(b.top.clone()).flatten();
    if top.is_some() {
        // A folder on the way this user may pass but not read (`0711` on the BSDs, whose walk
        // opens to read) is a refusal too, never the fall-back to the home bin that a bin this
        // user may not write takes (`fs::trash_named`).
        crate::bin::fd::way_back(&b, &std::path::absolute(path)?).map_err(|e| match e.kind() {
            io::ErrorKind::PermissionDenied => io::Error::new(io::ErrorKind::InvalidInput, e.to_string()),
            _ => e,
        })?;
    }
    put_at(bin, top.as_deref(), path, |_, _| true, ready)
}

/// The same device as `path` itself (a link is where it sits) and the trash, or the nearest
/// folder of it that exists.
fn same_fs(trash: &Path, path: &Path) -> bool {
    let dev = |m: fs::Metadata| m.dev();
    let t = trash
        .ancestors()
        .find_map(|a| fs::metadata(a).ok())
        .map(dev);
    t.is_some() && t == fs::symlink_metadata(path).ok().map(dev)
}

/// `put_at` into a home bin.
#[cfg(test)]
fn put_in(trash: &Path, path: &Path, same: fn(&Path, &Path) -> bool) -> io::Result<String> {
    put_at(trash, None, path, same, &|| Ok(()))
}

/// Move `path` into `trash` and give its name there; `same` says whether a rename can reach it.
/// `top`: the disk's top folder, which `Path=` is written relative to. `ready`: asked right
/// before the move.
fn put_at(trash: &Path, top: Option<&Path>, path: &Path, same: fn(&Path, &Path) -> bool, ready: &dyn Fn() -> io::Result<()>) -> io::Result<String> {
    let path = std::path::absolute(path)?;
    // A folder that holds the bin: moved across, it would walk into its own copy. Or that holds
    // the folder its `info` is a link to: gone into the bin, it would take every info file along.
    // By where both really are, whatever links either was named through; a file holds neither.
    if !fs::symlink_metadata(&path)?.is_file() && holds_bin(&path, &std::path::absolute(trash)?) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::t!("bin.holds_bin", "folder" => path.display())));
    }
    if !same(trash, &path) {
        return Err(io::Error::new(
            io::ErrorKind::CrossesDevices,
            crate::t!("undo.no_trash"),
        ));
    }
    let (files, info) = (trash.join("files"), trash.join("info"));
    make(trash)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no name"))?
        .to_string_lossy()
        .into_owned();
    let body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(top.and_then(|t| path.strip_prefix(t).ok()).unwrap_or(&path)),
        crate::clock::now_local("%Y-%m-%dT%H:%M:%S")
    );
    // The info file is made first and exclusively: it claims the name. In one operation, the
    // names this bin was seen to hold for `name` are not tried again (`NEXT`).
    let first = next_try(trash, &name);
    for (k, n) in crate::fs::name_candidates(&name).enumerate().skip(first) {
        #[cfg(test)]
        TRIED.set(TRIED.get() + 1);
        if fs::symlink_metadata(files.join(&n)).is_ok() {
            continue;
        }
        let i = info.join(format!("{n}.trashinfo"));
        let mut f = match fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&i) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            r => r?,
        };
        tried_up_to(trash, &name, k + 1);
        let mut left = false;
        let moved = f
            .write_all(body.as_bytes())
            .and_then(|_| ready())
            .and_then(|_| crate::fs::bin_move(&path, &files.join(&n), &mut left));
        return match moved {
            Ok(()) => Ok(n),
            Err(e) => {
                // Kept while some of it is in the bin (a move across that could not all come
                // back): it lists what is there.
                if !left {
                    let _ = fs::remove_file(&i);
                }
                Err(e)
            }
        };
    }
    unreachable!("some name is free")
}

/// Whether `path` is the bin `trash`, its `info`, or a folder or link that either lies in or is
/// reached through.
fn holds_bin(path: &Path, trash: &Path) -> bool {
    let real = crate::fs::resolved_in(path, &mut std::collections::HashMap::new());
    crate::fs::on_one_of(&trash.join("info/x"), &[&real]).is_some()
}

thread_local! {
    /// Per bin and name, the first of its numbered names (`fs::name_candidates`) not yet seen
    /// taken in the operation under way (`machine::mounts_once`): putting the k-th `index.js`
    /// of one operation tries one name, not k. A name freed meanwhile is only passed over, for
    /// a later one that is free: which name an item gets never decides whether it is listed.
    static NEXT: std::cell::RefCell<std::collections::HashMap<(PathBuf, String), usize>> = std::cell::RefCell::default();
}

#[cfg(test)]
thread_local! {
    /// The names a put tried on this thread.
    pub(crate) static TRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn next_try(trash: &Path, name: &str) -> usize {
    if !crate::machine::in_mounts_once() {
        return 0;
    }
    NEXT.with_borrow(|n| n.get(&(trash.to_path_buf(), name.to_string())).copied().unwrap_or(0))
}

fn tried_up_to(trash: &Path, name: &str, next: usize) {
    if crate::machine::in_mounts_once() {
        NEXT.with_borrow_mut(|n| n.insert((trash.to_path_buf(), name.to_string()), next));
    }
}

/// The operation has ended (`machine::mounts_once`): what it learnt of the bins' names goes.
pub(crate) fn forget() {
    NEXT.with_borrow_mut(std::collections::HashMap::clear);
}

/// Put back what `put` moved in under `name` to `path`, where it was: moved back, never over
/// what is there now. The name, not the date, says which: two trashings of one path within a
/// second have the same date.
pub fn restore(name: &str, path: &Path) -> io::Result<()> {
    let trash = dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))?;
    restore_in(&trash, name, path)
}

fn restore_in(trash: &Path, name: &str, path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    let info = trash.join("info").join(format!("{name}.trashinfo"));
    let file = trash.join("files").join(name);
    let not_in = || io::Error::new(io::ErrorKind::NotFound, crate::t!("err.not_in_trash"));
    // Before the read: what is read is then this info file, or a newer one that fails below.
    let was = (crate::bin::fd::id(&file), crate::bin::fd::id(&info));
    // A plain file of the size an info file has, never a FIFO's wait (#1817).
    let body = crate::fs::read_small(&info, 64 << 10).map_err(|_| not_in())?;
    // Still the one this path put there, not another under a name freed and taken since.
    if !body
        .lines()
        .any(|l| l.strip_prefix("Path=") == Some(encode(&path).as_str()))
        || crate::bin::fd::id(&info) != was.1
    {
        return Err(not_in());
    }
    if fs::symlink_metadata(&path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            crate::t!("err.exists", "path" => path.display()),
        ));
    }
    crate::bin::fd::midway();
    // Still the item read: another program may have taken it away and a put another file
    // under its name since.
    if crate::bin::fd::id(&file) != was.0 {
        return Err(not_in());
    }
    // Never over a file made at `path` since the look above.
    let ours = crate::bin::fd::move_new(&file, &path, was.0)?;
    // Still the one read: another program may have taken it away and a put made a new one.
    if ours && crate::bin::fd::id(&info) == was.1 {
        let _ = fs::remove_file(info);
    }
    Ok(())
}

/// The path as the spec's URI escaping: unreserved characters and `/` stay, every other byte
/// is `%XX`.
fn encode(path: &Path) -> String {
    let mut s = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> crate::fs::Scratch {
        crate::fs::Scratch::named(&format!("trash-{name}"))
    }

    fn info(trash: &Path, n: &str) -> String {
        fs::read_to_string(trash.join("info").join(format!("{n}.trashinfo"))).unwrap()
    }

    /// One operation putting many files of one name tries each name once: the k-th
    /// `index.js` costs one try, not k (#1819). Every one is in the bin, each under its name.
    #[test]
    fn many_puts_of_one_name_in_one_operation_try_each_name_once() {
        let d = tmp("one-name");
        let trash = d.join("Trash");
        let n = 30;
        TRIED.set(0);
        crate::machine::mounts_once(|| {
            for k in 0..n {
                let f = d.join(format!("p{k}/index.js"));
                fs::create_dir_all(f.parent().unwrap()).unwrap();
                fs::write(&f, k.to_string()).unwrap();
                put_in(&trash, &f, same_fs).unwrap();
            }
        });
        assert_eq!(TRIED.get(), n, "one try each");
        assert_eq!(fs::read_dir(trash.join("info")).unwrap().count(), n);
        assert_eq!(fs::read_to_string(trash.join(format!("files/index ({n}).js"))).unwrap(), (n - 1).to_string());
        // The next operation looks afresh, from the name itself.
        fs::write(d.join("index.js"), "again").unwrap();
        TRIED.set(0);
        crate::machine::mounts_once(|| put_in(&trash, &d.join("index.js"), same_fs)).unwrap();
        assert_eq!(TRIED.get(), n + 1);
    }

    #[test]
    fn moves_in_with_info_and_a_free_name_on_a_clash() {
        let d = tmp("clash");
        let trash = d.join("Trash");
        for _ in 0..2 {
            fs::write(d.join("a b.txt"), "x").unwrap();
            put_in(&trash, &d.join("a b.txt"), same_fs).unwrap();
        }
        assert!(!d.join("a b.txt").exists());
        assert!(trash.join("files/a b.txt").exists() && trash.join("files/a b (2).txt").exists());
        let i = info(&trash, "a b (2).txt");
        assert!(
            i.starts_with(&format!(
                "[Trash Info]\nPath={}/a%20b.txt\nDeletionDate=",
                encode(&d)
            )),
            "{i}"
        );
        let date = i
            .lines()
            .nth(2)
            .unwrap()
            .strip_prefix("DeletionDate=")
            .unwrap();
        assert!(
            jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S", date).is_ok(),
            "{date}"
        );
        // A folder goes in whole.
        fs::create_dir_all(d.join("dir/sub")).unwrap();
        assert_eq!(put_in(&trash, &d.join("dir"), same_fs).unwrap(), "dir");
        assert!(trash.join("files/dir/sub").is_dir());
        // The folder that holds the bin (F8 on `~/.local/share`) stays, and is told why.
        let e = put_in(&trash, &d, same_fs).unwrap_err();
        assert_eq!(e.to_string(), crate::t!("bin.holds_bin", "folder" => d.display()));
    }

    /// A folder that holds the bin, or the folder its `info` is a link to, is refused whatever links
    /// it or the bin is named through, the bin there yet or not; one beside them, and a link to one
    /// that holds them, go.
    #[test]
    fn a_folder_that_holds_the_bin_is_refused_by_any_name() {
        use std::os::unix::fs::symlink;
        let d = tmp("holds-alias");
        let real = d.join("real");
        fs::create_dir_all(real.join("home/Trash/files")).unwrap();
        fs::create_dir_all(real.join("big/info")).unwrap();
        // Through a second link.
        symlink(real.join("big/info"), real.join("hop")).unwrap();
        symlink(real.join("hop"), real.join("home/Trash/info")).unwrap();
        symlink(&real, d.join("alias")).unwrap();
        for (bin, item) in [("alias", "alias"), ("alias", "real"), ("real", "alias"), ("real", "real")] {
            for holder in ["home", "big", "big/info", "hop"] {
                let e = put_in(&d.join(bin).join("home/Trash"), &d.join(item).join(holder), same_fs).unwrap_err();
                assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bin} {item} {holder}");
                assert!(real.join(holder).is_dir());
            }
            let e = put_in(&d.join(bin).join("home/none/Trash"), &d.join(item).join("home"), same_fs).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bin} {item}: no bin yet");
        }
        fs::create_dir(real.join("home/beside")).unwrap();
        symlink(real.join("big"), real.join("home/link")).unwrap();
        for goes in ["alias/home/beside", "alias/home/link"] {
            put_in(&real.join("home/Trash"), &d.join(goes), same_fs).unwrap();
        }
        assert!(real.join("big/info/link.trashinfo").exists());
    }

    #[test]
    fn restores_by_name_and_never_over_a_file() {
        let d = tmp("restore");
        let trash = d.join("Trash");
        let f = d.join("a b.txt");
        fs::write(&f, "old").unwrap();
        let old = put_in(&trash, &f, same_fs).unwrap();
        fs::write(&f, "new").unwrap();
        let new = put_in(&trash, &f, same_fs).unwrap();
        // Something is there again: left alone.
        fs::write(&f, "other").unwrap();
        assert_eq!(
            restore_in(&trash, &new, &f).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&f).unwrap(), "other");
        fs::remove_file(&f).unwrap();
        // Another path's item under that name is not this one's.
        assert_eq!(
            restore_in(&trash, &new, &d.join("else.txt"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        restore_in(&trash, &new, &f).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "new");
        assert_eq!(
            restore_in(&trash, &new, &f).unwrap_err().kind(),
            io::ErrorKind::NotFound,
            "gone from the trash"
        );
        fs::remove_file(&f).unwrap();
        restore_in(&trash, &old, &f).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "old");
        assert_eq!(fs::read_dir(trash.join("info")).unwrap().count(), 0);
    }

    /// A file saved at the place between restore's look and its move stays (#721), with hard
    /// links and without (Termux).
    #[test]
    fn restore_never_replaces_a_file_made_meanwhile() {
        use crate::bin::fd::{MIDWAY, NO_LINK};
        for no_link in [false, true] {
            let d = tmp(&format!("meanwhile-{no_link}"));
            let trash = d.join("Trash");
            let f = d.join("report.txt");
            fs::write(&f, "binned").unwrap();
            let n = put_in(&trash, &f, same_fs).unwrap();
            NO_LINK.set(no_link);
            let saved = f.clone();
            MIDWAY.set(Some(Box::new(move || fs::write(&saved, "saved").unwrap())));
            let r = restore_in(&trash, &n, &f);
            MIDWAY.set(None);
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(&f).unwrap(), "saved");
            assert_eq!(
                fs::read_to_string(trash.join("files").join(&n)).unwrap(),
                "binned"
            );
            fs::remove_file(&f).unwrap();
            restore_in(&trash, &n, &f).unwrap();
            NO_LINK.set(false);
            assert_eq!(fs::read_to_string(&f).unwrap(), "binned");
            assert!(!trash.join("files").join(&n).exists());
        }
    }

    /// From another disk the put moves file by file (#997): a link goes as a link, never
    /// followed; a failure half way brings back what went and leaves no info file; a pipe is
    /// refused with everything left where it was.
    #[test]
    fn a_put_from_another_disk_moves_file_by_file_or_not_at_all() {
        use crate::fs::{ACROSS, COPIES, FULL};
        let d = tmp("across");
        let (trash, dir) = (d.join("Trash"), d.join("dir"));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("sub/b.txt"), "b").unwrap();
        // A link to its own folder: followed, it would never end.
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        let whole = |dir: &Path| {
            assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "a");
            assert_eq!(fs::read_to_string(dir.join("sub/b.txt")).unwrap(), "b");
            assert_eq!(fs::read_link(dir.join("loop")).unwrap(), d.join("dir"));
        };
        let empty = |what: &str| fs::read_dir(trash.join(what)).unwrap().count() == 0;
        ACROSS.set(true);
        // The second file fails (a full disk): what went comes back.
        COPIES.set(0);
        FULL.set(1 << 2);
        let failed = put_in(&trash, &dir, |_, _| true);
        FULL.set(0);
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::StorageFull);
        whole(&dir);
        assert!(empty("files") && empty("info"), "nothing left in the bin");
        // A pipe is refused, and the rest stays too.
        let pipe = std::ffi::CString::new(dir.join("sub/pipe").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert_eq!(put_in(&trash, &dir, |_, _| true).unwrap_err().kind(), io::ErrorKind::Unsupported);
        whole(&dir);
        assert!(empty("files") && empty("info"));
        fs::remove_file(dir.join("sub/pipe")).unwrap();
        // Then it goes whole, listed by its info file.
        let n = put_in(&trash, &dir, |_, _| true).unwrap();
        ACROSS.set(false);
        assert!(fs::symlink_metadata(&dir).is_err());
        whole(&trash.join("files").join(&n));
        assert!(info(&trash, &n).contains(&format!("Path={}\n", encode(&dir))));
        // A folder that holds the bin is refused, never walked into its own copy.
        fs::create_dir(d.join("held")).unwrap();
        let inner = d.join("held/Trash");
        assert_eq!(put_in(&inner, &d.join("held"), |_, _| true).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(d.join("held").is_dir());
        // A disk's bin names it relative to the disk's top.
        fs::write(d.join("note.txt"), "n").unwrap();
        let n = put_at(&d.join(".Trash-1000"), Some(&d), &d.join("note.txt"), |_, _| true, &|| Ok(())).unwrap();
        assert!(info(&d.join(".Trash-1000"), &n).contains("Path=note.txt\n"));
    }

    #[test]
    fn encodes_what_a_uri_cannot_hold() {
        assert_eq!(
            encode(Path::new("/home/ø 100%/#a~b-c_d.e")),
            "/home/%C3%B8%20100%25/%23a~b-c_d.e"
        );
    }

    #[test]
    fn another_filesystem_is_refused_and_left_alone() {
        let d = tmp("device");
        let f = d.join("photo.jpg");
        fs::write(&f, "x").unwrap();
        let e = put_in(&d.join("Trash"), &f, |_, _| false).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::CrossesDevices);
        assert_eq!(e.to_string(), crate::t!("undo.no_trash"));
        assert!(f.exists() && !d.join("Trash").exists());
        assert!(same_fs(&d.join("Trash/not/yet"), &f));
    }
}
