//! The keys of a preview drawn in blocks (`preview`), the same in both apps: F1's "This preview"
//! lists them with the session's buttons. Some keys are the preview's wherever the focus is
//! ([`reserved`]); the others it has only where the focused block uses them ([`taken_by`]), and a
//! button may have those: a press goes to the focused block when it takes the key, else to the
//! button (`docs/plugins/interactive.md`, "The building blocks").

use crate::config::{Key, KeyCode};
use crate::preview::view::Block;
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
const SCOPED: &[&str] = &["s", "/", "n", "Shift+N", "g", "l", "w", "p", "PageUp", "PageDown"];

/// What a key does in the block that has the focus ([`act`]); the apps do it, each with its own
/// cursor, box and screen height. The desktop app's page reads it as JSON (`{"move":[0,1]}`,
/// `"sort"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// The cursor by columns and rows: a list's row, a grid's cell, a picture's part, a button.
    Move(i32, i32),
    /// The cursor by screens of rows, down when positive.
    Screen(i32),
    /// To the first row (`false`) or the last.
    Ends(bool),
    /// A grid's cursor to its edge: -1 the first column or row, 1 the last, 0 where it is.
    Edge(i32, i32),
    /// Long lines sideways, 8 characters a press; on a line with parts to pick, to the next one.
    Side(i32),
    /// A table's columns sideways.
    Column(i32),
    /// Opens a tree's node (`true`), or closes it or goes to its parent.
    Open(bool),
    /// Told to the session.
    Step(crate::preview::Step),
    /// A timeline by screens of steps.
    Steps(i32),
    /// The next tab, or the one before; past the last comes the first.
    Tab(i32),
    Pick,
    Sort,
    Filter,
    /// The next hit, or the one before.
    Hit(i32),
    Goto,
    Numbers,
    Wrap,
    Pager,
}

/// What `key` does in `block`; `None` when the block has no use for it.
pub fn act(block: &Block, key: &Key) -> Option<Act> {
    use crate::preview::Step;
    use KeyCode::*;
    let letter = match key.code {
        Char(c) if !key.ctrl && !key.alt => Some(c),
        Char(_) => return None,
        _ => None,
    };
    let row = match key.code {
        Up => Some(Act::Move(0, -1)),
        Down => Some(Act::Move(0, 1)),
        PageUp => Some(Act::Screen(-1)),
        PageDown => Some(Act::Screen(1)),
        Home => Some(Act::Ends(false)),
        End => Some(Act::Ends(true)),
        _ => None,
    };
    // Left and up, right and down: the one before and the one after.
    let by = match key.code {
        Left | Up => Some(-1),
        Right | Down => Some(1),
        _ => None,
    };
    let sideways = by.filter(|_| matches!(key.code, Left | Right));
    let step = |s| Some(Act::Step(s));
    let hit = Act::Hit(if key.shift { -1 } else { 1 });
    match block {
        Block::Text { .. } => match letter {
            Some('g') => Some(Act::Goto),
            Some('l') => Some(Act::Numbers),
            Some('w') => Some(Act::Wrap),
            Some('p') => Some(Act::Pager),
            Some('/') => Some(Act::Filter),
            Some('n') => Some(hit),
            Some(_) => None,
            None if key.code == Enter => Some(Act::Pick),
            None => sideways.map(Act::Side).or(row),
        },
        Block::Bytes { .. } => sideways.map(Act::Side).or(row),
        Block::Table { columns, query, .. } => match letter {
            Some('s') if !columns.is_empty() => Some(Act::Sort),
            Some('/') if query.is_some() => Some(Act::Filter),
            Some('n') if query.is_some() => Some(hit),
            Some(_) => None,
            None if key.code == Enter => Some(Act::Pick),
            None => sideways.map(Act::Column).or(row),
        },
        Block::Tree { columns, .. } => match letter {
            Some('s') if !columns.is_empty() => Some(Act::Sort),
            Some(_) => None,
            None if key.code == Enter => Some(Act::Pick),
            None => sideways.map(|n| Act::Open(n > 0)).or(row),
        },
        Block::Pager { .. } => match key.code {
            Left | Up | PageUp => step(Step::By(-1)),
            Right | Down | PageDown => step(Step::By(1)),
            Home => step(Step::First),
            End => step(Step::Last),
            Enter => Some(Act::Pick),
            _ => None,
        },
        Block::Timeline { .. } => match key.code {
            Left | Up => step(Step::By(-1)),
            Right | Down => step(Step::By(1)),
            PageUp => Some(Act::Steps(-1)),
            PageDown => Some(Act::Steps(1)),
            Home => step(Step::First),
            End => step(Step::Last),
            Enter => Some(Act::Pick),
            _ => None,
        },
        // A board that steps: the arrows walk the game, up and down to another variation.
        Block::Grid { steps: true, .. } => match key.code {
            Left => step(Step::By(-1)),
            Right => step(Step::By(1)),
            Up => step(Step::Aside(-1)),
            Down => step(Step::Aside(1)),
            Home => step(Step::First),
            End => step(Step::Last),
            Enter => Some(Act::Pick),
            _ => None,
        },
        Block::Grid { .. } => match key.code {
            Left => Some(Act::Move(-1, 0)),
            Right => Some(Act::Move(1, 0)),
            Up | Down => row,
            Home => Some(Act::Edge(-1, 0)),
            End => Some(Act::Edge(1, 0)),
            PageUp => Some(Act::Edge(0, -1)),
            PageDown => Some(Act::Edge(0, 1)),
            Enter => Some(Act::Pick),
            _ => None,
        },
        Block::Picture { regions, .. } if !regions.is_empty() => match key.code {
            Enter => Some(Act::Pick),
            _ => by.map(|n| Act::Move(n, 0)),
        },
        Block::Buttons { .. } | Block::Choice { .. } => match key.code {
            Enter => Some(Act::Pick),
            Home => Some(Act::Ends(false)),
            End => Some(Act::Ends(true)),
            _ => by.map(|n| Act::Move(n, 0)),
        },
        Block::Tabs { .. } => sideways.map(Act::Tab),
        _ => None,
    }
}

/// Every key `block` uses, as the apps write keys, with what it does: the desktop app's page
/// gets it with the block.
pub fn acts(block: &Block) -> Vec<(&'static str, Act)> {
    static WRITTEN: std::sync::LazyLock<Vec<(&str, Key)>> = std::sync::LazyLock::new(|| {
        let shifted = ["Shift+S", "Shift+G", "Shift+L", "Shift+W", "Shift+P"];
        let always = ["Up", "Down", "Left", "Right", "Home", "End", "Enter"];
        SCOPED.iter().copied().chain(shifted).chain(always).filter_map(|k| Some((k, k.parse().ok()?))).collect()
    });
    WRITTEN.iter().filter_map(|(k, key)| Some((*k, act(block, key)?))).collect()
}

/// Whether the focused block `block` takes `key`, so a press of it goes to the block and not to
/// a button with that key: the [`reserved`] keys, and those it uses ([`act`]); a grid leaves
/// Page Up and Down to a button that has them.
pub fn taken_by(block: &Block, key: &Key) -> bool {
    if reserved(key) {
        return true;
    }
    !key.ctrl && !key.alt && !matches!(block, Block::Grid { .. }) && act(block, key).is_some()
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

    /// The keys the two apps had each of their own (#1827): one table now.
    #[test]
    fn keys_follow_the_focused_block() {
        use crate::preview::{Count, Step};
        let does = |b: &Block, k: &str| act(b, &k.parse().unwrap());
        let n = Count::Exact(10);
        let grid = |steps| Block::Grid { points: false, steps, columns: 8, rows: 8, cells: vec![], column_labels: vec![], row_labels: vec![], arrows: vec![] };
        let (board, game) = (grid(false), grid(true));
        let text = Block::Text { count: n, language: String::new(), wrap: false, header: None };
        let bytes = Block::Bytes { file: 0, start: 0, end: 64 };
        let table = |query: Option<&str>| Block::Table { columns: vec!["Name".into(), "Fuel".into()], count: n, sorted: None, query: query.map(Into::into) };
        let tree = Block::Tree { columns: vec![], count: n, sorted: None };
        let picture = |parts| Block::Picture { width: 9, height: 9, source: None, alt: String::new(), regions: vec![Default::default(); parts] };
        assert_eq!(does(&board, "Left"), Some(Act::Move(-1, 0)));
        assert_eq!((does(&board, "End"), does(&board, "PageUp")), (Some(Act::Edge(1, 0)), Some(Act::Edge(0, -1))));
        assert_eq!((does(&game, "Left"), does(&game, "Down")), (Some(Act::Step(Step::By(-1))), Some(Act::Step(Step::Aside(1)))));
        assert_eq!((does(&game, "End"), does(&game, "PageUp")), (Some(Act::Step(Step::Last)), None));
        assert_eq!((does(&tree, "Down"), does(&tree, "Right"), does(&tree, "s")), (Some(Act::Move(0, 1)), Some(Act::Open(true)), None));
        assert_eq!((does(&table(None), "Right"), does(&table(None), "s")), (Some(Act::Column(1)), Some(Act::Sort)));
        assert_eq!((does(&table(None), "/"), does(&table(None), "n")), (None, None), "no query, no filter");
        assert_eq!((does(&table(Some("")), "/"), does(&table(Some("")), "Shift+N")), (Some(Act::Filter), Some(Act::Hit(-1))));
        assert_eq!((does(&text, "Right"), does(&text, "w"), does(&text, "G"), does(&text, "s")), (Some(Act::Side(1)), Some(Act::Wrap), Some(Act::Goto), None));
        assert_eq!((does(&bytes, "Left"), does(&bytes, "w"), does(&bytes, "Enter")), (Some(Act::Side(-1)), None, None));
        assert_eq!(does(&Block::Pager { count: n, current: 0 }, "Down"), Some(Act::Step(Step::By(1))));
        assert_eq!(does(&Block::Timeline { count: n, current: 0 }, "PageDown"), Some(Act::Steps(1)));
        assert_eq!((does(&picture(2), "Up"), does(&picture(0), "Up")), (Some(Act::Move(-1, 0)), None));
        assert_eq!((does(&text, "ctrl+g"), does(&text, "alt+n")), (None, None));
        // As the page reads them.
        assert_eq!(serde_json::json!(acts(&table(None))), serde_json::json!([["s", "sort"], ["PageUp", {"screen": -1}], ["PageDown", {"screen": 1}], ["Shift+S", "sort"], ["Up", {"move": [0, -1]}], ["Down", {"move": [0, 1]}], ["Left", {"column": -1}], ["Right", {"column": 1}], ["Home", {"ends": false}], ["End", {"ends": true}], ["Enter", "pick"]]));
        assert_eq!(serde_json::json!([Step::First, Step::By(-1)]), serde_json::json!(["first", {"by": -1}]));
    }

    #[test]
    fn a_block_takes_its_keys_only_where_it_uses_them() {
        use crate::preview::Count;
        let k = |s: &str| s.parse::<Key>().unwrap();
        let text = Block::Text { count: Count::Exact(10), language: String::new(), wrap: false, header: None };
        let table = |query: Option<&str>| Block::Table { columns: vec!["Name".into()], count: Count::Exact(3), sorted: None, query: query.map(Into::into) };
        let grid = Block::Grid { points: false, steps: false, columns: 8, rows: 8, cells: vec![], column_labels: vec![], row_labels: vec![], arrows: vec![] };
        let buttons = Block::Buttons { buttons: vec![] };
        for key in ["g", "l", "w", "p", "/", "n", "N", "pgup", "pgdn"] {
            assert!(taken_by(&text, &k(key)), "{key}");
        }
        assert!(!taken_by(&text, &k("s")) && !taken_by(&text, &k("ctrl+g")));
        assert!(taken_by(&table(None), &k("s")) && !taken_by(&table(None), &k("/")) && !taken_by(&table(None), &k("n")));
        assert!(taken_by(&table(Some("")), &k("/")) && taken_by(&table(Some("")), &k("N")) && !taken_by(&table(Some("")), &k("g")));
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
