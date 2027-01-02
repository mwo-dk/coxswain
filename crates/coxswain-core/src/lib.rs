//! Coxswain core: everything that is not UI, shared by the TUI and the GUI.

pub mod archive;
mod archive_cab;
mod archive_quantum;
mod archive_ro;
#[cfg(feature = "games")]
pub mod backgammon;
pub mod attrs;
pub mod bin;
pub mod answer;
pub mod ask;
pub mod blame;
pub mod bom;
pub mod branches;
#[cfg(feature = "games")]
pub mod bridge;
mod bytes;
pub mod checksum;
#[cfg(feature = "games")]
pub mod chess;
#[cfg(not(feature = "games"))]
#[path = "off/chess.rs"]
pub mod chess;
pub mod bsd;
mod busy;
pub mod chat;
pub mod chat_hub;
pub mod hub_models;
mod gguf_tokenizer;
pub mod cloud;
pub mod compare;
pub mod clouds;
pub mod code;
pub mod collate;
pub mod config;
pub mod container_image;
pub mod dbf;
#[cfg(feature = "games")]
pub mod draughts;
pub mod dirs;
pub mod disk;
pub mod disk_image;
pub mod drag;
pub mod dupes;
pub mod edit;
pub mod enter;
pub mod entry_file;
pub mod ebook;
pub mod convert;
pub mod export;
pub mod extract;
pub mod facts;
pub mod features;
pub mod find;
pub mod flags;
pub mod clock;
pub mod fs;
pub mod gentle;
#[cfg(feature = "geodata")]
pub mod geo;
#[cfg(not(feature = "geodata"))]
#[path = "off/geo.rs"]
pub mod geo;
pub mod git;
pub mod git_config;
#[cfg(feature = "games")]
pub mod go;
pub mod graph;
pub mod guide;
pub mod handoff;
pub mod health;
pub mod helper;
pub mod history;
pub mod i18n;
pub mod images;
pub mod latex;
pub mod local_models;
pub mod logs;
pub mod long_files;
pub mod icons;
pub mod index;
#[cfg(feature = "kicad")]
pub mod kicad;
#[cfg(not(feature = "kicad"))]
#[path = "off/kicad.rs"]
pub mod kicad;
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
mod kq;
pub mod machine;
pub mod manual;
pub mod meaning;
pub mod media;
pub mod menu;
pub mod menu_rule;
pub mod migrate;
pub mod mosaic;
pub mod models;
pub mod movie_refs;
pub mod music;
#[cfg(feature = "neural_networks")]
pub mod neural;
#[cfg(not(feature = "neural_networks"))]
#[path = "off/neural.rs"]
pub mod neural;
pub mod notices;
pub(crate) mod secret_env;
pub mod tips;
pub mod panel_tabs;
pub mod pick;
pub mod pictures;
pub mod pinned;
#[cfg(feature = "plugins")]
pub mod plugins;
// Public for the fuzz target alone, which `facts` would hide a panic from.
#[cfg(feature = "media")]
#[doc(hidden)]
pub mod photo_exif;
#[cfg(any(target_os = "illumos", target_os = "solaris"))]
mod ports;
pub mod preview;
pub mod preview_keys;
pub mod preview_tools;
mod process_limits;
pub mod provenance;
pub mod remote;
pub mod rename;
pub mod replace;
#[cfg(feature = "openscad")]
pub mod scad;
#[cfg(not(feature = "openscad"))]
#[path = "off/scad.rs"]
pub mod scad;
pub mod split;
pub mod searchable;
pub mod service;
pub mod settings;
pub mod setup;
#[cfg(feature = "games")]
pub mod shogi;
pub mod sizes;
pub mod space;
pub mod sql;
pub mod spill;
pub mod state;
mod stop;
pub mod storage;
pub mod store;
pub mod structured;
pub mod terminals;
mod tar_index;
pub mod termux;
pub mod tools;
pub mod transcribe;
pub mod undo;
pub mod update;
pub mod user_menu;
pub mod vcs;
pub mod wc;
pub mod modules;
pub mod view;
pub mod viewers;
pub mod viruses;
pub mod work;
#[cfg(any(all(unix, not(any(target_os = "macos", target_os = "ios"))), all(test, unix)))]
mod xdg_trash;
mod os_bin;
#[cfg(feature = "games")]
pub mod xiangqi;
pub mod zfs;
mod seven_list;
mod zip_dir;

/// Whether `c` shows nothing of its own, so text holding it may not read as it is: controls
/// (Cc), format characters (Cf: zero-width ones, the byte-order mark, bidi marks, embeddings,
/// overrides and isolates, the soft hyphen), the line and paragraph separators (Zl, Zp), private
/// use (Co), Unicode tags (U+E0000–E007F), spaces other than the plain one (Zs), variation
/// selectors and the Hangul fillers. One list for every place that must not let such a
/// character hide something: Ask's sources and answers (`meaning`), the user menu's dialog
/// (`menu_rule::visible`).
pub fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}' | '\u{034F}' | '\u{0600}'..='\u{0605}' | '\u{061C}' | '\u{06DD}' | '\u{070F}' | '\u{0890}'..='\u{0891}' | '\u{08E2}' | '\u{115F}'..='\u{1160}' | '\u{17B4}'..='\u{17B5}' | '\u{2800}' | '\u{1D159}'
                | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
                | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}' | '\u{110BD}' | '\u{110CD}' | '\u{13430}'..='\u{1343F}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}' | '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}'
        )
        || (c.is_whitespace() && c != ' ' && !c.is_ascii())
}

/// The time limit for a test that guards against a hang or a blow-up (a crafted input that must
/// not take minutes), and for a test's wait for what a thread does: `normal` in a release build,
/// ten times it and at least two minutes in a debug build, and twice that again on a slow
/// machine: with `COXSWAIN_SLOW_CI=1` (the virtual machines in CI) and on the BSDs and illumos,
/// which are tested in virtual machines 5-10 times slower than Linux. Every time limit in a test
/// goes through here, so all scale alike; a limit only ever guards against a hang, whose bad
/// path is hours. What must be quick by a smaller margin is proved without a clock: by counting
/// the work, by the state the code is in, or against a good input timed on the same machine
/// (`assert_costs_at_most`).
#[cfg(any(test, feature = "test-helpers"))]
#[doc(hidden)]
pub fn test_limit(normal: std::time::Duration) -> std::time::Duration {
    let limit = if cfg!(debug_assertions) {
        (normal * 10).max(std::time::Duration::from_secs(120))
    } else {
        normal
    };
    if slow_test_machine() {
        limit * 2
    } else {
        limit
    }
}

/// A private copy of the running test program, for a test that runs it again as a child. A
/// rebuild in the same target folder replaces the original while tests run (the path then names
/// a deleted file); the copy stays. It lies in a folder made beside it for it alone (`create_dir` never
/// takes one that is there, a planted link included), a hard link when the file system allows,
/// else a copy; folder and file are removed on drop.
#[cfg(any(test, feature = "test-helpers"))]
#[doc(hidden)]
pub struct TestProgram(std::path::PathBuf, std::path::PathBuf);

#[cfg(any(test, feature = "test-helpers"))]
impl TestProgram {
    pub fn new() -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let exe = std::env::current_exe().unwrap();
        let dir = loop {
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // Beside the original: the same volume (a hard link works), and the file keeps its
            // name, which names the test home (`dirs`) the child shares with its parent.
            let dir = exe.parent().unwrap().join(format!("testprog-{}-{n}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{}: {e}", dir.display()),
            }
        };
        #[cfg(unix)]
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let to = dir.join(exe.file_name().unwrap());
        if std::fs::hard_link(&exe, &to).is_err() {
            test_copy(&exe, &to);
        }
        Self(dir, to)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.1
    }
}

#[cfg(any(test, feature = "test-helpers"))]
impl Drop for TestProgram {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes `text` to `path`, runnable, for a test to run at once. Another process writes it: a
/// child that another test forks while this process holds the file open for writing keeps it
/// open until its exec, and running it meanwhile fails with "Text file busy" (ETXTBSY).
#[cfg(all(unix, any(test, feature = "test-helpers")))]
#[doc(hidden)]
pub fn test_script(path: &std::path::Path, text: impl AsRef<[u8]>) {
    use std::io::Write;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin.take().unwrap().write_all(text.as_ref()).unwrap();
    assert!(sh.wait().unwrap().success(), "{path:?} not written");
}

/// `test_script` for a program already there: on Unix `cp` copies it, so this process never
/// holds the copy open for writing.
#[cfg(any(test, feature = "test-helpers"))]
#[doc(hidden)]
pub fn test_copy(from: &std::path::Path, to: &std::path::Path) {
    #[cfg(unix)]
    assert!(std::process::Command::new("cp").arg(from).arg(to).status().unwrap().success(), "{to:?} not copied");
    #[cfg(not(unix))]
    std::fs::copy(from, to).unwrap();
}

/// Whether the tests run on a slow machine: `COXSWAIN_SLOW_CI=1`, or a BSD or illumos.
#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn slow_test_machine() -> bool {
    cfg!(any(
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "illumos",
        target_os = "solaris"
    )) || std::env::var_os("COXSWAIN_SLOW_CI").is_some_and(|v| v == "1")
}

/// That `bad` (a crafted input) costs at most `times` what `good` (a plain one of the same
/// size) does, or that work grows no faster than it should (`good` at size n, `bad` at 8n and
/// `times` 32: linear work takes 8 times as long, and more where it no longer fits the
/// processor's cache; quadratic 64):
/// both timed here and now, so a slow or busy machine slows both alike and only the ratio
/// counts. Busy moments only ever add time, so each is tried again, up to five times, and the
/// least time of each is compared. Each should take some milliseconds at least, to be measured.
/// `times` may be a fraction: the speed gate's tripwire allows a migrated preview 1.25 times the
/// old one's (`tests/preview_speed.rs`).
#[cfg(any(test, feature = "test-helpers"))]
#[doc(hidden)]
pub fn assert_costs_at_most(times: impl Into<f64>, mut good: impl FnMut(), mut bad: impl FnMut()) {
    let times = times.into();
    let time = |f: &mut dyn FnMut()| {
        let t = std::time::Instant::now();
        f();
        t.elapsed()
    };
    let (mut g, mut b) = (std::time::Duration::MAX, std::time::Duration::MAX);
    for _ in 0..5 {
        g = g.min(time(&mut good));
        b = b.min(time(&mut bad));
        if b.as_secs_f64() <= g.as_secs_f64() * times {
            return;
        }
    }
    panic!("{b:?} against {g:?}: more than {times} times as long");
}

/// The watcher for folders: kqueue folder by folder on the BSDs (`kq`), event ports on illumos
/// (`ports`), notify's elsewhere.
#[cfg(any(target_os = "illumos", target_os = "solaris"))]
pub type DirWatcher = ports::PortWatcher;
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
pub type DirWatcher = kq::KqueueWatcher;
#[cfg(not(any(
    target_os = "illumos",
    target_os = "solaris",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
pub type DirWatcher = notify::RecommendedWatcher;

/// A watched folder changed (or is gone): the event names the folder, and an entry in it, so that
/// the index, which reads again the folders changed entries are in, reads this one.
#[cfg(any(
    target_os = "illumos",
    target_os = "solaris",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
fn folder_event(dir: &std::path::Path, gone: bool) -> notify::Event {
    use notify::event::{EventKind, ModifyKind, RemoveKind};
    let mut e = notify::Event::new(if gone {
        EventKind::Remove(RemoveKind::Folder)
    } else {
        EventKind::Modify(ModifyKind::Any)
    })
    .add_path(dir.to_path_buf());
    if let Some(first) = std::fs::read_dir(dir)
        .ok()
        .and_then(|mut rd| rd.next())
        .and_then(Result::ok)
    {
        e = e.add_path(first.path());
    }
    e
}

thread_local! {
    static QUIET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What `work` (a reader of someone else's file) gives; none when it panics. The panic hook is
/// not called for that: the terminal app's would give the terminal back as the program ended.
pub(crate) fn unpanicked<T>(work: impl FnOnce() -> T) -> Option<T> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let loud = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            if !QUIET.get() {
                loud(panic);
            }
        }));
    });
    let before = QUIET.replace(true);
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    QUIET.set(before);
    got.ok()
}

#[cfg(test)]
mod unpanicked_tests {
    #[test]
    fn a_reader_that_panics_gives_nothing() {
        assert_eq!(super::unpanicked(|| 7), Some(7));
        assert_eq!(super::unpanicked(|| -> u8 { panic!("a damaged file") }), None);
        assert!(!super::QUIET.get(), "a later panic is told again");
    }
}
