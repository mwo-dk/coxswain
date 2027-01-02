//! The built-in editor (docs/commands/editor.md): a file read for editing and saved again as
//! it was, in its encoding (UTF-8, with or without its byte order mark, UTF-16 by its mark, or
//! Windows-1252), with its line endings and permissions, through a file beside it so a failed
//! save never leaves half a file; and the text being edited (`Buffer`), with its cursor, its
//! selection and undo, for the terminal app. The desktop app edits in a text field of its own
//! and opens and saves through here.
//!
//! A file that changed on the disk since it was opened is not saved over without asking: its
//! `Stamp` (length and time of change) is taken on opening and compared before saving.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Files bigger than this are not opened for editing: the viewer reads them.
pub const MOST: u64 = 16 << 20;

/// What a file is written in, kept from opening to saving.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    Utf8,
    /// UTF-8 with its byte order mark first.
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl Encoding {
    /// Its name, as the title shows it.
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Windows1252 => "Windows-1252",
        }
    }
}

/// How a file was when it was read: changed since when any of it differs. The time of its last
/// change in seconds since 1970 and nanoseconds, each a number JavaScript holds exactly; 0 when
/// the system does not say.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Stamp {
    pub len: u64,
    pub secs: u64,
    pub nanos: u32,
}

impl Stamp {
    pub(crate) fn of(m: &std::fs::Metadata) -> Stamp {
        let d = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).unwrap_or_default();
        Stamp { len: m.len(), secs: d.as_secs(), nanos: d.subsec_nanos() }
    }
}

/// A file read for editing.
#[derive(Clone, Debug, Serialize)]
pub struct Doc {
    /// Its text, lines ended by `\n` whatever the file used.
    pub text: String,
    pub encoding: Encoding,
    /// Its lines end in `\r\n` (most of them did): saved so again.
    pub crlf: bool,
    pub stamp: Stamp,
}

/// Why a file could not be saved.
#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    /// It changed on the disk since it was opened: saving would lose that.
    Changed,
    /// The text holds a character its encoding (Windows-1252) has no byte for.
    Unencodable(char),
    Io(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Changed => f.write_str(&crate::t!("editor.changed")),
            SaveError::Unencodable(c) => f.write_str(&crate::t!("editor.unencodable", "char" => c)),
            SaveError::Io(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for SaveError {}

/// Read `path` for editing: a regular file of at most `MOST` bytes, and text (no zero byte
/// outside UTF-16). UTF-8 only when all of it is, so a save never changes a byte it did not
/// touch: else it is Windows-1252, which every byte is.
pub fn open(path: &Path) -> Result<Doc, String> {
    let m = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err(crate::t!("editor.not_a_file"));
    }
    if m.len() > MOST {
        return Err(crate::t!("editor.too_big", "size" => crate::settings::human(m.len())));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (text, encoding) = decode(&bytes).ok_or_else(|| crate::t!("editor.binary"))?;
    let (crlf, lone) = (text.matches("\r\n").count(), text.matches('\n').count());
    let crlf = crlf > 0 && crlf * 2 >= lone;
    let text = if text.contains("\r\n") { text.replace("\r\n", "\n") } else { text };
    Ok(Doc { text, encoding, crlf, stamp: Stamp::of(&m) })
}

/// Bytes as text in the encoding they are in; `None` when they are no text.
pub(crate) fn decode(bytes: &[u8]) -> Option<(String, Encoding)> {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        if rest.len() % 2 == 1 {
            return None;
        }
        let units = rest.chunks_exact(2).map(|c| unit([c[0], c[1]]));
        char::decode_utf16(units).collect::<Result<String, _>>().ok()
    };
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return utf16(rest, u16::from_le_bytes).map(|t| (t, Encoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return utf16(rest, u16::from_be_bytes).map(|t| (t, Encoding::Utf16Be));
    }
    if bytes.contains(&0) {
        return None;
    }
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return std::str::from_utf8(rest).ok().map(|t| (t.to_owned(), Encoding::Utf8Bom));
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Some((t.to_owned(), Encoding::Utf8)),
        Err(_) => Some((crate::view::decode_line(bytes, false), Encoding::Windows1252)),
    }
}

/// `text` as the bytes of a file in `encoding`, its lines ended in `\r\n` when `crlf`; the first
/// character Windows-1252 has no byte for, when it has none.
pub fn encode(text: &str, encoding: Encoding, crlf: bool) -> Result<Vec<u8>, char> {
    let text = if crlf { std::borrow::Cow::Owned(text.replace('\n', "\r\n")) } else { std::borrow::Cow::Borrowed(text) };
    Ok(match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        Encoding::Utf16Be => [0xfe, 0xff].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
        Encoding::Windows1252 => text.chars().map(cp1252_byte).collect::<Option<Vec<u8>>>().ok_or_else(|| {
            text.chars().find(|&c| cp1252_byte(c).is_none()).unwrap_or('?')
        })?,
    })
}

/// The Windows-1252 byte of `c`, as `view::decode_line` reads it back.
fn cp1252_byte(c: char) -> Option<u8> {
    let n = c as u32;
    if n < 0x100 && !(0x80..0xa0).contains(&n) {
        return Some(n as u8);
    }
    (0x80u8..0xa0).find(|&b| crate::view::decode_line(&[b], false).starts_with(c))
}

/// Whether `path` changed on the disk since `stamp` (or is gone).
pub fn changed(path: &Path, stamp: &Stamp) -> bool {
    std::fs::metadata(path).map_or(true, |m| Stamp::of(&m) != *stamp)
}

/// Save `text` to `path` as `doc` read it (its encoding, line endings), unless the file changed
/// since `doc.stamp` and `force` is not given. A link is saved through to its file; the file
/// keeps its permissions. A file this user may not write (read-only, another's) is refused, as
/// it would be in place: a rename never gets round that. Written beside the file and renamed
/// over it, so a failed save leaves the file as it was; written in place instead, so it stays
/// the very file with all it carries, when it has other hard links, is another user's, has an
/// ACL or extended attributes (or that cannot be told), a file flag a new file could not carry
/// (on the BSDs and macOS: all but nodump, archive, hidden, tracked), or its folder takes no new
/// file or would give one an ACL the old file has not. The new stamp.
pub fn save(path: &Path, text: &str, encoding: Encoding, crlf: bool, stamp: Option<&Stamp>) -> Result<Stamp, SaveError> {
    let bytes = encode(text, encoding, crlf).map_err(SaveError::Unencodable)?;
    let io = |e: std::io::Error| SaveError::Io(e.to_string());
    if stamp.is_some_and(|s| changed(path, s)) {
        return Err(SaveError::Changed);
    }
    let target: PathBuf = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    // Opened for writing first (not emptied): what this user may not write fails here.
    let mut o = std::fs::OpenOptions::new();
    o.write(true);
    // A named pipe is never waited on.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NONBLOCK);
    let existing = match crate::fs::while_held(crate::fs::BRIEF, || o.open(&target)) {
        Ok(f) => Some(f),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    let old = existing.as_ref().map(|f| f.metadata()).transpose().map_err(io)?;
    // Again, as the open may have waited while the program that held it wrote it.
    if existing.is_some() && stamp.is_some_and(|s| changed(path, s)) {
        return Err(SaveError::Changed);
    }
    // A pipe, device or folder is never written into or replaced by a file.
    if old.as_ref().is_some_and(|m| !m.file_type().is_file()) {
        return Err(SaveError::Io(crate::t!("editor.not_a_file")));
    }
    // Its file flags: those a new file carries (nodump, hidden) it is given; any other (nounlink,
    // the system's own) and the file is written in place.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos", target_os = "dragonfly"))]
    let (flags, foreign) = existing.as_ref().map(crate::pinned::stat_of).transpose().map_err(io)?.map_or((0, false), |s| (s.flags, crate::pinned::foreign_flags(&s)));
    #[cfg(not(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos", target_os = "dragonfly")))]
    let (flags, foreign) = (0, false);
    // When it was made, which the file written beside gets too (where the system can set it).
    #[cfg(unix)]
    let born = existing.as_ref().and_then(|f| crate::pinned::stat_of(f).ok()).and_then(|s| s.id.born);
    #[cfg(not(unix))]
    let born = None;
    let in_place = match (&existing, &old) {
        (Some(f), Some(m)) => foreign || !renamed_over_safely(f, m),
        _ => false,
    };
    if !in_place {
        match beside(&target, &bytes, old.as_ref(), flags, born) {
            Ok(()) => return std::fs::metadata(&target).map(|m| Stamp::of(&m)).map_err(io),
            // No new file there, its group or flags cannot be given to one, or the folder gives it
            // an ACL: in place, below.
            Err((_, true)) => {}
            // Anything else (a full disk, a quota) is said, the file left as it was.
            Err((e, false)) => return Err(e.downcast::<SaveError>().unwrap_or_else(io)),
        }
    }
    let mut f = match existing {
        Some(f) => f,
        None => std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&target).map_err(io)?,
    };
    // Written over, then cut to length: never emptied first.
    f.write_all(&bytes).map_err(io)?;
    f.set_len(bytes.len() as u64).map_err(io)?;
    f.sync_all().map_err(io)?;
    std::fs::metadata(&target).map(|m| Stamp::of(&m)).map_err(io)
}

/// Whether a new file renamed over `f` would be the same to its user: no other hard links,
/// this user's own, no ACL and no extended attributes but the labels the system puts on files
/// by itself (the check find and replace makes too, `pinned::extra_permissions`).
#[cfg(unix)]
fn renamed_over_safely(f: &std::fs::File, m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() } && !crate::pinned::extra_permissions(f)
}

#[cfg(not(unix))]
fn renamed_over_safely(_: &std::fs::File, _: &std::fs::Metadata) -> bool {
    true
}

/// `bytes` written to a file beside `target`, for this user alone until it has the old file's
/// group and permissions (set before a byte is written) and after it is written its creation
/// date `born` (where the system can set one) and its file `flags`, then renamed over it. The error, and whether to write in place instead: no new file
/// can be made there, the group or flags not given, or the folder gave it an ACL or attributes
/// the old file had not (it would open the file to others).
fn beside(target: &Path, bytes: &[u8], old: Option<&std::fs::Metadata>, flags: u32, born: Option<(i64, u32)>) -> Result<(), (std::io::Error, bool)> {
    let dir = target.parent().unwrap_or(Path::new("."));
    // Short whatever the file's name, so a name near the system's limit still saves.
    let name: String = target.file_name().unwrap_or_default().to_string_lossy().chars().take(40).collect();
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    // Noted first: a crash before the rename leaves it for the next start to remove.
    crate::spill::staging_in(dir);
    // A name of its own (run, count, time): one a crashed run with the same process id left
    // is never in the way, and a name taken meanwhile is tried again with another.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let mut tries = 0;
    let (tmp, mut f) = loop {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.coxswain-{}-{n}-{nanos:x}.tmp", crate::spill::run()));
        match o.open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 8 => tries += 1,
            Err(e) => {
                let no_room = matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem);
                return Err((e, no_room));
            }
        }
    };
    let done = (|| {
        #[cfg(unix)]
        if let Some(m) = old {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if f.metadata().map_err(|e| (e, false))?.gid() != m.gid() {
                std::os::unix::fs::fchown(&f, None, Some(m.gid())).map_err(|e| (e, true))?;
            }
            // Its permission bits, not its set-user or set-group ones.
            f.set_permissions(std::fs::Permissions::from_mode(m.mode() & 0o777)).map_err(|e| (e, false))?;
            // A folder's inherited ACL or attributes: the old file, written in place, keeps its own.
            if crate::pinned::extra_permissions(&f) {
                return Err((std::io::Error::other("an inherited ACL or attributes"), true));
            }
        }
        #[cfg(not(unix))]
        let _ = (flags, born);
        #[cfg(windows)]
        if old.is_some() {
            crate::fs::without_inherited(&f, &tmp, target).map_err(|e| (e, true))?;
        }
        f.write_all(bytes).map_err(|e| (e, false))?;
        #[cfg(unix)]
        crate::pinned::give_birth(&f, born);
        // After the write: ZFS sets archive on every write by itself. A flag this user may not set
        // (the system's own) leaves the file to be written in place.
        #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos", target_os = "dragonfly"))]
        // SAFETY: the file just made, and flags.
        if flags != 0 && unsafe { libc::fchflags(std::os::fd::AsRawFd::as_raw_fd(&f), flags as _) } != 0 {
            return Err((std::io::Error::last_os_error(), true));
        }
        #[cfg(all(unix, not(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos", target_os = "dragonfly"))))]
        let _ = flags;
        f.sync_all().map_err(|e| (e, false))?;
        drop(f);
        // A file that was not there is made anew, never over one that came meanwhile; a link whose
        // file is gone gives its place, as the save would be lost otherwise.
        if old.is_some() && cfg!(windows) {
            // Elsewhere a file with access rules of its own is written in place.
            crate::fs::over_as_it_was(&tmp, target, || crate::fs::over(&tmp, target, old.map(crate::fs::look)))
        } else if old.is_some() || target.is_symlink() { crate::fs::over(&tmp, target, old.map(crate::fs::look)) } else { crate::fs::put_within(crate::fs::BRIEF, &tmp, target) }.map_err(|e| (e, false))
    })();
    if done.is_err() {
        crate::fs::remove_passing(&tmp);
    }
    done
}

// ---------------------------------------------------------------- the text being edited

/// A place in the text: a line, and a byte in it (always where a character starts).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

/// One change, as undo takes it back: `text` put in at `at`, or taken out from there.
#[derive(Clone, Debug)]
struct Change {
    at: Pos,
    text: String,
    put: bool,
    /// Where the cursor stood before it.
    before: Pos,
}

/// The text being edited, as lines, with the cursor, the selection and undo.
pub struct Buffer {
    pub lines: Vec<String>,
    pub cursor: Pos,
    /// Where the selection started: it runs from here to the cursor.
    pub anchor: Option<Pos>,
    /// The column the cursor keeps going up and down (in characters).
    want: usize,
    /// What one Tab puts in: a tab when the file indents with tabs, else four spaces.
    pub indent: String,
    undo: Vec<Vec<Change>>,
    redo: Vec<Vec<Change>>,
    /// Typing goes into the last undo step until something else is done.
    typing: bool,
    /// Changes made since the last save (undo counts back).
    changes: isize,
    /// The first line changed since `take_touched` was asked.
    touched: Option<usize>,
}

impl Buffer {
    pub fn new(text: &str) -> Buffer {
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let tabs = lines.iter().filter(|l| l.starts_with('\t')).count();
        let spaces = lines.iter().filter(|l| l.starts_with("  ")).count();
        let indent = if tabs > spaces { "\t".into() } else { "    ".into() };
        Buffer { lines, cursor: Pos::default(), anchor: None, want: 0, indent, undo: vec![], redo: vec![], typing: false, changes: 0, touched: None }
    }

    /// The text, lines joined by `\n`.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Changed since it was opened or saved.
    pub fn dirty(&self) -> bool {
        self.changes != 0
    }

    /// Saved now: what it holds counts as unchanged.
    pub fn saved(&mut self) {
        self.changes = 0;
        self.typing = false;
    }

    /// The selection, its start first; `None` when nothing is selected.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        (a != self.cursor).then(|| if a < self.cursor { (a, self.cursor) } else { (self.cursor, a) })
    }

    /// The text from `a` to `b`.
    pub fn slice(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][a.col..b.col].to_owned();
        }
        let mut s = self.lines[a.line][a.col..].to_owned();
        for l in &self.lines[a.line + 1..b.line] {
            s.push('\n');
            s.push_str(l);
        }
        s.push('\n');
        s.push_str(&self.lines[b.line][..b.col]);
        s
    }

    /// The selected text, if any.
    pub fn selected(&self) -> Option<String> {
        self.selection().map(|(a, b)| self.slice(a, b))
    }

    /// The first line changed since this was last asked, if any (what a highlighter must
    /// read again from).
    pub fn take_touched(&mut self) -> Option<usize> {
        self.touched.take()
    }

    fn touch(&mut self, line: usize) {
        self.touched = Some(self.touched.map_or(line, |t| t.min(line)));
    }

    /// `text` put in at `at`; where it ends.
    fn put_raw(&mut self, at: Pos, text: &str) -> Pos {
        self.touch(at.line);
        let rest = self.lines[at.line].split_off(at.col);
        let mut parts = text.split('\n');
        self.lines[at.line].push_str(parts.next().unwrap_or(""));
        let mut end = Pos { line: at.line, col: self.lines[at.line].len() };
        let new: Vec<String> = parts.map(str::to_owned).collect();
        if !new.is_empty() {
            end = Pos { line: at.line + new.len(), col: new.last().map_or(0, String::len) };
            self.lines.splice(at.line + 1..at.line + 1, new);
        }
        self.lines[end.line].push_str(&rest);
        end
    }

    /// The text from `a` to `b` taken out; what it was.
    fn take_raw(&mut self, a: Pos, b: Pos) -> String {
        self.touch(a.line);
        let s = self.slice(a, b);
        let tail = self.lines[b.line][b.col..].to_owned();
        self.lines[a.line].truncate(a.col);
        self.lines[a.line].push_str(&tail);
        self.lines.drain(a.line + 1..=b.line);
        s
    }

    /// One change, kept for undo: into the last step with `merge`, else a step of its own.
    fn record(&mut self, c: Change, merge: bool) {
        self.redo.clear();
        self.changes += 1;
        match self.undo.last_mut() {
            Some(step) if merge => step.push(c),
            _ => self.undo.push(vec![c]),
        }
    }

    /// The selection taken out, kept for undo as part of the step that follows (`merge`).
    fn take_selection(&mut self) -> bool {
        let Some((a, b)) = self.selection() else { return false };
        let before = self.cursor;
        let text = self.take_raw(a, b);
        self.record(Change { at: a, text, put: false, before }, false);
        self.typing = false;
        self.cursor = a;
        self.anchor = None;
        true
    }

    /// `text` typed or pasted at the cursor, over the selection. One character typed after
    /// another is undone as one step; a space or a new line starts the next.
    pub fn insert(&mut self, text: &str) {
        let replaced = self.take_selection();
        let before = self.cursor;
        let at = self.cursor;
        self.cursor = self.put_raw(at, text);
        let word = text.chars().count() == 1 && !text.contains([' ', '\n', '\t']);
        // In one step with the selection it replaced, or with the letters typed before it.
        self.record(Change { at, text: text.to_owned(), put: true, before }, replaced || word && self.typing);
        self.typing = word;
        self.want = self.col_chars();
    }

    /// A new line, indented as the line it was started from.
    pub fn newline(&mut self) {
        let line = &self.lines[self.cursor.line];
        let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let indent = &indent[..indent.len().min(self.cursor.col)];
        self.insert(&format!("\n{indent}"));
    }

    /// Backspace: the selection, else the character before the cursor (or the line break).
    pub fn backspace(&mut self) {
        if self.take_selection() {
            return;
        }
        let b = self.cursor;
        let a = self.before(b);
        self.delete_span(a, b);
    }

    /// Delete: the selection, else the character under the cursor (or the line break).
    pub fn delete(&mut self) {
        if self.take_selection() {
            return;
        }
        let a = self.cursor;
        let b = self.after(a);
        self.delete_span(a, b);
    }

    fn delete_span(&mut self, a: Pos, b: Pos) {
        if a == b {
            return;
        }
        let before = self.cursor;
        let text = self.take_raw(a, b);
        self.record(Change { at: a, text, put: false, before }, false);
        self.typing = false;
        self.cursor = a;
        self.want = self.col_chars();
    }

    /// The selection taken out and given back (cut).
    pub fn cut(&mut self) -> Option<String> {
        let s = self.selected()?;
        self.take_selection();
        Some(s)
    }

    /// Take back the last step; false when there is none.
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else { return false };
        for c in step.iter().rev() {
            if c.put {
                let end = self.end_of(c.at, &c.text);
                self.take_raw(c.at, end);
            } else {
                self.put_raw(c.at, &c.text);
            }
            self.cursor = c.before;
        }
        self.changes -= step.len() as isize;
        self.redo.push(step);
        self.after_jump();
        true
    }

    /// Do again what undo took back; false when there is nothing.
    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else { return false };
        for c in &step {
            if c.put {
                self.cursor = self.put_raw(c.at, &c.text);
            } else {
                let end = self.end_of(c.at, &c.text);
                self.take_raw(c.at, end);
                self.cursor = c.at;
            }
        }
        self.changes += step.len() as isize;
        self.undo.push(step);
        self.after_jump();
        true
    }

    fn after_jump(&mut self) {
        self.anchor = None;
        self.typing = false;
        self.want = self.col_chars();
    }

    /// Where `text` put in at `at` ends.
    fn end_of(&self, at: Pos, text: &str) -> Pos {
        match text.rfind('\n') {
            Some(i) => Pos { line: at.line + text.matches('\n').count(), col: text.len() - i - 1 },
            None => Pos { line: at.line, col: at.col + text.len() },
        }
    }

    /// The place one character before `p` (the end of the line before at a line's start).
    fn before(&self, p: Pos) -> Pos {
        if p.col > 0 {
            let l = &self.lines[p.line];
            let col = l[..p.col].char_indices().last().map_or(0, |(i, _)| i);
            Pos { line: p.line, col }
        } else if p.line > 0 {
            Pos { line: p.line - 1, col: self.lines[p.line - 1].len() }
        } else {
            p
        }
    }

    /// The place one character after `p`.
    fn after(&self, p: Pos) -> Pos {
        let l = &self.lines[p.line];
        if p.col < l.len() {
            Pos { line: p.line, col: p.col + l[p.col..].chars().next().map_or(1, char::len_utf8) }
        } else if p.line + 1 < self.lines.len() {
            Pos { line: p.line + 1, col: 0 }
        } else {
            p
        }
    }

    /// The cursor's column in characters.
    fn col_chars(&self) -> usize {
        self.lines[self.cursor.line][..self.cursor.col].chars().count()
    }

    /// The byte of line `line` at character column `chars` (its end when shorter).
    fn byte_at(&self, line: usize, chars: usize) -> usize {
        let l = &self.lines[line];
        l.char_indices().nth(chars).map_or(l.len(), |(i, _)| i)
    }

    /// Start or end a selection as the cursor moves: kept with Shift, dropped without.
    fn select(&mut self, keep: bool) {
        self.typing = false;
        if keep {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
    }

    pub fn left(&mut self, select: bool) {
        self.select(select);
        self.cursor = self.before(self.cursor);
        self.want = self.col_chars();
    }

    pub fn right(&mut self, select: bool) {
        self.select(select);
        self.cursor = self.after(self.cursor);
        self.want = self.col_chars();
    }

    /// `by` lines up (negative) or down, keeping the column it had.
    pub fn vertical(&mut self, by: isize, select: bool) {
        self.select(select);
        let line = (self.cursor.line as isize + by).clamp(0, self.lines.len() as isize - 1) as usize;
        self.cursor = Pos { line, col: self.byte_at(line, self.want) };
    }

    /// Home: the line's first character that is no space, then its very start.
    pub fn home(&mut self, select: bool) {
        self.select(select);
        let l = &self.lines[self.cursor.line];
        let text_at = l.len() - l.trim_start_matches([' ', '\t']).len();
        self.cursor.col = if self.cursor.col == text_at { 0 } else { text_at };
        self.want = self.col_chars();
    }

    pub fn end(&mut self, select: bool) {
        self.select(select);
        self.cursor.col = self.lines[self.cursor.line].len();
        self.want = self.col_chars();
    }

    /// The start of the text, or (`end`) its end.
    pub fn edge(&mut self, end: bool, select: bool) {
        self.select(select);
        self.cursor = if end { Pos { line: self.lines.len() - 1, col: self.lines.last().map_or(0, String::len) } } else { Pos::default() };
        self.want = self.col_chars();
    }

    /// A word to the left or right (Ctrl+arrows): over spaces, then over the word.
    pub fn word(&mut self, right: bool, select: bool) {
        self.select(select);
        let at = self.cursor;
        let step = |b: &Buffer, p: Pos| if right { b.after(p) } else { b.before(p) };
        let ch = |b: &Buffer, p: Pos| {
            let q = if right { p } else { b.before(p) };
            b.lines[q.line][q.col..].chars().next()
        };
        let mut p = at;
        while ch(self, p).is_some_and(|c| !c.is_alphanumeric() && c != '_') && step(self, p) != p {
            p = step(self, p);
            if p.line != at.line {
                break;
            }
        }
        while ch(self, p).is_some_and(|c| c.is_alphanumeric() || c == '_') && step(self, p) != p {
            p = step(self, p);
        }
        self.cursor = if p == at { step(self, p) } else { p };
        self.want = self.col_chars();
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::default());
        self.edge(true, true);
    }

    /// Go to line `n` (from 1), at its start.
    pub fn go_to(&mut self, n: usize) {
        self.anchor = None;
        self.typing = false;
        self.cursor = Pos { line: n.saturating_sub(1).min(self.lines.len() - 1), col: 0 };
        self.want = 0;
    }

    /// Find `q` (case aside) after the cursor, or (`back`) before the selection, around the end
    /// of the text; the hit is selected. False when it is nowhere.
    pub fn find(&mut self, q: &str, back: bool) -> bool {
        if q.is_empty() {
            return false;
        }
        let q = fold(q);
        let n = self.lines.len();
        let from = self.selection().map_or(self.cursor, |(a, b)| if back { a } else { b });
        // Line by line from the cursor's, around the end, back to it.
        for k in 0..=n {
            let line = if back { (from.line + n * 2 - k) % n } else { (from.line + k) % n };
            let hits = folded_hits(&self.lines[line], &q);
            let hit = if back {
                hits.into_iter().rev().find(|&(i, _)| k > 0 || i < from.col)
            } else {
                hits.into_iter().find(|&(i, _)| k > 0 && k < n || k == 0 && i >= from.col || k == n && i < from.col)
            };
            if let Some((i, end)) = hit {
                self.anchor = Some(Pos { line, col: i });
                self.cursor = Pos { line, col: end };
                self.typing = false;
                self.want = self.col_chars();
                return true;
            }
        }
        false
    }

    /// Replace every `q` (case aside) with `with`, in one undo step; how many. Each line with
    /// a hit is built anew once, left to right, and is one change of the step: a line of 50,000
    /// hits costs its length, not 50,000 copies of what follows each hit. Undo keeps each such
    /// line whole, before and after.
    pub fn replace_all(&mut self, q: &str, with: &str) -> usize {
        if q.is_empty() {
            return 0;
        }
        let ql = fold(q);
        let before = self.cursor;
        let (mut step, mut count) = (vec![], 0);
        // From the last line up, so the lines before stay where they are when `with` holds a
        // line break.
        for line in (0..self.lines.len()).rev() {
            let hits = folded_hits(&self.lines[line], &ql);
            if hits.is_empty() {
                continue;
            }
            count += hits.len();
            let old = &self.lines[line];
            let mut new = String::with_capacity(old.len() + hits.len() * with.len());
            let mut last = 0;
            for (a, b) in hits {
                new.push_str(&old[last..a]);
                new.push_str(with);
                last = b;
            }
            new.push_str(&old[last..]);
            let at = Pos { line, col: 0 };
            let text = self.take_raw(at, Pos { line, col: old.len() });
            step.push(Change { at, text, put: false, before });
            self.put_raw(at, &new);
            step.push(Change { at, text: new, put: true, before });
        }
        if count == 0 {
            return 0;
        }
        self.redo.clear();
        self.changes += step.len() as isize;
        self.undo.push(step);
        self.cursor = Pos { line: self.cursor.line.min(self.lines.len() - 1), col: 0 };
        self.after_jump();
        count
    }
}

/// `s` with its case set aside, a character at a time, as `folded_hits` compares.
fn fold(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// Where `ql` (folded) is in `line`, case aside: the start and end of each hit in `line`'s own
/// bytes. Folding can change a character's length (ẞ, the Kelvin sign, İ), so places in the
/// folded line are taken back to the characters they came from; a hit starting or ending
/// inside one character's folding is none.
fn folded_hits(line: &str, ql: &str) -> Vec<(usize, usize)> {
    let folded = fold(line);
    // The hits come in order, so one walk along the line finds their places: how far it is, in the
    // folded line and in `line`.
    let (mut chars, mut f, mut i) = (line.chars(), 0, 0);
    let mut back = |o: usize| {
        while f < o {
            let c = chars.next()?;
            f += c.to_lowercase().map(char::len_utf8).sum::<usize>();
            i += c.len_utf8();
        }
        (f == o).then_some(i)
    };
    folded.match_indices(ql).filter_map(|(s, _)| Some((back(s)?, back(s + ql.len())?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-edit-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Saved after the file went away (#1526): made anew, but never over one another program made
    /// there meanwhile. A link whose file is gone is saved as a file in its place.
    #[test]
    fn a_save_never_replaces_a_file_made_meanwhile() {
        let d = crate::fs::Scratch::named("edit-meanwhile");
        let f = d.join("a.txt");
        crate::fs::MEANWHILE.set(Some(|to| std::fs::write(to, "theirs").unwrap()));
        let r = save(&f, "ours", Encoding::Utf8, false, None);
        crate::fs::MEANWHILE.set(None);
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "theirs");
        save(&f, "ours", Encoding::Utf8, false, None).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "ours");
        #[cfg(unix)]
        {
            let l = d.join("link");
            std::os::unix::fs::symlink(d.join("gone"), &l).unwrap();
            save(&l, "ours", Encoding::Utf8, false, None).unwrap();
            assert_eq!(std::fs::read_to_string(&l).unwrap(), "ours");
        }
    }

    /// Another program holds the file (#2024): the save waits a moment, whether it refuses the
    /// write or only the rename. Held for good, the save fails and the file stays as it was; saved
    /// elsewhere meanwhile, it says the file changed.
    #[cfg(windows)]
    #[test]
    fn a_save_waits_for_a_program_that_holds_the_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = crate::fs::Scratch::named("edit-held");
        let f = d.join("a.txt");
        std::fs::write(&f, "old").unwrap();
        // Shared for reading alone, then for reading and writing.
        for share in [1, 3] {
            let hold = || std::fs::OpenOptions::new().read(true).share_mode(share).open(&f).unwrap();
            let held = hold();
            crate::fs::ON_HELD.set(Some(Box::new(move || drop(held))));
            save(&f, "ours", Encoding::Utf8, false, None).unwrap();
            assert!(crate::fs::ON_HELD.take().is_none(), "it waited");
            assert_eq!(std::fs::read_to_string(&f).unwrap(), "ours");
            let _held = hold();
            assert!(matches!(save(&f, "more", Encoding::Utf8, false, None), Err(SaveError::Io(_))));
            assert_eq!(std::fs::read_to_string(&f).unwrap(), "ours");
        }
        let held = std::fs::OpenOptions::new().read(true).share_mode(3).open(&f).unwrap();
        let at = f.clone();
        crate::fs::ON_HELD.set(Some(Box::new(move || {
            std::fs::write(at, "written elsewhere").unwrap();
            drop(held);
        })));
        assert_eq!(save(&f, "more", Encoding::Utf8, false, None), Err(SaveError::Changed));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "written elsewhere");
        // Written by a program that keeps every other writer out, while the save waits to open it.
        let stamp = open(&f).unwrap().stamp;
        let mut held = std::fs::OpenOptions::new().write(true).share_mode(1).open(&f).unwrap();
        crate::fs::ON_HELD.set(Some(Box::new(move || {
            std::io::Write::write_all(&mut held, b"longer than what was there").unwrap();
            drop(held);
        })));
        assert_eq!(save(&f, "more", Encoding::Utf8, false, Some(&stamp)), Err(SaveError::Changed));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "longer than what was there");
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 1, "nothing left beside it");
    }

    #[test]
    fn a_file_is_saved_as_it_was_read() {
        let d = dir("round");
        for (name, bytes, enc, crlf) in [
            ("plain.txt", "smørrebrød\nline two\n".as_bytes().to_vec(), Encoding::Utf8, false),
            ("bom.txt", b"\xef\xbb\xbfhi\r\nthere\r\n".to_vec(), Encoding::Utf8Bom, true),
            ("old.txt", b"\x93Caf\xe9\x94 \x81\n".to_vec(), Encoding::Windows1252, false),
            ("wide.txt", [0xff, 0xfe].into_iter().chain("a\r\nb".encode_utf16().flat_map(u16::to_le_bytes)).collect(), Encoding::Utf16Le, true),
            ("big.txt", [0xfe, 0xff].into_iter().chain("é".encode_utf16().flat_map(u16::to_be_bytes)).collect(), Encoding::Utf16Be, false),
        ] {
            let p = d.join(name);
            std::fs::write(&p, &bytes).unwrap();
            let doc = open(&p).unwrap();
            assert_eq!((doc.encoding, doc.crlf), (enc, crlf), "{name}");
            assert!(!doc.text.contains('\r'), "{name}");
            save(&p, &doc.text, doc.encoding, doc.crlf, Some(&doc.stamp)).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), bytes, "{name} unchanged");
        }
        // A stray byte in otherwise UTF-8 text makes it Windows-1252, so it is kept as it is.
        std::fs::write(d.join("stray.txt"), b"caf\xc3\xa9 \xff").unwrap();
        assert_eq!(open(&d.join("stray.txt")).unwrap().encoding, Encoding::Windows1252);
        assert_eq!(encode("€ ✓", Encoding::Windows1252, false), Err('✓'));
        // Binary and too big are refused.
        std::fs::write(d.join("a.bin"), b"MZ\0\x01").unwrap();
        assert!(open(&d.join("a.bin")).is_err());
        assert!(open(&d).is_err(), "a folder");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_changed_since_is_not_saved_over_and_keeps_its_permissions() {
        let d = dir("changed");
        let p = d.join("notes.md");
        std::fs::write(&p, "one\n").unwrap();
        let doc = open(&p).unwrap();
        std::fs::write(&p, "one\ntwo, written elsewhere\n").unwrap();
        assert_eq!(save(&p, "mine\n", doc.encoding, doc.crlf, Some(&doc.stamp)), Err(SaveError::Changed));
        let stamp = save(&p, "mine\n", doc.encoding, doc.crlf, None).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine\n");
        assert!(!changed(&p, &stamp));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let s = d.join("run.sh");
            std::fs::write(&s, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o750)).unwrap();
            // Through a link, to the file it names; a hard link keeps seeing it.
            std::os::unix::fs::symlink(&s, d.join("link.sh")).unwrap();
            std::fs::hard_link(&s, d.join("hard.sh")).unwrap();
            save(&d.join("link.sh"), "#!/bin/sh\necho hi\n", Encoding::Utf8, false, None).unwrap();
            assert!(std::fs::symlink_metadata(d.join("link.sh")).unwrap().file_type().is_symlink());
            assert_eq!(std::fs::metadata(&s).unwrap().permissions().mode() & 0o777, 0o750);
            assert_eq!(std::fs::read_to_string(d.join("hard.sh")).unwrap(), "#!/bin/sh\necho hi\n");
            std::fs::remove_file(d.join("hard.sh")).unwrap();
            save(&s, "#!/bin/sh\n", Encoding::Utf8, false, None).unwrap();
            assert_eq!(std::fs::metadata(&s).unwrap().permissions().mode() & 0o777, 0o750, "renamed over it");
        }
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn typing_moving_and_undo() {
        let mut b = Buffer::new("fn main() {\n    let x = 1;\n}");
        assert_eq!(b.indent, "    ");
        b.vertical(1, false);
        b.end(false);
        b.newline();
        assert_eq!(b.cursor, Pos { line: 2, col: 4 }, "indented as the line above");
        for c in "let y".chars() {
            b.insert(&c.to_string());
        }
        assert_eq!(b.lines[2], "    let y");
        assert!(b.dirty());
        // "y" is one step, "let" another, the space and the new line others.
        b.undo();
        assert_eq!(b.lines[2], "    let ");
        b.undo();
        b.undo();
        assert_eq!(b.lines[2], "    ");
        b.undo();
        assert_eq!(b.text(), "fn main() {\n    let x = 1;\n}");
        assert!(!b.dirty());
        b.redo();
        b.redo();
        assert_eq!(b.lines[2], "    let");
        // Backspace joins lines; a selection is replaced by what is typed.
        let mut b = Buffer::new("ab\ncd");
        b.vertical(1, false);
        b.backspace();
        assert_eq!(b.text(), "abcd");
        b.home(false);
        b.right(true);
        b.right(true);
        assert_eq!(b.selected().as_deref(), Some("ab"));
        b.insert("X");
        assert_eq!(b.text(), "Xcd");
        b.undo();
        assert_eq!(b.text(), "abcd", "the replacement is one step");
        // Multi-byte characters and moving up and down keep the column.
        let mut b = Buffer::new("ææææ\nx\nøøøø");
        b.end(false);
        b.vertical(1, false);
        assert_eq!(b.cursor, Pos { line: 1, col: 1 });
        b.vertical(1, false);
        assert_eq!(b.cursor, Pos { line: 2, col: 8 });
        b.left(false);
        b.delete();
        assert_eq!(b.lines[2], "øøø");
        b.select_all();
        assert_eq!(b.cut().as_deref(), Some("ææææ\nx\nøøø"));
        assert_eq!(b.text(), "");
        b.insert("one\ntwo");
        assert_eq!(b.cursor, Pos { line: 1, col: 3 });
    }

    #[test]
    fn case_aside_finds_and_replaces_whole_characters() {
        // ẞ folds to ß (3 bytes to 2), the Kelvin sign to k (3 to 1), İ to i and a dot (2 to 3).
        let mut b = Buffer::new("Maße STRAẞE\n\u{212A}=273 kelvin\nİstanbul istanbul");
        assert_eq!(b.replace_all("ẞ", "ss"), 2);
        assert_eq!(b.lines[0], "Masse STRAssE");
        assert_eq!(b.replace_all("k", "K"), 2);
        assert_eq!(b.lines[1], "K=273 Kelvin");
        // An i is not half of an İ.
        assert_eq!(b.replace_all("ist", "IST"), 1);
        assert_eq!(b.lines[2], "İstanbul ISTanbul");
        assert!(b.find("İSTANBUL", false));
        assert_eq!(b.selection(), Some((Pos { line: 2, col: 0 }, Pos { line: 2, col: "İstanbul".len() })));
        b.undo();
        b.undo();
        b.undo();
        assert_eq!(b.text(), "Maße STRAẞE\n\u{212A}=273 kelvin\nİstanbul istanbul");
        assert!(b.find("\u{212A}ELVIN", false));
        assert_eq!(b.selection(), Some((Pos { line: 1, col: 8 }, Pos { line: 1, col: 14 })));
    }

    #[test]
    fn a_failed_save_leaves_the_file_and_what_it_carries() {
        let d = dir("carries");
        let p = d.join("notes.txt");
        std::fs::write(&p, "as it was\n").unwrap();
        #[cfg(unix)]
        {
            // What a crashed run with this process id left beside it (the old fixed name) is not
            // in the way: the save takes a name of its own, and the left-over is not touched.
            let left = d.join(format!(".notes.txt.coxswain-{}.tmp", std::process::id()));
            std::fs::create_dir(&left).unwrap();
            save(&p, "new\n", Encoding::Utf8, false, None).unwrap();
            assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\n");
            std::fs::write(&p, "as it was\n").unwrap();
            std::fs::remove_dir(&left).unwrap();
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let ino = |p: &Path| std::fs::metadata(p).unwrap().ino();
            // A private file stays private, its group kept; renamed over.
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
            let (was, gid) = (ino(&p), std::fs::metadata(&p).unwrap().gid());
            save(&p, "new\n", Encoding::Utf8, false, None).unwrap();
            let m = std::fs::metadata(&p).unwrap();
            assert_eq!((m.mode() & 0o777, m.gid()), (0o600, gid));
            assert_ne!(m.ino(), was, "renamed over");
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } != 0 {
                // Read-only: refused, not got round by a rename.
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o400)).unwrap();
                assert!(save(&p, "newer\n", Encoding::Utf8, false, None).is_err());
                assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\n");
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            // Extended attributes, where the file system takes them: written in place, kept.
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            #[cfg(any(target_os = "linux", target_os = "android"))]
            // SAFETY: a path and a value of the length given.
            let set = unsafe { libc::setxattr(c.as_ptr(), c"user.coxswain-test".as_ptr(), b"x".as_ptr().cast(), 1, 0) } == 0;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let set = { let _ = c; false };
            if set {
                let was = ino(&p);
                save(&p, "with attributes\n", Encoding::Utf8, false, None).unwrap();
                assert_eq!(ino(&p), was, "in place");
                assert_eq!(std::fs::read_to_string(&p).unwrap(), "with attributes\n");
                save(&p, "short\n", Encoding::Utf8, false, None).unwrap();
                assert_eq!(std::fs::read_to_string(&p).unwrap(), "short\n", "cut to length");
            }
        }
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The labels macOS puts on files by itself, which a new file gets again, are no reason to
    /// write in place (#1841): the file is written beside and renamed over, so a save that fails
    /// half way leaves it as it was.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_systems_own_labels_still_save_beside() {
        use std::os::unix::fs::MetadataExt;
        let d = dir("labels");
        for (i, name) in [c"com.apple.lastuseddate#PS", c"com.apple.provenance"].into_iter().enumerate() {
            let p = d.join(format!("notes{i}.txt"));
            std::fs::write(&p, "as it was\n").unwrap();
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            let value = [0u8; 16];
            // SAFETY: a path, a name and a value of the length given.
            if unsafe { libc::setxattr(c.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) } != 0 {
                let e = std::io::Error::last_os_error();
                // The system may keep provenance to itself; the other always sets.
                assert!(i == 1, "{name:?}: {e}");
                continue;
            }
            let was = std::fs::metadata(&p).unwrap().ino();
            save(&p, "new\n", Encoding::Utf8, false, None).unwrap();
            assert_ne!(std::fs::metadata(&p).unwrap().ino(), was, "{name:?}: renamed over");
            assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\n");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A save written beside keeps the file's creation date (#1906), where the system can set
    /// one: an old date it was given (a time of last write older than its birth pulls the birth
    /// back there) is the saved file's too. Skipped on a disk that keeps no birth time.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "macos"))]
    #[test]
    fn a_save_beside_keeps_the_files_creation_date() {
        use std::os::unix::fs::MetadataExt;
        let d = crate::fs::Scratch::named("edit-born");
        let p = d.join("a.txt");
        std::fs::write(&p, "old").unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
        let before = std::fs::metadata(&p).unwrap();
        if before.created().ok() != Some(old) {
            eprintln!("this disk keeps no birth time that can be set: skipped");
            return;
        }
        save(&p, "new", Encoding::Utf8, false, None).unwrap();
        let after = std::fs::metadata(&p).unwrap();
        assert_ne!(after.ino(), before.ino(), "written beside");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new");
        assert_eq!(after.created().unwrap(), old);
        assert_ne!(after.modified().unwrap(), old, "dated by the save");
    }

    /// A file's flags a user may set (nodump) go with it to the file written beside.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos"))]
    #[test]
    fn a_files_flags_are_kept() {
        use std::os::unix::fs::MetadataExt;
        let d = dir("flags");
        let p = d.join("notes.txt");
        std::fs::write(&p, "as it was\n").unwrap();
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // UF_NODUMP.
        // SAFETY: a path and flags.
        assert_eq!(unsafe { libc::chflags(c.as_ptr(), 0x1) }, 0, "{}", std::io::Error::last_os_error());
        let was = std::fs::metadata(&p).unwrap().ino();
        save(&p, "new\n", Encoding::Utf8, false, None).unwrap();
        assert_ne!(std::fs::metadata(&p).unwrap().ino(), was, "renamed over");
        let flags = crate::pinned::stat_of(&std::fs::File::open(&p).unwrap()).unwrap().flags;
        assert_eq!(flags & 0x1, 0x1, "nodump kept");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A named pipe (one with a reader) is neither written into nor replaced by a file.
    #[cfg(unix)]
    #[test]
    fn a_pipe_is_not_saved_over() {
        let d = dir("pipe");
        let p = d.join("notes.txt");
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a path and a mode.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{}", std::io::Error::last_os_error());
        use std::os::unix::fs::OpenOptionsExt;
        let reader = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&p).unwrap();
        assert!(save(&p, "new\n", Encoding::Utf8, false, None).is_err());
        use std::os::unix::fs::FileTypeExt;
        assert!(std::fs::symlink_metadata(&p).unwrap().file_type().is_fifo(), "still the pipe");
        let mut got = Vec::new();
        let _ = std::io::Read::read_to_end(&mut &reader, &mut got);
        assert!(got.is_empty(), "nothing written into it");
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        drop(reader);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A file flag a new file could not carry (nounlink: a rename over it is refused) leaves the
    /// file to be written in place, and nothing beside it.
    #[cfg(target_os = "freebsd")]
    #[test]
    fn a_nounlink_file_is_written_in_place() {
        use std::os::unix::fs::MetadataExt;
        let d = dir("nounlink");
        let p = d.join("notes.txt");
        std::fs::write(&p, "as it was\n").unwrap();
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // UF_NOUNLINK.
        // SAFETY: a path and flags.
        assert_eq!(unsafe { libc::chflags(c.as_ptr(), 0x10) }, 0, "{}", std::io::Error::last_os_error());
        let was = std::fs::metadata(&p).unwrap().ino();
        let saved = save(&p, "new\n", Encoding::Utf8, false, None);
        // Cleared at once, so a panic below still leaves a folder that can be removed.
        // SAFETY: as above.
        unsafe { libc::chflags(c.as_ptr(), 0) };
        let (ino, text) = (std::fs::metadata(&p).unwrap().ino(), std::fs::read_to_string(&p).unwrap());
        let litter: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n.to_string_lossy().ends_with(".tmp")).collect();
        for n in &litter {
            let t = std::ffi::CString::new(d.join(n).as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: as above.
            unsafe { libc::chflags(t.as_ptr(), 0) };
        }
        std::fs::remove_dir_all(&d).unwrap();
        saved.unwrap();
        assert_eq!((ino, text.as_str()), (was, "new\n"), "in place");
        assert!(litter.is_empty(), "left beside: {litter:?}");
    }

    /// A folder whose default ACL would give a new file more than the old one has: the file is
    /// written in place, keeping its own permissions, not renamed over by one others may read.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folders_inherited_acl_does_not_open_the_file() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = dir("inherit");
        let p = d.join("notes.txt");
        std::fs::write(&p, "as it was\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        // A default ACL in the kernel's form: version 2, then (tag, perm, id): the owner rw, a
        // named user (this one: an id a user namespace always maps) r, the group nothing, the mask
        // r, others nothing.
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let mut acl = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in [(0x01u16, 6u16, u32::MAX), (0x02, 4, me), (0x04, 0, u32::MAX), (0x10, 4, u32::MAX), (0x20, 0, u32::MAX)] {
            acl.extend(tag.to_le_bytes());
            acl.extend(perm.to_le_bytes());
            acl.extend(id.to_le_bytes());
        }
        let c = std::ffi::CString::new(d.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a path, a name and a value of the length given.
        if unsafe { libc::setxattr(c.as_ptr(), c"system.posix_acl_default".as_ptr(), acl.as_ptr().cast(), acl.len(), 0) } != 0 {
            let e = std::io::Error::last_os_error();
            // A file system without ACLs, or a sandbox that refuses them: nothing to inherit.
            assert!(matches!(e.raw_os_error(), Some(libc::EOPNOTSUPP | libc::EINVAL | libc::EPERM)), "{e}");
            std::fs::remove_dir_all(&d).unwrap();
            return;
        }
        let was = std::fs::metadata(&p).unwrap().ino();
        save(&p, "new\n", Encoding::Utf8, false, None).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().ino(), was, "in place");
        assert!(!crate::pinned::extra_permissions(&std::fs::File::open(&p).unwrap()), "no ACL given");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\n");
        assert!(std::fs::read_dir(&d).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Replace all on one long line costs the line's length, not hits × length: 8n hits on a
    /// line take about 8 times what n take (a 1 MB minified JSON of 50,000 quotes froze the
    /// editor). Undo and redo still take it back and do it again as one step, across lines and
    /// with a line break in the replacement.
    #[test]
    fn replace_all_on_a_long_line_is_linear() {
        let line = |n: usize| "\"ab\":1,".repeat(n);
        let (small, big) = (line(20_000), line(160_000));
        let run = |text: &str| {
            let mut b = Buffer::new(text);
            assert_eq!(b.replace_all("\"", "'"), text.matches('"').count());
        };
        crate::assert_costs_at_most(20, || run(&small), || run(&big));
        let mut b = Buffer::new("a-b-a\nnone\nA");
        assert_eq!(b.replace_all("a", "x\ny"), 3);
        assert_eq!(b.text(), "x\ny-b-x\ny\nnone\nx\ny");
        assert!(b.undo());
        assert_eq!(b.text(), "a-b-a\nnone\nA");
        assert!(!b.dirty());
        assert!(b.redo());
        assert_eq!(b.text(), "x\ny-b-x\ny\nnone\nx\ny");
        assert!(b.undo() && !b.undo(), "one step");
        // Several hits on a line, case set aside over characters of other lengths.
        let mut b = Buffer::new("ẞa ẞA ss\nmaße");
        assert_eq!(b.replace_all("ẞa", "Q"), 2);
        assert_eq!(b.text(), "Q Q ss\nmaße");
        assert!(b.undo());
        assert_eq!(b.text(), "ẞa ẞA ss\nmaße");
    }

    #[test]
    fn find_goes_around_and_replace_all_is_one_step() {
        let mut b = Buffer::new("alpha\nBeta alpha\ngamma");
        assert!(b.find("ALPHA", false));
        assert_eq!(b.selection(), Some((Pos { line: 0, col: 0 }, Pos { line: 0, col: 5 })));
        assert!(b.find("alpha", false));
        assert_eq!(b.cursor, Pos { line: 1, col: 10 });
        assert!(b.find("alpha", false), "around the end");
        assert_eq!(b.cursor, Pos { line: 0, col: 5 });
        assert!(b.find("alpha", true), "back, around the start");
        assert_eq!(b.cursor, Pos { line: 1, col: 10 });
        assert!(!b.find("delta", false));
        assert_eq!(b.replace_all("alpha", "omega"), 2);
        assert_eq!(b.text(), "omega\nBeta omega\ngamma");
        b.undo();
        assert_eq!(b.text(), "alpha\nBeta alpha\ngamma");
        assert!(!b.dirty());
        // Ctrl+arrows go by words.
        let mut b = Buffer::new("let fuel_left = 42;");
        b.word(true, false);
        assert_eq!(b.cursor.col, 3);
        b.word(true, false);
        assert_eq!(b.cursor.col, 13);
        b.word(false, false);
        assert_eq!(b.cursor.col, 4);
        let tabs = Buffer::new("a\n\tb\n\tc");
        assert_eq!(tabs.indent, "\t");
    }
}
