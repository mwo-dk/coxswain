//! Drag and drop in the desktop app: what a drag out hands to other applications, and what a
//! drop does by the keys held.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Most a drag unpacks by itself out of an archive or a git history; more is copied with F5.
pub const MAX_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_FILES: usize = 2000;
/// Most the drags of one run keep at once: past it, its earliest drags' copies go first.
pub const RUN_MOST: u64 = 1 << 30;

/// The last drag's paths, what they were copied out to, and when, so dragging the same again
/// soon takes it as it is.
type Last = (Vec<PathBuf>, Vec<PathBuf>, Instant);
static LAST: Mutex<Option<Last>> = Mutex::new(None);

/// Files on disk for a drag out to other applications: `paths` themselves where they are on
/// disk, and what is only inside an archive (a disk image, a mailbox …) or a git history copied
/// out into a fresh folder of this run's cache, as F5 would. The folders stay for a day, the app
/// closed or not (`done`). Too much, or a file locked with a password not given yet, is
/// refused: F5 copies those, and asks for the password.
pub fn out(paths: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let virt = |p: &PathBuf| fs::symlink_metadata(p).is_err();
    if !paths.iter().any(virt) {
        return Ok(paths.to_vec());
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((from, to, at)) = last.as_ref()
        && from == paths
        && at.elapsed() < Duration::from_secs(60)
        && to.iter().all(|p| p.exists())
    {
        return Ok(to.clone());
    }
    let (mut bytes, mut files) = (0, 0);
    let mut measured = std::collections::HashMap::new();
    for p in paths.iter().filter(|p| virt(p)) {
        let (b, n) = measure(p)?;
        measured.insert(p, b);
        bytes += b;
        files += n;
    }
    if bytes > MAX_BYTES || files > MAX_FILES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            crate::t!("drag.too_much"),
        ));
    }
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let run = crate::archive::run_folder("drag", false)?;
    room_for(&run, bytes, RUN_MOST);
    let dir = run.join(
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .to_string(),
    );
    crate::fs::private_dir(&dir)?;
    // CVS lists no sizes (measured as 0): what a history copy writes is counted against what
    // is left instead, and a drag that passes it is refused with nothing kept.
    let mut left = MAX_BYTES - bytes;
    let mut copy = |p: &PathBuf| -> io::Result<PathBuf> {
        if !virt(p) {
            return Ok(p.clone());
        }
        let Some(at) = crate::history::split(p) else {
            return crate::fs::copy_locked(p, &dir, None);
        };
        // Its measured bytes are in `bytes` already: only what is beyond them counts.
        let known = measured.get(p).copied().unwrap_or(0);
        let to = crate::history::copy_out_within(&at, &dir, left + known)?;
        let written = if to.is_dir() {
            crate::fs::dir_size(&to).0
        } else {
            fs::metadata(&to)?.len()
        };
        left = left.saturating_sub(written.saturating_sub(known));
        Ok(to)
    };
    let to = match paths.iter().map(&mut copy).collect::<io::Result<Vec<_>>>() {
        Ok(to) => to,
        Err(e) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    *last = Some((paths.to_vec(), to.clone(), Instant::now()));
    Ok(to)
}

/// This run's drag folders in `run` (named by their count) made to leave room for `bytes`
/// within `most`: the earliest drags' copies go first.
fn room_for(run: &Path, bytes: u64, most: u64) {
    let mut drags: Vec<(usize, u64, PathBuf)> = fs::read_dir(run)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_str()?.parse().ok()?;
            Some((n, crate::fs::dir_size(&e.path()).0, e.path()))
        })
        .collect();
    drags.sort();
    let mut total: u64 = drags.iter().map(|d| d.1).sum::<u64>() + bytes;
    for (_, size, path) in drags {
        if total <= most {
            break;
        }
        let _ = fs::remove_dir_all(&path);
        total = total.saturating_sub(size);
    }
}

/// What copying `p` (in a history or an archive) out takes: bytes and files.
fn measure(p: &Path) -> io::Result<(u64, usize)> {
    // Out of cloud storage a drag would fetch what it holds unseen: copied out instead.
    if crate::storage::inside(p) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, crate::t!("storage.no_drag")));
    }
    if let Some(at) = crate::history::split(p) {
        return crate::history::measure(&at);
    }
    let (archive, inner) = crate::archive::split(p)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, p.display().to_string()))?;
    let (bytes, files, locked) = crate::archive::measure(&archive, &inner)?;
    if locked {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            crate::t!("drag.locked"),
        ));
    }
    Ok((bytes, files))
}

/// How long the copies of a drag stay: the program they were dropped on may read them long
/// after the drop, after this app has closed too.
const KEPT: Duration = Duration::from_secs(24 * 3600);

/// When the app closes: the drag folders of any run a day old, never the ones still kept.
pub fn done() {
    if let Some(f) = crate::helper::folder() {
        crate::archive::sweep(&f.join("drag"), KEPT);
    }
}

/// What a drop does by the keys held at the drop: `Some(false)` copies, `Some(true)` moves, and
/// `None` asks. As other file managers have it: Ctrl copies and Shift moves (on macOS Option
/// copies and Command moves); both together ask.
pub fn by_keys(copy: bool, mv: bool) -> Option<bool> {
    match (copy, mv) {
        (true, false) => Some(false),
        (false, true) => Some(true),
        _ => None,
    }
}

/// Why nothing can be dropped into `dir` (the key of the message), if it is read-only: a git
/// history, a ZFS snapshot, a package's list of files, a disk image.
pub fn read_only(dir: &Path) -> Option<&'static str> {
    if crate::bin::inside(dir) {
        Some("bin.read_only")
    } else if crate::storage::inside(dir) {
        Some("storage.read_only")
    } else if crate::history::is_history(dir) {
        Some("history.read_only")
    } else if crate::zfs::is_read_only(dir) {
        Some("zfs.read_only")
    } else if dir.ancestors().any(|a| crate::bsd::split(a).is_some()) {
        Some("pkg.read_only")
    } else if crate::archive::split(dir).is_some_and(|(a, _)| crate::archive::read_only(&a)) {
        Some("disk_image.read_only")
    } else {
        None
    }
}

/// Whether `paths`, as the window system handed them over at a drop on the desktop app, are the
/// files dropped, else why not. It hands a name that is no text over with its odd bytes as
/// `U+FFFD`, which may be the name of another file: refused when a file beside it reads so.
pub fn sure(paths: &[PathBuf]) -> Result<(), String> {
    let changed = |p: &Path| {
        p.ancestors().filter_map(|a| Some((a.parent()?, a.file_name()?.to_str()?))).any(|(dir, name)| {
            name.contains('\u{FFFD}')
                && fs::read_dir(dir).map_or(true, |rd| rd.flatten().any(|e| {
                    let n = e.file_name();
                    n.to_str().is_none() && n.to_string_lossy() == name
                }))
        })
    };
    match paths.iter().find(|p| changed(p)) {
        Some(p) => Err(crate::images::odd(p)),
        None => Ok(()),
    }
}

/// The files a terminal typed in for a drop, or pasted: one or more absolute paths that exist,
/// each as the terminal writes it (`'quoted'`, `"quoted"`, with `\ ` before a space, or a
/// `file://` URI), apart by spaces or lines. Anything else is no drop.
pub fn dropped(text: &str) -> Option<Vec<PathBuf>> {
    let mut words = vec![];
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = text.trim().chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                started = true;
            }
            // Windows paths are made of backslashes.
            (None, '\\') if !cfg!(windows) => word.extend(chars.next()),
            (None, c) if c.is_whitespace() => {
                if started || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            }
            (None, c) => word.push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    let paths: Vec<PathBuf> = words
        .into_iter()
        .map(|w| match w.strip_prefix("file://") {
            Some(rest) => decoded_path(rest),
            None => PathBuf::from(w),
        })
        .collect();
    (!paths.is_empty()
        && paths
            .iter()
            .all(|p| p.is_absolute() && fs::symlink_metadata(p).is_ok()))
    .then_some(paths)
}

/// `%20` and the like as the bytes they stand for: a name that is not UTF-8 (a Latin-1
/// `caf%E9.txt`) stays the bytes it is, where the system's paths can hold them.
fn decoded_path(s: &str) -> PathBuf {
    let bytes = crate::fs::percent_decode(s.as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// The desktop app is handed a dropped `a\xffb` as `a\u{FFFD}b`: refused where that may be
    /// another file, in the name and in a folder on the way.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_drop_that_may_be_a_look_alike_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let d = scratch("drop-odd");
        let (odd, like) = (std::ffi::OsStr::from_bytes(b"a\xffb"), "a\u{FFFD}b");
        fs::write(d.join(like), "like").unwrap();
        fs::write(d.join("plain"), "").unwrap();
        assert_eq!(sure(&[d.join("plain"), d.join(like)]), Ok(()), "a file really called so");
        fs::write(d.join(odd), "odd").unwrap();
        let handed = PathBuf::from(d.join(odd).to_string_lossy().into_owned());
        assert_eq!(fs::read(&handed).unwrap(), b"like", "what a copy would take");
        assert!(sure(&[d.join("plain"), handed]).unwrap_err().contains(like));
        fs::create_dir(d.join("in")).unwrap();
        for n in [odd, std::ffi::OsStr::new(like)] {
            fs::create_dir_all(d.join("in").join(n)).unwrap();
            fs::write(d.join("in").join(n).join("f"), "").unwrap();
        }
        assert!(sure(&[d.join("in").join(like).join("f")]).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    /// A Latin-1 file name in a dropped link is kept as its bytes, not refused.
    #[cfg(unix)]
    #[test]
    fn a_latin1_name_in_a_dropped_link_stays_its_bytes() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(decoded_path("/a/caf%E9.txt").as_os_str().as_bytes(), b"/a/caf\xE9.txt");
    }

    /// Past what a run's drags may keep, the earliest go first and the latest stay.
    #[test]
    fn a_runs_drags_keep_at_most_their_room() {
        let d = scratch("drag-room");
        for n in [0, 1, 2, 10] {
            fs::create_dir(d.join(n.to_string())).unwrap();
            fs::write(d.join(format!("{n}/f")), vec![0u8; 100]).unwrap();
        }
        room_for(&d, 150, 400);
        assert!(
            !d.join("0").exists() && !d.join("1").exists(),
            "earliest first"
        );
        assert!(
            d.join("2/f").exists() && d.join("10/f").exists(),
            "10 is after 2"
        );
        room_for(&d, 0, 400);
        assert!(d.join("2/f").exists(), "within room: nothing goes");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn keys_pick_copy_or_move_and_both_ask() {
        assert_eq!(by_keys(true, false), Some(false));
        assert_eq!(by_keys(false, true), Some(true));
        assert_eq!(by_keys(true, true), None);
        assert_eq!(by_keys(false, false), None);
    }

    #[test]
    fn a_terminal_drop_is_read_in_each_way_terminals_write_it() {
        let d = scratch("drag-dropped");
        let a = d.join("a b.txt");
        let c = d.join("c");
        fs::write(&a, "a").unwrap();
        fs::write(&c, "c").unwrap();
        let (ad, cd) = (a.display().to_string(), c.display().to_string());
        let want = Some(vec![a.clone(), c.clone()]);
        assert_eq!(dropped(&format!("'{ad}' '{cd}' ")), want);
        assert_eq!(dropped(&format!("\"{ad}\"\n{cd}")), want);
        if !cfg!(windows) {
            assert_eq!(dropped(&format!("{} {cd}", ad.replace(' ', "\\ "))), want);
            assert_eq!(
                dropped(&format!("file://{} {cd}", ad.replace(' ', "%20"))),
                want
            );
        }
        assert_eq!(dropped("hello world"), None);
        assert_eq!(dropped(&format!("{cd} missing-file")), None);
        assert_eq!(dropped(&format!("'{cd}")), None);
        assert_eq!(dropped(""), None);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn files_on_disk_are_dragged_as_they_are() {
        let d = scratch("drag-on-disk");
        let f = d.join("a.txt");
        fs::write(&f, "a").unwrap();
        assert_eq!(out(std::slice::from_ref(&f)).unwrap(), vec![f]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_in_a_zip_is_copied_out_under_its_name() {
        let d = scratch("drag-zip");
        let src = d.join("b c#1 50%.txt");
        fs::write(&src, "inside").unwrap();
        let zip = d.join("x.zip");
        crate::archive::create(&zip, std::slice::from_ref(&src)).unwrap();
        let got = out(&[zip.join("b c#1 50%.txt")]).unwrap();
        assert_eq!(got[0].file_name().unwrap(), "b c#1 50%.txt");
        assert_eq!(fs::read_to_string(&got[0]).unwrap(), "inside");
        // The same drag again soon takes the same copy.
        assert_eq!(out(&[zip.join("b c#1 50%.txt")]).unwrap(), got);
        // The app closing leaves it for the program it was dropped on.
        done();
        assert_eq!(fs::read_to_string(&got[0]).unwrap(), "inside");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_drag_folders_older_than_kept_are_swept() {
        let d = scratch("drag-sweep");
        fs::create_dir_all(d.join("123").join("0")).unwrap();
        crate::archive::sweep(&d, KEPT);
        assert!(d.join("123").join("0").exists(), "a fresh one stays");
        std::thread::sleep(Duration::from_millis(30));
        crate::archive::sweep(&d, Duration::from_millis(10));
        assert!(!d.join("123").exists(), "an old one goes");
        let _ = fs::remove_dir_all(&d);
    }
}
