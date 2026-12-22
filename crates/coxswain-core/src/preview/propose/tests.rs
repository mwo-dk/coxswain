use super::*;
use std::path::PathBuf;

/// As `stage`, never stopped.
fn stage(seen: &Seen, p: &Proposal, fetch: impl FnMut(u64, &mut Vec<u8>) -> Result<(), Error>) -> Result<Staged, String> {
    super::stage(seen, p, &AtomicBool::new(false), fetch)
}

/// A folder for one test; `home`: on the disk of the build's `target` (another disk than the
/// temporary folder where it is a RAM disk), else in the temporary folder.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, home: bool) -> Dir {
        let base = if home { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp") } else { std::env::temp_dir() };
        let d = base.join(format!("coxswain-propose-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    /// The names in it, sorted.
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A session's `proposed` over `bytes`, in calls of at most `MAX_CHUNK`.
fn giving(bytes: &[u8]) -> impl FnMut(u64, &mut Vec<u8>) -> Result<(), Error> + '_ {
    move |at, out| {
        let from = (at as usize).min(bytes.len());
        out.extend_from_slice(&bytes[from..(from + MAX_CHUNK).min(bytes.len())]);
        Ok(())
    }
}

fn proposal(change: Change) -> Proposal {
    Proposal { summary: "a line".into(), change }
}

fn file(d: &Dir, name: &str, text: &[u8]) -> (PathBuf, Seen) {
    let p = d.0.join(name);
    std::fs::write(&p, text).unwrap();
    let seen = Seen::of(&Files::path(&p)).unwrap();
    (p, seen)
}

fn read(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap()
}

#[test]
fn the_four_changes_are_staged_aside_and_saved_whole() {
    let d = Dir::new("four", false);
    for (change, new, want) in [
        (Change::Append(4), &b" end"[..], &b"one two three end"[..]),
        (Change::Splice(4..7, 3), b"TWO", b"one TWO three"),
        (Change::Splice(0..0, 2), b">>", b">>one two three"),
        (Change::Whole(3), b"new", b"new"),
    ] {
        let (p, seen) = file(&d, "a.txt", b"one two three");
        let s = stage(&seen, &proposal(change), giving(new)).unwrap();
        // Nothing in the user's folder yet: the file as it would be is kept aside.
        assert_eq!(read(&p), b"one two three");
        assert_eq!(d.names(), ["a.txt"]);
        assert_eq!((s.old.as_path(), read(&s.new).as_slice()), (p.as_path(), want));
        let saved = s.save().unwrap();
        assert_eq!(read(&p), want);
        assert_eq!(d.names(), ["a.txt"], "no passing name left");
        assert_eq!(saved.record.kind(), Kind::Edit);
        // Undo puts the file back as it was.
        let u = saved.record.undo(|_| {});
        assert_eq!((u.done, u.refused.len()), (1, 0), "{:?}", u.refused);
        assert_eq!(read(&p), b"one two three");
    }
}

#[test]
fn a_new_file_takes_a_free_name_and_never_overwrites() {
    let d = Dir::new("new", false);
    let (p, seen) = file(&d, "game.pgn", b"1. e4 *");
    std::fs::write(d.0.join("line.pgn"), b"mine").unwrap();
    let s = stage(&seen, &proposal(Change::NewFile("line.pgn".into(), 5)), giving(b"1. d4")).unwrap();
    assert!(s.is_new() && read(&s.old).is_empty());
    // Taken again between staging and Save: still never written over.
    std::fs::write(d.0.join("line (2).pgn"), b"also mine").unwrap();
    let saved = s.save().unwrap();
    assert_eq!(saved.path, d.0.join("line (3).pgn"));
    assert_eq!(read(&saved.path), b"1. d4");
    assert_eq!((read(&d.0.join("line.pgn")), read(&d.0.join("line (2).pgn"))), (b"mine".to_vec(), b"also mine".to_vec()));
    assert_eq!(read(&p), b"1. e4 *");
    assert_eq!(d.names(), ["game.pgn", "line (2).pgn", "line (3).pgn", "line.pgn"]);
    assert_eq!(saved.record.kind(), Kind::New);
    // Changed since it was made: undo leaves it.
    std::fs::write(&saved.path, b"1. d4 d5").unwrap();
    let u = saved.record.undo(|_| {});
    assert_eq!(u.done, 0);
    assert!(saved.path.exists());
}

#[test]
fn names_with_folders_and_wrong_ranges_are_refused_before_anything_is_fetched() {
    let d = Dir::new("names", false);
    let (_, seen) = file(&d, "a.txt", b"abc");
    let never = |_: u64, _: &mut Vec<u8>| -> Result<(), Error> { panic!("fetched") };
    for name in ["", ".", "..", "../x", "a/b", "a\\b", "c:x", "a\u{1b}[2J", "x."] {
        assert!(stage(&seen, &proposal(Change::NewFile(name.into(), 1)), never).is_err(), "{name:?}");
    }
    assert!(stage(&seen, &proposal(Change::Splice(2..9, 1)), never).is_err());
    assert!(stage(&seen, &proposal(Change::Whole(most(3) + 1)), never).is_err());
    assert_eq!(d.names(), ["a.txt"]);
}

#[test]
fn a_session_giving_less_or_more_than_it_proposed_stages_nothing() {
    let d = Dir::new("short", false);
    let (p, seen) = file(&d, "a.txt", b"abc");
    assert!(stage(&seen, &proposal(Change::Whole(10)), giving(b"four")).is_err());
    let more = |_: u64, out: &mut Vec<u8>| -> Result<(), Error> {
        out.extend_from_slice(b"too many");
        Ok(())
    };
    assert!(stage(&seen, &proposal(Change::Whole(2)), more).is_err());
    // A byte a call: refused at once, never fetched to the end.
    let mut calls = 0;
    let dribble = |at: u64, out: &mut Vec<u8>| -> Result<(), Error> {
        calls += 1;
        out.push(b"wxyz"[at as usize]);
        Ok(())
    };
    assert!(stage(&seen, &proposal(Change::Whole(4)), dribble).is_err());
    assert_eq!(calls, 1);
    let failing = |_: u64, _: &mut Vec<u8>| -> Result<(), Error> { Err(Error::Failed("no".into())) };
    assert!(stage(&seen, &proposal(Change::Whole(2)), failing).is_err());
    assert_eq!((read(&p), d.names()), (b"abc".to_vec(), vec!["a.txt".to_string()]));
}

#[test]
fn a_file_changed_underneath_is_not_saved_over() {
    let d = Dir::new("changed", false);
    let (p, seen) = file(&d, "a.txt", b"abc");
    let s = stage(&seen, &proposal(Change::Whole(3)), giving(b"xyz")).unwrap();
    // Another program saves the file while the user reads the difference.
    std::fs::write(&p, b"abcd").unwrap();
    let e = s.save().unwrap_err();
    assert_eq!(e, t!("propose.changed"));
    assert_eq!((read(&p), d.names()), (b"abcd".to_vec(), vec!["a.txt".to_string()]));

    // Read once more by the session, then changed with the same size: its time tells.
    let (p, seen) = file(&d, "b.txt", b"abc");
    let s = stage(&seen, &proposal(Change::Whole(3)), giving(b"xyz")).unwrap();
    std::fs::write(&p, b"ABC").unwrap();
    let f = std::fs::File::options().write(true).open(&p).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    assert!(s.save().is_err());
    assert_eq!(read(&p), b"ABC");

    // Replaced by another file under its name.
    let (p, seen) = file(&d, "c.txt", b"abc");
    let s = stage(&seen, &proposal(Change::Whole(3)), giving(b"xyz")).unwrap();
    std::fs::rename(&p, d.0.join("c.old")).unwrap();
    std::fs::write(&p, b"abc").unwrap();
    assert!(s.save().is_err());
    assert_eq!(read(&p), b"abc");
}

/// Another program writes the file while Save or its Undo is at work, also just before the copy for
/// Undo is made (which then has the new content, not the one the change was made from).
#[test]
fn a_write_made_during_save_or_its_undo_is_not_lost() {
    let d = Dir::new("lost-write", false);
    let theirs = |step: &'static str, p: &Path, text: &'static str| {
        let p = p.to_path_buf();
        pinned::MEANWHILE.set(Some((step, Box::new(move || pinned::written_in_place(&p, text)))));
    };
    for step in ["kept", "rename"] {
        for text in ["ABC", "theirs, longer"] {
            let (p, seen) = file(&d, "a.txt", b"abc");
            let s = stage(&seen, &proposal(Change::Whole(3)), giving(b"xyz")).unwrap();
            let kept = s.dir.clone();
            theirs(step, &p, text);
            assert_eq!(s.save().unwrap_err(), t!("propose.changed"), "{step}");
            assert_eq!((read(&p), d.names()), (text.into(), vec!["a.txt".to_string()]), "{step}");
            assert!(!kept.exists());
        }
    }
    let (p, seen) = file(&d, "a.txt", b"abc");
    let saved = stage(&seen, &proposal(Change::Whole(3)), giving(b"xyz")).unwrap().save().unwrap();
    theirs("rename", &p, "XYZ");
    let u = saved.record.undo(|_| {});
    assert_eq!((u.done, u.refused.len()), (0, 1), "{:?}", u.refused);
    assert_eq!((read(&p), d.names()), (b"XYZ".to_vec(), vec!["a.txt".to_string()]));
}

/// Esc while Save is at work: up to the last rename the file is as it was and nothing is left beside
/// it or kept aside, for a change and for a new file; after it the change is saved, and undone as any.
#[test]
fn a_save_stopped_before_the_rename_leaves_everything_as_it_was_and_after_it_is_done() {
    let d = Dir::new("save-stop", false);
    let stop_at = |step: &'static str| {
        let stop = std::sync::Arc::new(AtomicBool::new(step == "start"));
        let s = stop.clone();
        pinned::MEANWHILE.set(Some((step, Box::new(move || s.store(true, Ordering::Relaxed)))));
        stop
    };
    for (change, steps) in [(Change::Append(4), &["start", "kept", "rename"][..]), (Change::NewFile("b.txt".into(), 4), &["start", "put"])] {
        for step in steps {
            let (p, seen) = file(&d, "a.txt", b"one");
            let s = stage(&seen, &proposal(change.clone()), giving(b"more")).unwrap();
            let kept = s.dir.clone();
            let e = s.save_to(&place::Place::Beside, &stop_at(step)).unwrap_err();
            assert_eq!(e, t!("propose.discarded"), "{step}");
            assert_eq!((read(&p), d.names()), (b"one".to_vec(), vec!["a.txt".to_string()]), "{step}");
            assert!(!kept.exists(), "{step}");
        }
    }
    let (p, seen) = file(&d, "a.txt", b"one");
    let s = stage(&seen, &proposal(Change::Append(4)), giving(b"more")).unwrap();
    let stop = stop_at("renamed");
    let saved = s.save_to(&place::Place::Beside, &stop).unwrap();
    assert!(stop.load(Ordering::Relaxed) && read(&p) == b"onemore");
    assert_eq!(saved.record.undo(|_| {}).done, 1);
    assert_eq!((read(&p), d.names()), (b"one".to_vec(), vec!["a.txt".to_string()]));
    pinned::MEANWHILE.set(None);
}

/// Left (Esc) at any point: before the copy of file 0 starts, while the bytes come, and once they
/// all have: nothing is staged, and the folder of its copies goes.
#[test]
fn a_staging_left_part_way_leaves_nothing_behind() {
    let d = Dir::new("left", false);
    // A size no other test's copy has, to know this one's by.
    let text = vec![b'l'; 70_001];
    let (p, seen) = file(&d, "a.txt", &text);
    let left = || {
        let held = |e: std::fs::DirEntry| std::fs::metadata(e.path().join("new")).is_ok_and(|m| m.len() >= 70_001 && m.len() < 70_100);
        std::fs::read_dir(kept_folder().unwrap()).unwrap().flatten().any(held)
    };
    let change = proposal(Change::Splice(70_001..70_001, 3));
    for already in [true, false] {
        let stop = AtomicBool::new(already);
        let r = super::stage(&seen, &change, &stop, |_, out| {
            assert!(!already, "nothing is fetched once it is left");
            out.extend_from_slice(b"new");
            stop.store(true, Ordering::Relaxed);
            Ok(())
        });
        assert_eq!(r.unwrap_err(), Error::Stopped.to_string());
        assert!(!left());
    }
    let s = stage(&seen, &change, giving(b"new")).unwrap();
    assert!(left(), "what it looks for is what a staging makes");
    drop(s);
    assert!(!left());
    assert_eq!((read(&p), d.names()), (text, vec!["a.txt".to_string()]));
}

#[test]
fn a_stop_between_steps_leaves_the_file_whole_and_nothing_beside_it() {
    let d = Dir::new("crash", false);
    let (p, seen) = file(&d, "a.txt", b"one two three");
    // Stopped after staging (the app closed, the session dropped): nothing in the folder.
    let s = stage(&seen, &proposal(Change::Append(4)), giving(b" end")).unwrap();
    let kept = s.dir.clone();
    std::mem::forget(s);
    assert_eq!((read(&p), d.names()), (b"one two three".to_vec(), vec!["a.txt".to_string()]));
    let _ = std::fs::remove_dir_all(kept);

    // A failure part way through writing the file anew (the disk full, a crash's lost write):
    // the passing name goes, the file stays as it was, and so does Discard's copy.
    for full_after in [0, 5, 13] {
        let s = stage(&seen, &proposal(Change::Append(4)), giving(b" end")).unwrap();
        FULL_AFTER.set(13 + full_after);
        let r = s.save();
        FULL_AFTER.set(u64::MAX);
        assert!(r.is_err(), "{full_after}");
        assert_eq!((read(&p), d.names()), (b"one two three".to_vec(), vec!["a.txt".to_string()]), "{full_after}");
    }
    // Discard leaves no trace.
    let s = stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).unwrap();
    let kept = s.dir.clone();
    s.discard();
    assert!(!kept.exists());
    assert_eq!(read(&p), b"one two three");
    // Left without either (another proposal staged over it, the preview closed): the same.
    let s = stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).unwrap();
    let kept = s.dir.clone();
    drop(s);
    assert!(!kept.exists());
}

#[test]
fn a_full_disk_stages_nothing_and_writes_no_new_file() {
    let d = Dir::new("full", false);
    let (p, seen) = file(&d, "a.txt", b"abc");
    FULL_AFTER.set(2);
    let r = stage(&seen, &proposal(Change::Whole(4)), giving(b"wxyz"));
    FULL_AFTER.set(u64::MAX);
    assert!(r.is_err());
    let s = stage(&seen, &proposal(Change::NewFile("b.txt".into(), 4)), giving(b"wxyz")).unwrap();
    FULL_AFTER.set(2);
    let r = s.save();
    FULL_AFTER.set(u64::MAX);
    assert!(r.is_err());
    assert_eq!((read(&p), d.names()), (b"abc".to_vec(), vec!["a.txt".to_string()]));
}

#[cfg(unix)]
#[test]
fn permissions_are_kept_and_links_are_not_followed() {
    use std::os::unix::fs::PermissionsExt;
    let d = Dir::new("perms", false);
    let (p, _) = file(&d, "a.sh", b"echo 1");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o750)).unwrap();
    let seen = Seen::of(&Files::path(&p)).unwrap();
    stage(&seen, &proposal(Change::Whole(6)), giving(b"echo 2")).unwrap().save().unwrap();
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o7777, 0o750);
    assert_eq!(read(&p), b"echo 2");

    // A read-only file is refused before anything is fetched.
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o440)).unwrap();
    let seen = Seen::of(&Files::path(&p)).unwrap();
    assert!(stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).is_err());

    // File 0 a link to a file elsewhere: never written through.
    let out = Dir::new("perms-out", false);
    let target = out.0.join("theirs.txt");
    std::fs::write(&target, b"theirs").unwrap();
    let link = d.0.join("link.txt");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let seen = Seen::of(&Files::path(&link)).unwrap();
    assert!(stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).is_err());
    // Made a link after staging: refused at Save.
    let (q, seen) = file(&d, "q.txt", b"q");
    let s = stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).unwrap();
    std::fs::remove_file(&q).unwrap();
    std::os::unix::fs::symlink(&target, &q).unwrap();
    assert!(s.save().is_err());
    assert_eq!(read(&target), b"theirs");
}

#[test]
fn a_file_on_another_disk_than_the_kept_copy_is_saved_and_undone() {
    let d = Dir::new("disk", true);
    let (p, seen) = file(&d, "a.txt", b"before");
    let saved = stage(&seen, &proposal(Change::Splice(0..6, 5)), giving(b"after")).unwrap().save().unwrap();
    assert_eq!(read(&p), b"after");
    let s = stage(&Seen::of(&Files::path(&p)).unwrap(), &proposal(Change::NewFile("b.txt".into(), 1)), giving(b"b")).unwrap();
    let made = s.save().unwrap();
    assert_eq!(read(&made.path), b"b");
    assert_eq!(saved.record.undo(|_| {}).done, 1);
    assert_eq!(read(&p), b"before");
    assert_eq!(d.names(), ["a.txt", "b.txt"]);
}

#[test]
fn a_large_change_is_fetched_in_chunks_and_undone_whole() {
    let d = Dir::new("large", false);
    let old: Vec<u8> = (0..20u32 << 20).map(|i| (i % 251) as u8).collect();
    let (p, seen) = file(&d, "big.bin", &old);
    let new = vec![7u8; 3 * MAX_CHUNK + 5];
    let mut calls = 0;
    let mut g = giving(&new);
    let s = stage(&seen, &proposal(Change::Append(new.len() as u64)), |at, out| {
        calls += 1;
        g(at, out)
    })
    .unwrap();
    assert_eq!(calls, 4);
    let saved = s.save().unwrap();
    assert_eq!(std::fs::metadata(&p).unwrap().len(), (old.len() + new.len()) as u64);
    assert_eq!(saved.record.undo(|_| {}).done, 1);
    assert!(read(&p) == old);
}

#[test]
fn two_changes_saved_to_one_file_are_undone_one_after_the_other() {
    let d = Dir::new("twice", false);
    let (p, seen) = file(&d, "a.txt", b"one");
    let first = stage(&seen, &proposal(Change::Whole(3)), giving(b"two")).unwrap().save().unwrap();
    // The session goes on from the file as written.
    let seen = first.seen.clone().unwrap();
    let second = stage(&seen, &proposal(Change::Append(4)), giving(b"more")).unwrap().save().unwrap();
    assert_eq!(read(&p), b"twomore");
    assert_eq!(second.record.undo(|_| {}).done, 1);
    assert_eq!(read(&p), b"two");
    // Written anew by the first undo (another file now, on most file systems): still undone.
    assert_eq!(first.record.undo(|_| {}).done, 1);
    assert_eq!(read(&p), b"one");
}

/// A Save whose new file the system would not describe (#1608): the session goes on from it by
/// its content, the next Save works and both are undone; another file there is not taken.
#[test]
fn a_save_the_system_did_not_describe_is_still_the_sessions() {
    let d = Dir::new("untold", false);
    let (p, seen) = file(&d, "a.txt", b"one");
    pinned::UNTOLD.set(true);
    let first = stage(&seen, &proposal(Change::Whole(3)), giving(b"two")).unwrap().save().unwrap();
    assert!(!pinned::UNTOLD.get(), "the write asked");
    let seen = first.seen.clone().unwrap();
    let second = stage(&seen, &proposal(Change::Append(4)), giving(b"more")).unwrap().save().unwrap();
    assert_eq!(read(&p), b"twomore");
    assert_eq!(second.record.undo(|_| {}).done, 1);
    assert_eq!(first.record.undo(|_| {}).done, 1);
    assert_eq!(read(&p), b"one");
    // Written over in the instant after the rename, with as many bytes: not the session's. (On
    // Windows nothing can write it then: the new file is shared with no one until it is closed.)
    #[cfg(unix)]
    {
        let (p, seen) = file(&d, "b.txt", b"one");
        pinned::UNTOLD.set(true);
        let q = p.clone();
        pinned::MEANWHILE.set(Some(("renamed", Box::new(move || std::fs::write(&q, b"TWO").unwrap()))));
        let saved = stage(&seen, &proposal(Change::Whole(3)), giving(b"two")).unwrap().save().unwrap();
        assert!(!pinned::UNTOLD.get() && pinned::MEANWHILE.take().is_none());
        assert_eq!(stage(&saved.seen.unwrap(), &proposal(Change::Whole(1)), giving(b"x")).err(), Some(t!("propose.gone").to_string()));
        assert_eq!(read(&p), b"TWO");
        // Grown since: not read past what Save wrote.
        let (p, seen) = file(&d, "c.txt", b"one");
        pinned::UNTOLD.set(true);
        let q = p.clone();
        pinned::MEANWHILE.set(Some(("renamed", Box::new(move || std::fs::write(&q, b"two and more").unwrap()))));
        let saved = stage(&seen, &proposal(Change::Whole(3)), giving(b"two")).unwrap().save().unwrap();
        assert!(saved.seen.unwrap().stat.is_none());
        assert_eq!(read(&p), b"two and more");
    }
}

/// FreeBSD's UFS moves a saved file's ctime by itself a little later: the next change is still
/// staged and saved, and both undone. A file made read-only since, or written with the same
/// size, is refused at either step; one Save wrote also when its times were put back.
#[cfg(unix)]
#[test]
fn a_ctime_moved_by_itself_after_save_stops_neither_the_next_change_nor_undo() {
    use crate::replace::tests::ctime_moves;
    use std::os::unix::fs::PermissionsExt;
    let d = Dir::new("ctime", false);
    let (p, seen) = file(&d, "a.txt", b"one");
    let first = stage(&seen, &proposal(Change::Whole(3)), giving(b"two")).unwrap().save().unwrap();
    ctime_moves(&p);
    let append = |seen: &Seen| stage(seen, &proposal(Change::Append(4)), giving(b"more"));
    let s = append(first.seen.as_ref().unwrap()).unwrap();
    ctime_moves(&p);
    let second = s.save().unwrap();
    assert_eq!(read(&p), b"twomore");
    ctime_moves(&p);
    assert_eq!(second.record.undo(|_| {}).done, 1);
    ctime_moves(&p);
    assert_eq!(first.record.undo(|_| {}).done, 1);
    assert_eq!(read(&p), b"one");

    let seen = Seen::of(&Files::path(&p)).unwrap();
    let s = append(&seen).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o400)).unwrap();
    assert!(s.save().is_err());
    assert!(append(&seen).is_err());
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    let seen = Seen::of(&Files::path(&p)).unwrap();
    ctime_moves(&p);
    // A file Save did not write: only FreeBSD's UFS moves a ctime by itself.
    let staged = append(&seen);
    assert_eq!(staged.is_ok(), cfg!(target_os = "freebsd") && crate::zfs::dataset_of(&p).is_none());
    if let Ok(s) = staged {
        s.discard();
    }
    let written = stage(&seen, &proposal(Change::Whole(3)), giving(b"two")).unwrap().save().unwrap().seen.unwrap();
    let modified = std::fs::metadata(&p).unwrap().modified().unwrap();
    std::fs::write(&p, b"2wo").unwrap();
    std::fs::File::options().write(true).open(&p).unwrap().set_modified(modified).unwrap();
    ctime_moves(&p);
    assert!(append(&written).is_err());
    let seen = Seen::of(&Files::path(&p)).unwrap();
    let s = append(&seen).unwrap();
    std::fs::write(&p, b"1ne").unwrap();
    // Its time of last write another, however coarse the clock.
    std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    assert!(s.save().is_err());
    assert!(append(&seen).is_err());
    assert_eq!(read(&p), b"1ne");
}

#[test]
fn a_file_written_over_right_after_save_is_not_taken_as_the_sessions() {
    let d = Dir::new("after", false);
    let (p, seen) = file(&d, "a.txt", b"one");
    let saved = stage(&seen, &proposal(Change::Whole(3)), giving(b"two")).unwrap().save().unwrap();
    let seen = saved.seen.unwrap();
    std::fs::write(&p, b"someone else's, longer").unwrap();
    let s = stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).unwrap();
    assert!(s.save().is_err());
    assert_eq!(read(&p), b"someone else's, longer");
}

#[test]
fn the_copy_is_kept_on_disk_in_a_folder_of_its_own_and_an_ended_runs_is_swept() {
    let d = Dir::new("kept", false);
    let (_, seen) = file(&d, "a.txt", b"abc");
    let s = stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).unwrap();
    let base = kept_folder().unwrap();
    assert!(s.new.starts_with(&base));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&base).unwrap().permissions().mode() & 0o777, 0o700);
    }
    s.discard();
    // One a crashed run left (no lock held, old): gone on the next proposal. Unix only here:
    // Windows sweeps by its run's registration (`spill::in_use`), as for Find and replace.
    #[cfg(unix)]
    {
        let left = base.join("coxswain-replace-1_deadbeef-0000000000000000");
        std::fs::create_dir(&left).unwrap();
        std::fs::write(left.join("new"), b"x").unwrap();
        std::fs::File::open(&left).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
        stage(&seen, &proposal(Change::Whole(1)), giving(b"x")).unwrap().discard();
        // Another test's sweep may be the one removing it, and still at it.
        let start = std::time::Instant::now();
        while left.exists() {
            assert!(start.elapsed() < crate::test_limit(std::time::Duration::from_secs(10)), "never swept");
            std::thread::yield_now();
        }
    }
}

#[test]
fn a_new_file_from_a_file_inside_an_archive_goes_where_the_user_says_and_the_archive_is_never_changed_in_place() {
    let d = Dir::new("archived", false);
    std::fs::create_dir(d.0.join("other")).unwrap();
    let games = d.0.join("games.pgn");
    std::fs::write(&games, "1. e4 *\n").unwrap();
    let zip = d.0.join("games.zip");
    crate::archive::create(&zip, std::slice::from_ref(&games)).unwrap();
    std::fs::remove_file(&games).unwrap();
    let seen = Seen::of(&Files::path(zip.join("games.pgn"))).unwrap();
    assert!(seen.archived().is_some_and(|a| a.writable));
    let never = |_: u64, _: &mut Vec<u8>| -> Result<(), Error> { panic!("fetched") };
    assert_eq!(stage(&seen, &proposal(Change::Whole(1)), never).unwrap_err(), t!("propose.in_archive"));
    let line = |seen: &Seen| stage(seen, &proposal(Change::NewFile("line.pgn".into(), 8)), giving(b"1. d4 *\n")).unwrap();
    let beside = line(&seen).save().unwrap();
    assert_eq!(beside.path, d.0.join("line.pgn"));
    assert_eq!(beside.record.kind(), Kind::New);
    let folder = line(&seen).save_to(&place::Place::Folder(d.0.join("other")), &Default::default()).unwrap();
    assert_eq!(read(&folder.path), b"1. d4 *\n");
    assert!(line(&seen).save_to(&place::Place::Folder("relative".into()), &Default::default()).is_err());
    let inside = line(&seen).save_to(&place::Place::Inside, &Default::default()).unwrap();
    assert!(inside.record.is_empty(), "an archive's change has no Undo here");
    // A taken name inside gets the same next name as beside: `name (2).ext`.
    let again = line(&seen).save_to(&place::Place::Inside, &Default::default()).unwrap();
    assert!(again.said.contains("line (2).pgn"), "{}", again.said);
    assert_eq!(line(&seen).save().unwrap().path, d.0.join("line (2).pgn"));
    // Esc at each of its looks: the archive as it was, nothing beside it, until one comes too late.
    let (was, names) = (read(&zip), d.names());
    for at in 1.. {
        crate::stop::TRIP.set(at);
        let r = line(&seen).save_to(&place::Place::Inside, &Default::default());
        let pressed = crate::stop::TRIP.replace(0) == 0;
        if !pressed {
            assert!(r.is_ok() && at > 2, "{at}: {r:?}");
            break;
        }
        assert_eq!(r.unwrap_err(), t!("propose.discarded"), "{at}");
        assert!(read(&zip) == was && d.names() == names, "{at}");
    }
    assert_eq!(crate::archive::head(&zip.join("line.pgn"), 100).unwrap().0, b"1. d4 *\n");
    assert_eq!(crate::archive::head(&zip.join("games.pgn"), 100).unwrap().0, b"1. e4 *\n");
}
