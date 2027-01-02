//! Names that are no valid text, as the page gets them. The page is sent text, and a file name
//! need not be any (`a\xffb` on Linux): read as text it is `a\u{FFFD}b`, which may be the name of
//! another file. So the page gets such a name with a NUL at its end, each one in a path, as the
//! page cuts paths up (the folder of a hit). The page shows it as the name, no file system has a file of that name, and every command that gets it back is
//! refused with the reason (`refused`): never the file it looks like.

use coxswain_core::dupes::Report;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `p` as the page gets it.
pub fn path(p: &Path) -> PathBuf {
    if p.to_str().is_some() { p.to_path_buf() } else { p.iter().map(name).collect() }
}

/// The file name `n` as the page gets it.
pub use coxswain_core::fs::marked_name as name;

/// The report without the files and folders whose names are no text: the page could not delete
/// one, and two of them may look the same.
pub fn text_only(mut r: Report) -> Report {
    r.groups.iter_mut().for_each(|g| g.files.retain(|f| f.path.to_str().is_some()));
    r.groups.retain(|g| g.files.len() > 1);
    r.groups.iter_mut().for_each(|g| g.wasted = g.size * (g.files.len() as u64 - 1));
    r.folders.iter_mut().for_each(|g| g.paths.retain(|p| p.to_str().is_some()));
    r.folders.retain(|g| g.paths.len() > 1);
    r.folders.iter_mut().for_each(|g| g.wasted = g.size * (g.paths.len() as u64 - 1));
    r.wasted = r.groups.iter().map(|g| g.wasted).chain(r.folders.iter().map(|g| g.wasted)).sum();
    r
}

/// Whether the last name of `p` is no text.
pub fn odd(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n.to_str().is_none())
}

/// Whether `s` is, or goes through, a name `name` marked.
fn marked(s: &str) -> bool {
    s.contains('\u{FFFD}') && s.split(['/', '\\']).any(|c| c.ends_with('\0'))
}

/// Why the command `cmd` with the arguments `args` is refused: a file it names is known to the
/// page by a changed name only.
pub fn refused(cmd: &str, args: &Value) -> Option<String> {
    let odd = match args {
        // A program would get the name in the line.
        Value::String(s) if marked(s) || (cmd == "run_command" && s.contains('\0')) => s.as_str(),
        Value::Array(a) => return a.iter().find_map(|v| refused(cmd, v)),
        Value::Object(o) => {
            return o.iter().find_map(|(k, v)| match (cmd, k.as_str()) {
                // Where the cursor and the marks go: a row of the listing, found as the page knows it.
                ("tab_list", "focus") | ("tab_find", "name") | ("tab_mark", "op") => None,
                // The file under the other pane's cursor, looked for before it is offered to a preview:
                // a changed name finds none.
                ("preview_event", "other") => None,
                // Only counted, for which actions and hints it has: each of them is refused in turn.
                ("action_menu" | "hint", "cursor") => None,
                // A file's contents may hold anything.
                ("edit_save" | "git_line_history", "text") | ("code_language", "head") => None,
                _ => refused(cmd, &Value::String(k.clone())).or_else(|| refused(cmd, v)),
            });
        }
        _ => return None,
    };
    Some(format!("{}: {}", odd.replace('\0', ""), coxswain_core::t!("err.odd_path")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::ffi::OsStr;
    use serde_json::json;

    #[test]
    fn a_marked_name_is_refused_wherever_it_stands() {
        for args in [
            json!({ "paths": ["/d/ok", "/d/a\u{FFFD}b\0"], "dest": "/e" }),
            json!({ "paths": ["/d/ok"], "dest": "/d/a\u{FFFD}b\0/in" }),
            json!({ "measured": { "/d/a\u{FFFD}b\0": 1 } }),
            json!({ "plan": [{ "from": "a\u{FFFD}b\0", "to": "x" }] }),
        ] {
            let why = refused("copy", &args).unwrap_or_else(|| panic!("{args} let through"));
            assert!(why.contains("a\u{FFFD}b") && !why.contains('\0'), "{why:?}");
        }
        assert!(refused("run_command", &json!({ "cmd": "rm 'a\u{FFFD}b\0' ", "dir": "/d" })).is_some());
        // A file really called so, a file's text, and the cursor's row are not.
        assert_eq!(refused("copy", &json!({ "paths": ["/d/a\u{FFFD}b"], "dest": "/e" })), None);
        assert_eq!(refused("edit_save", &json!({ "path": "/d/a", "text": "\u{FFFD}\0" })), None);
        assert_eq!(refused("tab_list", &json!({ "dir": "/d", "focus": "a\u{FFFD}b\0" })), None);
        assert_eq!(refused("preview_event", &json!({ "id": 1, "event": "tick", "other": "/d/a\u{FFFD}b\0" })), None);
        for cmd in ["action_menu", "hint"] {
            assert_eq!(refused(cmd, &json!({ "subject": {}, "cursor": { "path": "/d/a\u{FFFD}b\0", "is_dir": false } })), None, "{cmd}");
        }
        // Nor is a tab there saved for the next start.
        assert!(refused("save_session", &json!({ "session": { "panes": [{ "tabs": [{ "dir": "/d/a\u{FFFD}b\0/in" }] }] } })).is_some());
        assert!(refused("tab_list", &json!({ "dir": "/d/a\u{FFFD}b\0" })).is_some());
    }

    /// The page cuts and joins paths: what it makes of one that goes through such a name is
    /// refused as long as that name is in it, and what is left without it is the very folder.
    #[cfg(unix)]
    #[test]
    fn what_the_page_cuts_from_a_marked_path_stays_refused() {
        use std::os::unix::ffi::OsStrExt;
        let deep = path(Path::new(OsStr::from_bytes(b"/d/a\xffb/in/x.txt")));
        for a in deep.ancestors() {
            let (cut, below) = (a.to_str().unwrap(), a.starts_with("/d") && a != Path::new("/d"));
            for p in [cut.to_string(), format!("{cut}/new"), format!("{cut}/")] {
                assert_eq!(refused("copy", &json!({ "paths": [p] })).is_some(), below, "{p:?}");
            }
        }
    }
}
