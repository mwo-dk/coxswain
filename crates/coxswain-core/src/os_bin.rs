//! The system's own bin, where Coxswain keeps none of its own. On Windows, whether the Recycle
//! Bin has a place for an item, asked of the shell for the very path the put gives it.

#![cfg_attr(not(windows), allow(dead_code))]

use std::io;
use std::path::{Component, Path, PathBuf};

/// `path` with its folder resolved (subst and mapped drives, links), absolute, its own name
/// kept: the place the Recycle Bin is asked about. An error for an empty path, a root, one
/// ending in `..`, or a folder that cannot be resolved; `has_bin` then asks about `path` as given.
pub(crate) fn place(path: &Path) -> io::Result<PathBuf> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, format!("{}: {}", path.display(), crate::t!("undo.no_trash")));
    if matches!(path.components().next_back(), None | Some(Component::ParentDir)) {
        return Err(bad());
    }
    // Joined, never `std::path::absolute`: on Windows that drops a trailing dot or space, which
    // would name another file.
    let path = if path.is_relative() { std::env::current_dir()?.join(path) } else { path.to_path_buf() };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(bad());
    };
    Ok(parent.canonicalize()?.join(name))
}

const SEP: u16 = b'\\' as u16;

/// A Windows path as the shell reads it: `\\?\C:\…` as `C:\…`, `\\?\UNC\host\share\…` as
/// `\\host\share\…`; any other path as it is. In UTF-16, as Windows names are.
pub(crate) fn plain(p: &[u16]) -> Vec<u16> {
    let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    if let Some(rest) = p.strip_prefix(&w(r"\\?\UNC\")[..]) {
        return [&w(r"\\")[..], rest].concat();
    }
    match p.strip_prefix(&w(r"\\?\")[..]) {
        Some(rest) if rest.get(1) == Some(&(b':' as u16)) => rest.to_vec(),
        _ => p.to_vec(),
    }
}

/// The top of the volume a plain path is on: `C:\` or `\\host\share\`.
pub(crate) fn root(p: &[u16]) -> Option<Vec<u16>> {
    if p.len() >= 2 && p[1] == b':' as u16 {
        return Some([&p[..2], &[SEP]].concat());
    }
    let rest = p.strip_prefix(&[SEP, SEP][..])?;
    let host = rest.iter().position(|&c| c == SEP).filter(|&h| h > 0)?;
    let share = rest[host + 1..].iter().position(|&c| c == SEP).unwrap_or(rest.len() - host - 1);
    (share > 0).then(|| [&[SEP, SEP][..], &rest[..host + 1 + share], &[SEP]].concat())
}

/// What to ask the shell about `folder` (plain): the folder itself, as a folder redirected to a
/// share has a bin though the share has none, then its volume's top. A folder too long for the
/// shell's `MAX_PATH` is asked about by its top only.
pub(crate) fn probes(folder: &[u16]) -> Vec<Vec<u16>> {
    const MAX_PATH: usize = 260;
    let mut out = vec![];
    if folder.len() < MAX_PATH {
        out.push(folder.to_vec());
    }
    out.extend(root(folder).filter(|r| r != folder));
    out
}

#[cfg(windows)]
thread_local! {
    /// Each folder's answer, within one `machine::mounts_once` (one plan, one undo).
    static ASKED: std::cell::RefCell<std::collections::HashMap<Vec<u16>, Result<(), i32>>> = std::cell::RefCell::new(Default::default());
}

/// Forget the answers: the operation they were asked for is over.
#[cfg(windows)]
pub(crate) fn forget() {
    ASKED.with_borrow_mut(|a| a.clear());
}

/// Whether the Recycle Bin has a place for `path`: `Err` with the shell's HRESULT when neither
/// its folder (the one the put uses) nor its volume's top has a bin. Any probe that answers is
/// taken as a bin, so F8 never asks to delete for good where the bin works (#1591).
#[cfg(windows)]
pub(crate) fn has_bin(path: &Path) -> Result<(), i32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
    // The put's own path, else (gone, a drive not there) the path as given.
    let full = place(path).unwrap_or_else(|_| path.to_path_buf());
    let folder: Vec<u16> = full.parent().unwrap_or(&full).as_os_str().encode_wide().collect();
    let folder = plain(&folder);
    let ask = || {
        // E_FAIL when there is nothing to ask about.
        let mut last = 0x8000_4005_u32 as i32;
        for p in probes(&folder) {
            let wide: Vec<u16> = p.into_iter().chain(Some(0)).collect();
            let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
            // SAFETY: `wide` ends in a nul and `info` is the size it says.
            let hr = unsafe { SHQueryRecycleBinW(wide.as_ptr(), &mut info) };
            if hr >= 0 {
                return Ok(());
            }
            last = hr;
        }
        Err(last)
    };
    if !crate::machine::in_mounts_once() {
        return ask();
    }
    if let Some(r) = ASKED.with_borrow(|a| a.get(&folder).copied()) {
        return r;
    }
    let r = ask();
    ASKED.with_borrow_mut(|a| a.insert(folder, r));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    fn s(v: &[u16]) -> String {
        String::from_utf16(v).unwrap()
    }

    #[test]
    fn the_shell_is_asked_about_the_path_the_put_uses() {
        assert_eq!(s(&plain(&w(r"\\?\C:\Users\me\Documents"))), r"C:\Users\me\Documents");
        assert_eq!(s(&plain(&w(r"\\?\UNC\nas\photos\2026"))), r"\\nas\photos\2026");
        assert_eq!(s(&plain(&w(r"D:\x"))), r"D:\x");
        assert_eq!(s(&plain(&w(r"\\nas\photos"))), r"\\nas\photos");
        // A volume by its GUID has no drive letter to strip: as it is.
        let guid = r"\\?\Volume{1b3b1146-4076-11e1-84aa-806e6f6e6963}\x";
        assert_eq!(s(&plain(&w(guid))), guid);
    }

    #[test]
    fn the_volume_top_is_asked_when_the_folder_cannot_be() {
        assert_eq!(root(&w(r"C:\a\b")).map(|r| s(&r)).as_deref(), Some(r"C:\"));
        assert_eq!(root(&w(r"C:\")).map(|r| s(&r)).as_deref(), Some(r"C:\"));
        assert_eq!(root(&w(r"\\nas\photos\2026\x")).map(|r| s(&r)).as_deref(), Some(r"\\nas\photos\"));
        assert_eq!(root(&w(r"\\nas\photos")).map(|r| s(&r)).as_deref(), Some(r"\\nas\photos\"));
        assert_eq!(root(&w(r"\\nas")), None);
        assert_eq!(root(&w(r"\\\photos")), None);
        assert_eq!(root(&w("relative")), None);
        // The folder, then its top; a long folder by its top only; a top once.
        let p = probes(&w(r"C:\a"));
        assert_eq!(p.iter().map(|x| s(x)).collect::<Vec<_>>(), [r"C:\a", r"C:\"]);
        let long = format!(r"C:\{}", "d".repeat(300));
        assert_eq!(probes(&w(&long)).iter().map(|x| s(x)).collect::<Vec<_>>(), [r"C:\"]);
        assert_eq!(probes(&w(r"C:\")).len(), 1);
    }

    #[test]
    fn the_bin_is_given_the_item_asked_for() {
        for p in ["", "..", "a/..", "/"] {
            assert!(place(Path::new(p)).is_err(), "{p}");
        }
        let d = std::env::temp_dir();
        assert_eq!(place(&d.join("not-there")).unwrap(), d.canonicalize().unwrap().join("not-there"));
    }
}
