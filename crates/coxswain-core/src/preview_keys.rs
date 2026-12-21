//! The keys of a preview drawn in blocks (`preview`), the same in both apps: F1's "This preview"
//! lists them with the session's buttons. Some keys are the preview's wherever the focus is
//! ([`reserved`]); the others it has only where the focused block uses them ([`taken_by`]), and a
//! button may have those: a press goes to the focused block when it takes the key, else to the
//! button (`docs/plugins/interactive.md`, "The building blocks").

use crate::config::{Key, KeyCode};
use crate::preview::Block;
use crate::t;

/// The keys every preview in blocks has: as written on the keyboard, and the locale key of what
/// they do.
pub const KEYS: &[(&str, &str)] = &[
    ("Tab", "preview.key.next_block"),
    ("Shift+Tab", "preview.key.previous_block"),
    ("↑ ↓ ← →", "preview.key.move"),
    // In a table ← → scroll sideways by a column (#1561); listed of its own so it is not hidden.
    ("← →", "preview.key.columns"),
    ("PgUp PgDn", "preview.key.page"),
    ("Home End", "preview.key.ends"),
    ("Enter", "preview.key.pick"),
    ("S", "preview.key.sort"),
    ("/", "preview.key.filter"),
    ("N  Shift+N", "preview.key.hits"),
    ("Esc", "preview.key.close"),
    // No key: the line that says which keys a button may share with a block.
    ("", "preview.key.scoped"),
];

/// The keys of a `text` block, as the built-in viewer has them: a part of a line to pick (a
/// log's value, a fold's marker: Enter chooses it, ← → move, Enter again picks it), go to a line,
/// line numbers and wrapping on and off, long lines scrolled sideways (← →, #1571), the file in
/// the user's pager. Editing the file is the app's Edit key
/// (`EDIT`).
pub const TEXT_KEYS: &[(&str, &str)] = &[
    ("Enter", "preview.key.span"),
    ("G", "viewer.go_to_line"),
    ("L", "preview.key.numbers"),
    ("W", "preview.key.wrap"),
    ("← →", "preview.key.sideways"),
    ("P", "preview.key.pager"),
];

/// What the app's Edit key does in a preview whose file is one on disk.
pub const EDIT: &str = "preview.key.edit";

/// The keys and what they do, in the user's language.
pub fn keys() -> Vec<(&'static str, String)> {
    KEYS.iter().map(|(k, what)| (*k, t!(*what))).collect()
}

/// The `text` block's keys and what they do, in the user's language.
pub fn text_keys() -> Vec<(&'static str, String)> {
    TEXT_KEYS.iter().map(|(k, what)| (*k, t!(*what))).collect()
}

/// Whether a preview in blocks keeps `key` whatever has the focus, so a button cannot have it
/// (Esc aside: [`usable`]).
pub fn reserved(key: &Key) -> bool {
    // With Ctrl or Alt only Tab, Enter and Esc stay the preview's: Ctrl+Right is free.
    let plain = !key.ctrl && !key.alt;
    match key.code {
        KeyCode::Tab | KeyCode::Enter | KeyCode::Esc | KeyCode::Backspace => true,
        KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => plain,
        KeyCode::Home | KeyCode::End => plain,
        // The function keys and the menu key are the app's (F1, F9, Shift+F10, F10 and the
        // rest of the key bar): a button that took one would show a key that never reaches it.
        KeyCode::F(_) | KeyCode::Menu => true,
        _ => false,
    }
}

/// The keys a block has only where it uses them ([`taken_by`]), as the apps write keys; a button
/// may have any of them.
pub const SCOPED: &[&str] = &["s", "/", "n", "Shift+N", "g", "l", "w", "p", "PageUp", "PageDown"];

/// Whether the focused block `block` takes `key`, so a press of it goes to the block and not to
/// a button with that key: the [`reserved`] keys; **g**, **l**, **w** and **p** in a `text`
/// block; **s** in a table or tree with columns; **/** and **n** in a text block and a table
/// with a query; Page Up and Down in a block that scrolls or steps (not a grid).
pub fn taken_by(block: &Block, key: &Key) -> bool {
    if reserved(key) {
        return true;
    }
    if key.ctrl || key.alt {
        return false;
    }
    match (block, key.code) {
        (Block::Text { .. }, KeyCode::Char('g' | 'l' | 'w' | 'p' | '/' | 'n')) => true,
        (Block::Table { columns, .. } | Block::Tree { columns, .. }, KeyCode::Char('s')) => !columns.is_empty(),
        (Block::Table { query, .. }, KeyCode::Char('/' | 'n')) => query.is_some(),
        (Block::Text { .. } | Block::Bytes { .. } | Block::Table { .. } | Block::Tree { .. } | Block::Pager { .. } | Block::Timeline { .. }, KeyCode::PageUp | KeyCode::PageDown) => true,
        _ => false,
    }
}

/// Plain Esc, which a built-in preview's button may have to go back.
pub fn is_esc(key: &Key) -> bool {
    key.code == KeyCode::Esc && !key.ctrl && !key.alt && !key.shift
}

/// Ctrl+S, which saves a change a preview proposes (as F2 does, which no button has either): no
/// button's, or the press that proposes a change and one more, or a key held, would save it
/// unread (#1510). Not [`reserved`]: the preview itself does nothing with it.
pub fn saves(key: &Key) -> bool {
    key.ctrl && !key.alt && matches!(key.code, KeyCode::Char('s' | 'S'))
}

/// Whether a button may have `key`: none the preview always keeps, nor Ctrl+S ([`saves`]), except Esc for a built-in
/// session's button (`built_in`), which Esc then presses instead of closing (*Games*, back to
/// the table). A plugin's button never has Esc: a plugin cannot keep the user in its view.
pub fn usable(key: &Key, built_in: bool) -> bool {
    !(reserved(key) || saves(key)) || (built_in && is_esc(key))
}

/// A button's label as both apps show it: with the plugin's name first, so a plugin's button
/// cannot pass for one of Coxswain's own commands; a built-in preview's as it is.
pub fn button_label(plugin: Option<&str>, label: &str) -> String {
    match plugin {
        Some(name) => t!("preview.by", "name" => name, "label" => label),
        None => label.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_previews_own_keys_are_taken_and_others_are_free() {
        for k in ["tab", "shift+tab", "enter", "esc", "up", "home", "f1", "f9", "shift+f10", "f5"] {
            assert!(reserved(&k.parse().unwrap()), "{k}");
        }
        for k in ["m", "ctrl+s", "alt+n", "ctrl+right", "s", "/", "n", "N", "g", "l", "w", "p", "pgup", "pgdn"] {
            assert!(!reserved(&k.parse().unwrap()), "{k}");
        }
        assert_eq!(keys().len(), KEYS.len());
        assert!(text_keys().iter().chain([("", t!(EDIT))].iter()).all(|(_, w)| !w.starts_with("preview.") && !w.starts_with("viewer.")));
        assert!(keys().iter().all(|(_, w)| !w.starts_with("preview.")));
        assert!(button_label(Some("Rocket"), "Refuel").contains("Rocket"));
        assert_eq!(button_label(None, "Refuel"), "Refuel");
    }

    #[test]
    fn a_block_takes_its_keys_only_where_it_uses_them() {
        use crate::preview::{Count, GridKeys, GridOn};
        let k = |s: &str| s.parse::<Key>().unwrap();
        let text = Block::Text { lines: Count::Exact(10), language: 0, wrap: false, header: None };
        let table = |query| Block::Table { columns: 0..2, rows: Count::Exact(3), sorted: None, query };
        let grid = Block::Grid { on: GridOn::Cells, keys: GridKeys::Cursor, columns: 8, rows: 8, cells: 0..0, column_labels: 0..0, row_labels: 0..0, arrows: 0..0 };
        let buttons = Block::Buttons { buttons: 0..0 };
        for key in ["g", "l", "w", "p", "/", "n", "N", "pgup", "pgdn"] {
            assert!(taken_by(&text, &k(key)), "{key}");
        }
        assert!(!taken_by(&text, &k("s")) && !taken_by(&text, &k("ctrl+g")));
        assert!(taken_by(&table(None), &k("s")) && !taken_by(&table(None), &k("/")) && !taken_by(&table(None), &k("n")));
        assert!(taken_by(&table(Some(0)), &k("/")) && taken_by(&table(Some(0)), &k("N")) && !taken_by(&table(Some(0)), &k("g")));
        for b in [&grid, &buttons] {
            for key in SCOPED {
                assert!(!taken_by(b, &k(key)), "{key}");
            }
            // The always reserved stay the preview's.
            for key in ["tab", "enter", "esc", "left", "home", "f1"] {
                assert!(taken_by(b, &k(key)), "{key}");
            }
        }
        // Every scoped key is one a button may have, written as the apps write it.
        for key in SCOPED {
            assert!(usable(&k(key), false), "{key}");
            assert_eq!(k(key).to_string(), *key);
        }
        // Esc only for a built-in preview's button.
        assert!(usable(&k("esc"), true) && !usable(&k("esc"), false) && !usable(&k("shift+esc"), true));
        assert!(!usable(&k("tab"), true) && !usable(&k("f1"), true));
        // Ctrl+S saves a proposed change: no button has it, so none proposes with the key that
        // saves (#1510). The app's own use of it is as it was: it is not the preview's.
        for b in [true, false] {
            assert!(!usable(&k("ctrl+s"), b) && !usable(&k("Ctrl+Shift+S"), b) && usable(&k("ctrl+alt+s"), b));
        }
        assert!(!taken_by(&text, &k("ctrl+s")));
    }
}
