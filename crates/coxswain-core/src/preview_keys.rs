//! The keys of a preview drawn in blocks (`preview`), the same in both apps: F1's "This preview"
//! lists them with the session's buttons, and a key a session suggests for a button is used only
//! when it is none of them (`docs/plugins/interactive.md`, "The building blocks").

use crate::config::{Key, KeyCode};
use crate::t;

/// The keys every preview in blocks has: as written on the keyboard, and the locale key of what
/// they do.
pub const KEYS: &[(&str, &str)] = &[
    ("Tab", "preview.key.next_block"),
    ("Shift+Tab", "preview.key.previous_block"),
    ("↑ ↓ ← →", "preview.key.move"),
    ("PgUp PgDn", "preview.key.page"),
    ("Home End", "preview.key.ends"),
    ("Enter", "preview.key.pick"),
    ("S", "preview.key.sort"),
    ("/", "preview.key.filter"),
    ("N  Shift+N", "preview.key.hits"),
    ("Esc", "preview.key.close"),
];

/// The keys and what they do, in the user's language.
pub fn keys() -> Vec<(&'static str, String)> {
    KEYS.iter().map(|(k, what)| (*k, t!(*what))).collect()
}

/// Whether a preview in blocks uses `key` itself, so a button cannot have it.
pub fn reserved(key: &Key) -> bool {
    // With Ctrl or Alt only Tab, Enter and Esc stay the preview's: Ctrl+Right is free.
    let plain = !key.ctrl && !key.alt;
    match key.code {
        KeyCode::Tab | KeyCode::Enter | KeyCode::Esc | KeyCode::Backspace => true,
        KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => plain,
        KeyCode::PageUp | KeyCode::PageDown | KeyCode::Home | KeyCode::End => plain,
        KeyCode::Char('s' | '/' | 'n') => plain,
        // The function keys and the menu key are the app's (F1, F9, Shift+F10, F10 and the
        // rest of the key bar): a button that took one would show a key that never reaches it.
        KeyCode::F(_) | KeyCode::Menu => true,
        _ => false,
    }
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
        for k in ["tab", "shift+tab", "enter", "esc", "up", "pgdn", "home", "s", "/", "n", "N", "f1", "f9", "shift+f10", "f5"] {
            assert!(reserved(&k.parse().unwrap()), "{k}");
        }
        for k in ["m", "ctrl+s", "alt+n", "ctrl+right"] {
            assert!(!reserved(&k.parse().unwrap()), "{k}");
        }
        assert_eq!(keys().len(), KEYS.len());
        assert!(keys().iter().all(|(_, w)| !w.starts_with("preview.")));
        assert!(button_label(Some("Rocket"), "Refuel").contains("Rocket"));
        assert_eq!(button_label(None, "Refuel"), "Refuel");
    }
}
