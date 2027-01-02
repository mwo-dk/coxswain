//! The system's own bin, where Coxswain keeps none of its own: the Recycle Bin on Windows,
//! through the shell, and the Trash on macOS, through Finder (so Finder's *Put Back* works).
//! Nothing here deletes for good except `purge`, which deletes what is already in the bin. On
//! Windows the question whether the bin has a place for an item and the put both start from
//! `place` and `plain`, so they ask about the same path.

#![cfg_attr(not(windows), allow(dead_code))]

use std::io;
use std::path::{Component, Path, PathBuf};

/// `path` with its folder resolved (subst and mapped drives, links), absolute, its own name
/// kept: the place the bin is given (`put`) and the Recycle Bin is asked about (`has_bin`). An
/// error for an empty path, a root, one ending in `..`, or a folder that cannot be resolved:
/// `put` refuses it, and `has_bin` asks about `path` as given.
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

/// Move `path` to the Trash with Finder, as the Trash's *Put Back* needs (macOS asks once
/// whether Coxswain may tell Finder what to do).
#[cfg(target_os = "macos")]
pub fn put(path: &Path) -> io::Result<()> {
    put_list(&[place(path)?])
}

/// The items at `places` (`place`) moved to the Trash by one call to Finder. An error may come
/// after some of them went: `put_many` finds out which.
#[cfg(target_os = "macos")]
pub(crate) fn put_list(places: &[PathBuf]) -> io::Result<()> {
    let mut c = crate::tools::command("/usr/bin/osascript");
    c.args(["-e", &finder_script(places)?]);
    // Stop ends the wait, not what Finder is at: it may wait for an answer in a dialog of its own.
    let ran = crate::tools::run_stoppable(c, Path::new("/"), 16 << 20, &crate::stop::flag())?;
    match ran.status {
        Some(s) if s.success() => Ok(()),
        s => {
            crate::stop::check()?;
            let said = String::from_utf8_lossy(&ran.err).trim().to_string();
            Err(io::Error::other(if said.is_empty() { format!("osascript: {s:?}") } else { said }))
        }
    }
}

/// The script that has Finder move the items at `places` to the Trash. A list may take longer than
/// the two minutes a script waits for an answer, after which Finder would still be at it.
#[cfg_attr(windows, allow(dead_code))]
fn finder_script(places: &[PathBuf]) -> io::Result<String> {
    let files = places.iter().map(|p| finder_text(p).map(|t| format!("POSIX file \"{}\"", applescript_quoted(t)))).collect::<io::Result<Vec<_>>>()?;
    let tell = format!("tell application \"Finder\" to delete {{ {} }}", files.join(", "));
    Ok(if places.len() > 1 { format!("with timeout of 3600 seconds\n{tell}\nend timeout") } else { tell })
}

/// `path` as a script can name it; an error when it cannot.
#[cfg_attr(windows, allow(dead_code))]
fn finder_text(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|t| !t.contains('\0'))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{}: {}", path.display(), crate::t!("undo.no_trash"))))
}

/// How many items one call to Finder takes: Stop is looked at between the calls, and one item
/// refused has the rest of its call put one by one.
#[cfg(unix)]
pub(crate) const LIST: usize = 200;

/// Whether Finder did not answer in time (AppleScript's `errAETimeout`): it may still be at what it
/// was asked, or wait for an answer itself, so nothing more is asked of it.
#[cfg(unix)]
pub(crate) fn timed_out(e: &io::Error) -> bool {
    e.to_string().trim_end().ends_with("(-1712)")
}

/// `paths` put in the bin by one call (`list`, given their places), each with its own result. An
/// item the call left where it was, as Finder refused it or another of the list, is put alone
/// (`one`, given its path as asked), which says why when it is the one refused; so is one that
/// cannot be in a list. What has gone from its place is in the bin and never put again. Another
/// file at its name is never put: after a call that failed nothing tells whether the item went, so
/// it is said to have changed. Nor is any put alone after a call that timed out (`timed_out`), the
/// list's or one item's, which Finder may still be working through: each says so. Stop ends the puts one by one; those not tried say so.
#[cfg(unix)]
pub(crate) fn put_many(paths: &[PathBuf], list: impl FnOnce(&[PathBuf]) -> io::Result<()>, mut one: impl FnMut(&Path) -> io::Result<()>) -> Vec<io::Result<()>> {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| std::fs::symlink_metadata(p).map(|m| (m.dev(), m.ino()));
    // Where each is and which file it is; `None` for one put alone.
    let was: Vec<_> = paths
        .iter()
        .map(|p| {
            let at = place(p).ok().filter(|at| finder_text(at).is_ok() && crate::fs::writable(p).is_ok())?;
            let which = id(&at).ok()?;
            Some((at, which))
        })
        .collect();
    let places: Vec<PathBuf> = was.iter().flatten().map(|(at, _)| at.clone()).collect();
    // One alone is put as ever, below.
    let all = (places.len() > 1).then(|| list(&places));
    let mut late = match &all {
        Some(Err(e)) if timed_out(e) => Some(e.to_string()),
        _ => None,
    };
    let all = matches!(all, Some(Ok(())));
    paths
        .iter()
        .zip(was)
        .map(|(p, was)| {
            if let Some((at, which)) = was {
                match id(&at) {
                    Ok(now) if now == which => {}
                    _ if all => return Ok(()),
                    Ok(_) => return Err(io::Error::other(crate::t!("undo.changed"))),
                    // Only while its folder is there, on the same disk: a disk taken out put nothing in
                    // the bin, and may leave the empty folder it was mounted on.
                    Err(e) if e.kind() == io::ErrorKind::NotFound && at.parent().and_then(|d| id(d).ok()).is_some_and(|d| d.0 == which.0) => return Ok(()),
                    Err(e) => return Err(e),
                }
            }
            if let Some(late) = &late {
                return Err(io::Error::other(late.clone()));
            }
            crate::stop::check()?;
            one(p).inspect_err(|e| late = timed_out(e).then(|| e.to_string()))
        })
        .collect()
}

/// The names the shell gives an item whose name is taken, in its order: `stem (2).ext`,
/// `stem (3).ext` … (a folder's whole name as the stem), at most `SHELL_RENAMES` of them.
const SHELL_RENAMES: usize = 32;
fn shell_renames(name: &std::ffi::OsStr, folder: bool) -> impl Iterator<Item = std::ffi::OsString> + '_ {
    crate::fs::numbered(name, folder).take(SHELL_RENAMES)
}

/// The name a restore went to instead of the one asked for: only on positive evidence, the
/// item's ID (`ours`, before the move) found under another name in its folder. Where IDs change
/// on a move (FAT, exFAT, some shares), or are not known, nothing is found and the restore
/// stands as done. A hard link of the item already in the folder under such a name would be
/// taken for it: a false "renamed", never a lost file, so it is let be.
fn renamed_to<T: PartialEq>(ours: Option<T>, at: impl FnOnce() -> Option<T>, others: impl IntoIterator<Item = (String, Option<T>)>) -> Option<String> {
    let ours = ours?;
    if at().as_ref() == Some(&ours) {
        return None;
    }
    others.into_iter().find(|(_, id)| id.as_ref() == Some(&ours)).map(|(n, _)| n)
}

/// `text` inside an AppleScript string: `\` and `"` escaped.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn applescript_quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "ios")]
pub fn put(_path: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, crate::t!("undo.no_trash")))
}

#[cfg(windows)]
pub use windows::*;

#[cfg(windows)]
mod windows {
    use super::*;
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Prefix;
    use ::windows::Win32::Foundation::PROPERTYKEY;
    use ::windows::Win32::Storage::EnhancedStorage::PKEY_FileName;
    use ::windows::Win32::System::Com::StructuredStorage::PropVariantToBSTR;
    use ::windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use ::windows::Win32::UI::Shell::*;
    use ::windows::core::{Interface, PCWSTR, PWSTR};

    const ORIGINAL_LOCATION: PROPERTYKEY = PROPERTYKEY { fmtid: PSGUID_DISPLACED, pid: PID_DISPLACED_FROM };
    const DATE_DELETED: PROPERTYKEY = PROPERTYKEY { fmtid: PSGUID_DISPLACED, pid: PID_DISPLACED_DATE };

    /// An item in the Recycle Bin.
    #[derive(Clone, Debug)]
    pub struct Entry {
        /// The shell's name for it, by which it is restored or deleted.
        pub id: OsString,
        /// Its name where it came from.
        pub name: OsString,
        /// The folder it came from.
        pub parent: PathBuf,
        /// When it was deleted, in seconds since the epoch.
        pub deleted: i64,
    }

    /// The shell's error in the system's own words. Its copy engine's codes (`0x8027…`) have
    /// no text of their own (`FormatMessage` gives none, or a wrong one), so each is told as the
    /// Windows error that means the same, which the system words in the user's language; the
    /// code follows in brackets.
    fn err(e: ::windows::core::Error) -> io::Error {
        use ::windows::Win32::Foundation::*;
        let code = e.code();
        let same = match code {
            COPYENGINE_E_USER_CANCELLED | COPYENGINE_E_CANCELLED => Some(ERROR_CANCELLED),
            COPYENGINE_E_REQUIRES_ELEVATION => Some(ERROR_ELEVATION_REQUIRED),
            COPYENGINE_E_INVALID_FILES_SRC | COPYENGINE_E_INVALID_FILES_DEST => Some(ERROR_INVALID_NAME),
            COPYENGINE_E_PATH_TOO_DEEP_SRC | COPYENGINE_E_PATH_TOO_DEEP_DEST => Some(ERROR_FILENAME_EXCED_RANGE),
            COPYENGINE_E_ACCESS_DENIED_SRC | COPYENGINE_E_ACCESS_DENIED_DEST | COPYENGINE_E_ROOT_DIR_SRC => Some(ERROR_ACCESS_DENIED),
            COPYENGINE_E_ACCESSDENIED_READONLY => Some(ERROR_WRITE_PROTECT),
            COPYENGINE_E_PATH_NOT_FOUND_SRC | COPYENGINE_E_PATH_NOT_FOUND_DEST | COPYENGINE_E_CANT_REACH_SOURCE => Some(ERROR_PATH_NOT_FOUND),
            COPYENGINE_E_NET_DISCONNECT_SRC | COPYENGINE_E_NET_DISCONNECT_DEST => Some(ERROR_NETNAME_DELETED),
            COPYENGINE_E_SHARING_VIOLATION_SRC | COPYENGINE_E_SHARING_VIOLATION_DEST => Some(ERROR_SHARING_VIOLATION),
            COPYENGINE_E_ALREADY_EXISTS_NORMAL
            | COPYENGINE_E_ALREADY_EXISTS_READONLY
            | COPYENGINE_E_ALREADY_EXISTS_SYSTEM
            | COPYENGINE_E_ALREADY_EXISTS_FOLDER => Some(ERROR_ALREADY_EXISTS),
            COPYENGINE_E_DISK_FULL | COPYENGINE_E_DISK_FULL_CLEAN => Some(ERROR_DISK_FULL),
            COPYENGINE_E_DIR_NOT_EMPTY => Some(ERROR_DIR_NOT_EMPTY),
            COPYENGINE_E_BLOCKED_BY_EDP_POLICY => Some(ERROR_ACCESS_DENIED),
            _ => None,
        };
        match same {
            Some(w) => {
                let sys = io::Error::from_raw_os_error(w.0 as i32);
                io::Error::new(sys.kind(), format!("{} ({:#010x})", sys, code.0 as u32))
            }
            // Another of the copy engine's (facility 0x27): no text of its own anywhere.
            None if (code.0 as u32 >> 16) & 0x1fff == 0x27 => io::Error::other(format!("{} ({:#010x})", crate::t!("bin.shell_failed"), code.0 as u32)),
            None => io::Error::other(e),
        }
    }

    /// Wait a moment while a program works in `path` or holds it: the shell would refuse it
    /// (Coxswain's own git works in a folder a panel shows until its status is read). Asked before
    /// the put, which is done once: one tried again could put a folder in the bin twice, in parts.
    /// A program in a folder within `path` is not seen.
    pub(crate) fn wait_free(path: &Path) {
        use std::os::windows::fs::OpenOptionsExt;
        let Ok(path) = place(path) else { return };
        // Opened to be deleted (DELETE), which nothing does; a link itself, a folder too.
        let free = || std::fs::OpenOptions::new().access_mode(0x1_0000).custom_flags(0x0200_0000 | 0x0020_0000).open(&path).map(drop);
        // Whatever else is wrong, the put says.
        let _ = crate::fs::while_used(crate::fs::IN_USE, free);
    }

    /// Move `path` to the Recycle Bin. `RecycleItem` with no flags never deletes for good: what
    /// the bin cannot take (no bin on the drive, too large) fails and stays where it is.
    pub fn put(path: &Path) -> io::Result<()> {
        let path = place(path)?;
        let name = parsing_name(&path)?;
        com()?;
        // SAFETY: `name` ends in a nul and outlives the call; the rest are the shell's own objects.
        unsafe {
            let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None).map_err(err)?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).map_err(err)?;
            let source: ITransferSource = item.GetParent().and_then(|f| f.BindToHandler(None, &BHID_Transfer)).map_err(err)?;
            source.RecycleItem(&item, &bin, TSF_NORMAL.0 as u32).map(drop).map_err(|e| match e.code() {
                COPYENGINE_E_RECYCLE_FORCE_NUKE | COPYENGINE_E_RECYCLE_BIN_NOT_FOUND => io::Error::new(io::ErrorKind::Unsupported, crate::t!("undo.no_trash")),
                COPYENGINE_E_RECYCLE_SIZE_TOO_BIG => io::Error::new(io::ErrorKind::Unsupported, crate::t!("bin.too_big")),
                COPYENGINE_E_RECYCLE_PATH_TOO_LONG => io::Error::new(io::ErrorKind::Unsupported, crate::t!("bin.too_deep")),
                _ => err(e),
            })
        }
    }

    /// Every item of every drive's Recycle Bin.
    pub fn list() -> io::Result<Vec<Entry>> {
        com()?;
        let mut out = vec![];
        // SAFETY: the shell's own objects; each string it hands out is freed once, by `taken`.
        unsafe {
            let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None).map_err(err)?;
            let all: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems).map_err(err)?;
            loop {
                let mut got = [None];
                let mut n = 0u32;
                all.Next(&mut got, Some(&mut n)).map_err(err)?;
                let [Some(item)] = got else { break };
                if n == 0 {
                    break;
                }
                let item2: IShellItem2 = item.cast().map_err(err)?;
                let id = taken(item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).map_err(err)?);
                let name = taken(item2.GetString(&PKEY_FileName).map_err(err)?);
                let from = PropVariantToBSTR(&item2.GetProperty(&ORIGINAL_LOCATION).map_err(err)?).map_err(err)?;
                let parent = PathBuf::from(OsString::from_wide(&from));
                let t = item2.GetFileTime(&DATE_DELETED).map_err(err)?;
                // FILETIME counts 100 ns from 1601.
                let ticks = (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
                let deleted = (ticks.saturating_sub(116_444_736_000_000_000) / 10_000_000) as i64;
                out.push(Entry { id, name, parent, deleted });
            }
        }
        Ok(out)
    }

    /// Which file `path` is (never through a link): its volume and file ID.
    fn file_id(path: &Path) -> Option<crate::pinned::Id> {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_READ_ATTRIBUTES; a folder too (BACKUP_SEMANTICS), a link itself (OPEN_REPARSE_POINT).
        let f = std::fs::OpenOptions::new().access_mode(0x80).custom_flags(0x0200_0000 | 0x0020_0000).open(path).ok()?;
        crate::pinned::stat_of(&f).ok().map(|s| s.id)
    }

    /// Put `e` back in its folder as `name`. Never over anything: a name taken meanwhile is
    /// refused here (`AlreadyExists`), and one taken in the instant after gets the shell's own
    /// new name, which is told as an error naming it: the item is out of the bin, but not
    /// where it was asked to go.
    pub fn restore(e: &Entry, name: &OsStr) -> io::Result<()> {
        if std::fs::symlink_metadata(e.parent.join(name)).is_ok() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, crate::t!("undo.taken")));
        }
        let id = wide(&e.id);
        let parent = wide(e.parent.as_os_str());
        let name = wide(name);
        com()?;
        // SAFETY: each wide string ends in a nul and outlives the operation.
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(err)?;
            op.SetOperationFlags(FOF_NO_UI | FOF_RENAMEONCOLLISION | FOFX_EARLYFAILURE).map_err(err)?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(id.as_ptr()), None).map_err(err)?;
            let to: IShellItem = SHCreateItemFromParsingName(PCWSTR(parent.as_ptr()), None).map_err(err)?;
            op.MoveItem(&item, &to, PCWSTR(name.as_ptr()), None).map_err(err)?;
            let key = |p: &Path| file_id(p).map(|i| (i.dev, i.ino));
            let ours = key(Path::new(&e.id));
            let folder = Path::new(&e.id).is_dir();
            perform(&op, crate::t!("err.cancelled"))?;
            let asked = OsString::from_wide(&name[..name.len() - 1]);
            let at = e.parent.join(&asked);
            // Only the names the shell would have given it, in its order, up to the first that is
            // not there: a few looks, never the whole folder (on FAT and exFAT, where the ID
            // changes on every move, this runs on each restore).
            let others = shell_renames(&asked, folder)
                .map(|n| e.parent.join(n))
                .take_while(|p| std::fs::symlink_metadata(p).is_ok())
                .map(|p| (p.file_name().unwrap_or_default().to_string_lossy().into_owned(), key(&p)));
            match renamed_to(ours, || key(&at), others) {
                Some(moved) => Err(io::Error::other(format!("{} \u{2192} {moved}", crate::t!("undo.taken")))),
                None => Ok(()),
            }
        }
    }

    /// Delete these items of the Recycle Bin for good (the user asked for it by name, or to
    /// empty the bin).
    pub fn purge<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> io::Result<()> {
        let ids: Vec<Vec<u16>> = entries.into_iter().map(|e| wide(&e.id)).collect();
        if ids.is_empty() {
            return Ok(());
        }
        com()?;
        // SAFETY: each wide string ends in a nul and outlives the operation.
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(err)?;
            op.SetOperationFlags(FOF_NO_UI).map_err(err)?;
            for id in &ids {
                let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(id.as_ptr()), None).map_err(err)?;
                op.DeleteItem(&item, None).map_err(err)?;
            }
            perform(&op, crate::t!("bin.purge_partly"))
        }
    }

    /// Run `op`; `aborted` is what is said when the shell stopped part of it.
    unsafe fn perform(op: &IFileOperation, aborted: String) -> io::Result<()> {
        // SAFETY: the caller's operation.
        unsafe {
            op.PerformOperations().map_err(err)?;
            if op.GetAnyOperationsAborted().map_err(err)?.as_bool() {
                return Err(io::Error::other(aborted));
            }
        }
        Ok(())
    }

    /// A string the shell allocated, as an `OsString`, freed.
    unsafe fn taken(s: PWSTR) -> OsString {
        // SAFETY: `s` is a nul-ended string from the shell, freed once here.
        unsafe {
            let out = OsString::from_wide(s.as_wide());
            CoTaskMemFree(Some(s.0 as *const _));
            out
        }
    }

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    /// `path` as the shell parses it: `C:\…` or `\\host\share\…`, never `\\?\`. A name the
    /// shell would read as another (a trailing dot or space, a stream, a device such as `NUL`,
    /// `..`) is refused, so the bin never takes another item than the one asked for.
    pub(super) fn parsing_name(path: &Path) -> io::Result<Vec<u16>> {
        let bad = || io::Error::new(io::ErrorKind::InvalidInput, format!("{}: {}", path.display(), crate::t!("undo.no_trash")));
        let mut parts = path.components();
        let mut out = OsString::new();
        let Some(Component::Prefix(prefix)) = parts.next() else { return Err(bad()) };
        match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) if parts.next() == Some(Component::RootDir) => out.push(format!("{}:\\", d as char)),
            Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share)
                if ordinary(host) && ordinary(share) && !["pipe", "mailslot"].iter().any(|s| share.eq_ignore_ascii_case(s)) =>
            {
                out.push(r"\\");
                out.push(host);
                out.push(r"\");
                out.push(share);
            }
            _ => return Err(bad()),
        }
        let mut sep = false;
        for c in parts {
            match c {
                Component::RootDir => out.push(r"\"),
                Component::Normal(n) if ordinary(n) && !device(n) => {
                    if sep {
                        out.push(r"\");
                    }
                    out.push(n);
                    sep = true;
                }
                _ => return Err(bad()),
            }
        }
        // The same conversion the bin's question uses (`has_bin`).
        Ok(plain(&out.encode_wide().collect::<Vec<u16>>()).into_iter().chain(Some(0)).collect())
    }

    fn ordinary(name: &OsStr) -> bool {
        let b = name.as_encoded_bytes();
        !b.is_empty()
            && !matches!(b.last(), Some(b'.' | b' '))
            && !b.iter().any(|&c| matches!(c, 0..=31 | b'<' | b'>' | b':' | b'"' | b'/' | b'\\' | b'|' | b'?' | b'*'))
    }

    /// `CON`, `NUL`, `COM0`, `LPT²` … with or without an extension: the shell opens the device.
    /// The one check every other path of ours uses, on the name with anything that is not
    /// Unicode as U+FFFD: `NUL.` and a lone surrogate is still `NUL` to the shell.
    fn device(name: &OsStr) -> bool {
        crate::archive::device(&name.to_string_lossy())
    }

    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: paired with the CoInitializeEx that made it, on this thread.
            unsafe { CoUninitialize() }
        }
    }
    thread_local! {
        static COM: std::cell::OnceCell<Com> = const { std::cell::OnceCell::new() };
    }

    /// COM, once on each thread that uses the bin, as the shell's file operations need it.
    fn com() -> io::Result<()> {
        COM.with(|c| {
            if c.get().is_none() {
                // SAFETY: undone by `Com`'s drop when the thread ends.
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().map_err(err)?;
                let _ = c.set(Com);
            }
            Ok(())
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn shell(p: &str) -> Option<String> {
            parsing_name(Path::new(p)).ok().map(|w| String::from_utf16(&w[..w.len() - 1]).unwrap())
        }

        #[test]
        fn the_shell_gets_plain_paths_and_never_another_item() {
            assert_eq!(shell(r"\\?\C:\dir\file.txt").as_deref(), Some(r"C:\dir\file.txt"));
            assert_eq!(shell(r"\\?\UNC\host\share\dir\f.txt").as_deref(), Some(r"\\host\share\dir\f.txt"));
            assert_eq!(shell(r"C:\").as_deref(), Some(r"C:\"));
            assert_eq!(shell(r"C:\a.b\COM10.txt").as_deref(), Some(r"C:\a.b\COM10.txt"));
            for p in [
                "",
                r"dir\file.txt",
                r"\dir\file.txt",
                r"C:stream",
                r"\\.\pipe\name",
                r"\\?\UNC\host\PiPe\name",
                r"C:\dir\file.txt.",
                r"C:\dir\file.txt ",
                r"C:\dir\..\file.txt",
                r"C:\dir\file.txt:stream",
                r"C:\dir\NUL.tar.gz",
                r"C:\dir\com1.txt",
                r"C:\dir\COM0.txt",
                r"C:\dir\lpt0",
                r"C:\dir\LPT²",
            ] {
                assert_eq!(shell(p), None, "{p}");
            }
            // A device name with a part that is not Unicode after it (a lone surrogate).
            for stem in [r"C:\dir\NUL.", r"C:\dir\COM0."] {
                let wide: Vec<u16> = OsStr::new(stem).encode_wide().chain([0xD800]).collect();
                assert!(parsing_name(Path::new(&OsString::from_wide(&wide))).is_err(), "{stem}");
            }
            // Not a device, though not Unicode: the shell gets it as it is.
            let wide: Vec<u16> = OsStr::new(r"C:\dir\a").encode_wide().chain([0xD800]).collect();
            assert!(parsing_name(Path::new(&OsString::from_wide(&wide))).is_ok());
        }

        #[test]
        fn a_file_goes_to_the_recycle_bin_and_comes_back() {
            let d = std::env::temp_dir().join(format!("cx-os-bin-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            let f = d.join("put back.txt");
            std::fs::write(&f, b"kept").unwrap();
            put(&f).unwrap();
            assert!(std::fs::symlink_metadata(&f).is_err());
            // As the shell records it: long names (TEMP may be `RUNNER~1`), no `\\?\`, either case.
            let want = crate::fs::without_verbatim(&place(&f).unwrap()).to_string_lossy().to_lowercase();
            let mine = |e: &Entry| e.parent.join(&e.name).to_string_lossy().to_lowercase() == want;
            let e = list().unwrap().into_iter().find(|e| mine(e)).expect("listed");
            // A file there since is never replaced.
            std::fs::write(&f, b"new").unwrap();
            assert_eq!(restore(&e, &e.name).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            std::fs::remove_file(&f).unwrap();
            restore(&e, &e.name).unwrap();
            assert_eq!(std::fs::read(&f).unwrap(), b"kept");
            put(&f).unwrap();
            let e = list().unwrap().into_iter().find(|e| mine(e)).expect("listed");
            purge([&e]).unwrap();
            assert!(!list().unwrap().iter().any(|x| x.id == e.id));
            let _ = std::fs::remove_dir_all(&d);
        }
    }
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
    let dir = full.parent().unwrap_or(&full);
    // As the put names it, else (a name the put refuses anyway) plainly.
    let folder = match windows::parsing_name(dir) {
        Ok(mut w) => {
            w.pop();
            w
        }
        Err(_) => plain(&dir.as_os_str().encode_wide().collect::<Vec<u16>>()),
    };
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
        assert_eq!(applescript_quoted(r#"a"b\c"#), r#"a\"b\\c"#);
    }

    /// Many items put in the bin (#1945): one call for them all; when it fails, each one still at
    /// its place alone, so the refused one says why and hides no other. What went is never put
    /// again, though another file has its name.
    #[cfg(unix)]
    #[test]
    fn many_items_are_put_in_one_call_and_each_says_how_it_went() {
        let d = crate::fs::Scratch::named("bin-many");
        let bin = d.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let names = ["a", "b", "refused", "c", "quoted \"x\""];
        let paths: Vec<PathBuf> = names.iter().map(|n| d.join(n)).collect();
        let fill = || paths.iter().for_each(|p| std::fs::write(p, "mine").unwrap());
        let take = |p: &Path| std::fs::rename(p, bin.join(p.file_name().unwrap()));
        let refused = |p: &Path| p.ends_with("refused");
        let alone = std::cell::RefCell::new(Vec::<String>::new());
        let one = |p: &Path| {
            alone.borrow_mut().push(p.file_name().unwrap().to_string_lossy().into_owned());
            if refused(p) { Err(io::Error::other("no")) } else { take(p) }
        };
        // All taken: no put alone.
        fill();
        let r = put_many(&paths, |l| l.iter().try_for_each(|p| take(p)), one);
        assert!(r.iter().all(Result::is_ok) && alone.take().is_empty());
        // Stops at the refused one: that one and those after it alone; the new file at `a`'s name
        // is not put, and said to be another.
        fill();
        let r = put_many(
            &paths,
            |l| {
                l.iter().try_for_each(|p| if refused(p) { Err(io::Error::other("no")) } else { take(p) }).inspect_err(|_| std::fs::write(&paths[0], "theirs").unwrap())
            },
            one,
        );
        assert_eq!(r.iter().map(Result::is_ok).collect::<Vec<_>>(), [false, true, false, true, true]);
        assert_eq!(r[2].as_ref().unwrap_err().to_string(), "no");
        assert_eq!(alone.take(), ["refused", "c", "quoted \"x\""]);
        assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), "theirs");
        assert!(paths[2].exists());
        // Refused whole, nothing taken; and one that was never there is no success.
        fill();
        let mut with = paths.clone();
        with.push(d.join("not-there"));
        let r = put_many(&with, |l| if l.len() == 5 { Err(io::Error::other("no")) } else { panic!("{l:?}") }, |p| one(p));
        assert_eq!(r.iter().map(Result::is_ok).collect::<Vec<_>>(), [true, true, false, true, true, false]);
        assert_eq!(alone.take().len(), 6);
        // A call said to be done that left one: that one alone.
        fill();
        let r = put_many(&paths, |l| l.iter().filter(|p| !refused(p)).try_for_each(|p| take(p)), one);
        assert!(r[2].is_err() && r.iter().filter(|r| r.is_ok()).count() == 4);
        assert_eq!(alone.take(), ["refused"]);
        // Timed out with Finder still at the list: what went is no failure, and what has not gone
        // is not put a second time.
        fill();
        let r = put_many(&paths, |l| take(&l[0]).and(Err(io::Error::other("Finder got an error: AppleEvent timed out. (-1712)"))), one);
        assert!(r[0].is_ok() && r[1..].iter().all(Result::is_err) && alone.take().is_empty());
        // One put alone timed out: those after it are not tried, and say so.
        fill();
        let r = put_many(&paths, |_| Err(io::Error::other("no")), |p| {
            alone.borrow_mut().push(p.file_name().unwrap().to_string_lossy().into_owned());
            if p.ends_with("b") { Err(io::Error::other("AppleEvent timed out. (-1712)")) } else { take(p) }
        });
        assert_eq!(alone.take(), ["a", "b"]);
        assert!(r[0].is_ok() && r[1..].iter().all(|r| timed_out(r.as_ref().unwrap_err())) && paths[1..].iter().all(|p| p.exists()));
        // The folder gone with the items (a disk taken out): not in the bin.
        let sub = d.join("disk");
        std::fs::create_dir(&sub).unwrap();
        let on = [sub.join("x"), sub.join("y")];
        on.iter().for_each(|p| std::fs::write(p, "x").unwrap());
        let r = put_many(&on, |_| std::fs::remove_dir_all(&sub).and(Err(io::Error::other("gone"))), |_| Err(io::ErrorKind::NotFound.into()));
        assert!(r.iter().all(Result::is_err));
        // Stop: none is put alone after it.
        fill();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r = crate::stop::during(&stop, || {
            put_many(
                &paths,
                |l| {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    take(&l[0]).and(Err(io::Error::other("no")))
                },
                one,
            )
        });
        assert!(r[0].is_ok() && r[1..].iter().all(|r| crate::stop::is(r.as_ref().unwrap_err())));
        assert!(alone.take().is_empty() && paths[1..].iter().all(|p| p.exists()));
        // One item: put as ever, no list.
        let r = put_many(&paths[1..2], |_| panic!("a list of one"), one);
        assert!(r[0].is_ok());
    }

    #[test]
    fn finder_is_given_every_item_in_one_script() {
        let of = |l: &[&str]| finder_script(&l.iter().map(PathBuf::from).collect::<Vec<_>>()).unwrap();
        assert_eq!(of(&["/a"]), r#"tell application "Finder" to delete { POSIX file "/a" }"#);
        assert_eq!(of(&["/a", r#"/b "c"\d"#]), r#"with timeout of 3600 seconds
tell application "Finder" to delete { POSIX file "/a", POSIX file "/b \"c\"\\d" }
end timeout"#);
        assert!(finder_script(&["/a\0b".into()]).is_err());
    }

    #[test]
    fn the_shells_new_names_are_looked_at_in_its_order() {
        let n = |name: &str, folder| shell_renames(name.as_ref(), folder).take(2).map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(n("report.pdf", false), ["report (2).pdf", "report (3).pdf"]);
        assert_eq!(n("notes", false), ["notes (2)", "notes (3)"]);
        assert_eq!(n("photos.2026", true), ["photos.2026 (2)", "photos.2026 (3)"]);
        assert_eq!(shell_renames("a.txt".as_ref(), false).count(), SHELL_RENAMES);
    }

    #[test]
    fn a_restore_is_told_as_renamed_only_on_evidence() {
        let others = || vec![("a.txt".to_string(), Some(1)), ("a (2).txt".to_string(), Some(7))];
        // At the asked place: done.
        assert_eq!(renamed_to(Some(7), || Some(7), others()), None);
        // Found under another name: renamed, and named.
        assert_eq!(renamed_to(Some(7), || Some(1), others()).as_deref(), Some("a (2).txt"));
        // IDs changed by the move (FAT, exFAT, some shares), or unknown: done.
        assert_eq!(renamed_to(Some(9), || Some(1), others()), None);
        assert_eq!(renamed_to(Some(7), || None, vec![]), None);
        assert_eq!(renamed_to(None::<u8>, || Some(1), vec![("x".into(), Some(1))]), None);
    }
}
