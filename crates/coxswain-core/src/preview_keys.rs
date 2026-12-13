//! The keys of a preview drawn in blocks (`docs/plugins/interactive.md`, "Pick and ask"), the
//! same in both apps: each app turns its key into the name [`Key`] writes ("Left",
//! "Shift+Tab"), asks [`act`] what it does in the block that has the focus, and lists [`help`]
//! in F1's "This preview". A key a preview's button suggests is used only when [`usable`] says
//! it is free there.

use crate::config::{Key, KeyCode};
use crate::preview::Step;

/// What kind of block has the focus, as far as keys go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focused {
    /// A grid: the arrows move its cursor.
    Grid,
    /// A pager: the arrows and Page Up / Page Down turn its pages.
    Pager,
    /// A timeline: the arrows step it, Page Up / Page Down by ten.
    Timeline,
    /// Lines, rows or a tree: the arrows move the cursor, the page keys by a screen.
    List,
    /// Anything else (fields, buttons, a picture).
    Other,
}

/// What a key does in a preview drawn in blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Tab (forward) or Shift+Tab: the focus to the next or the previous block.
    Focus(bool),
    /// Enter: pick the thing under the cursor.
    Pick,
    /// Esc: no answer to the view's question.
    Cancel,
    /// Move the cursor of a grid or a list: columns, rows.
    Move(i32, i32),
    /// Move a list's cursor by screens.
    Screen(i32),
    /// To the first or the last thing of a list.
    Ends(bool),
    /// Right or Left in a list: open or close the tree node under the cursor.
    Open(bool),
    /// Step a timeline or a pager.
    Step(Step),
}

/// How many steps of a timeline Page Up and Page Down take.
pub const TIMELINE_PAGE: i64 = 10;

/// What `key` (as [`Key`] writes it) does with `on` focused; none when the preview leaves it
/// to the app or to a button.
pub fn act(key: &str, on: Focused) -> Option<Act> {
    let k: Key = key.parse().ok()?;
    if k.ctrl || k.alt {
        return None;
    }
    let steps = matches!(on, Focused::Pager | Focused::Timeline);
    let page = if on == Focused::Timeline { TIMELINE_PAGE } else { 1 };
    Some(match (k.code, k.shift) {
        (KeyCode::Tab, shift) => Act::Focus(!shift),
        (_, true) => return None,
        (KeyCode::Enter, _) => Act::Pick,
        (KeyCode::Esc, _) => Act::Cancel,
        (KeyCode::Left | KeyCode::Up, _) if steps => Act::Step(Step::By(-1)),
        (KeyCode::Right | KeyCode::Down, _) if steps => Act::Step(Step::By(1)),
        (KeyCode::Home, _) if steps => Act::Step(Step::First),
        (KeyCode::End, _) if steps => Act::Step(Step::Last),
        (KeyCode::PageUp, _) if steps => Act::Step(Step::By(-page)),
        (KeyCode::PageDown, _) if steps => Act::Step(Step::By(page)),
        (KeyCode::Left, _) if on == Focused::Grid => Act::Move(-1, 0),
        (KeyCode::Right, _) if on == Focused::Grid => Act::Move(1, 0),
        (KeyCode::Up, _) if matches!(on, Focused::Grid | Focused::List) => Act::Move(0, -1),
        (KeyCode::Down, _) if matches!(on, Focused::Grid | Focused::List) => Act::Move(0, 1),
        (KeyCode::Right, _) if on == Focused::List => Act::Open(true),
        (KeyCode::Left, _) if on == Focused::List => Act::Open(false),
        (KeyCode::PageUp, _) if on == Focused::List => Act::Screen(-1),
        (KeyCode::PageDown, _) if on == Focused::List => Act::Screen(1),
        (KeyCode::Home, _) if on == Focused::List => Act::Ends(false),
        (KeyCode::End, _) if on == Focused::List => Act::Ends(true),
        _ => return None,
    })
}

/// A key a preview's button suggests, written as the apps write keys, when it is free in the
/// preview: not one of the preview's own keys, a function key, Space, or the copying and
/// selecting both apps keep for themselves. None when it is taken or no key.
pub fn usable(suggested: &str) -> Option<String> {
    let k: Key = suggested.parse().ok()?;
    let own = [
        Focused::Grid,
        Focused::Pager,
        Focused::Timeline,
        Focused::List,
    ];
    let written = k.to_string();
    let taken = matches!(
        k.code,
        KeyCode::F(_) | KeyCode::Char(' ') | KeyCode::Menu | KeyCode::Tab | KeyCode::Enter | KeyCode::Esc
    ) || (k.ctrl && matches!(k.code, KeyCode::Char('a' | 'c' | 'x' | 'v' | 'z')))
        || own.iter().any(|&on| act(&written, on).is_some());
    (!taken).then_some(written)
}

/// The preview's own keys for F1's "This preview": the keys, and what they do.
pub fn help() -> Vec<(&'static str, String)> {
    vec![
        ("Tab / Shift+Tab", crate::t!("preview.keys.focus")),
        ("← → ↑ ↓", crate::t!("preview.keys.arrows")),
        ("Home / End", crate::t!("preview.keys.ends")),
        ("PageUp / PageDown", crate::t!("preview.keys.page")),
        ("Enter", crate::t!("preview.keys.pick")),
        ("Esc", crate::t!("preview.keys.esc")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_what_the_focused_block_needs() {
        assert_eq!(act("Tab", Focused::Other), Some(Act::Focus(true)));
        assert_eq!(act("Shift+Tab", Focused::Grid), Some(Act::Focus(false)));
        assert_eq!(act("Left", Focused::Grid), Some(Act::Move(-1, 0)));
        assert_eq!(act("Left", Focused::Timeline), Some(Act::Step(Step::By(-1))));
        assert_eq!(act("PageDown", Focused::Timeline), Some(Act::Step(Step::By(10))));
        assert_eq!(act("PageDown", Focused::Pager), Some(Act::Step(Step::By(1))));
        assert_eq!(act("End", Focused::Pager), Some(Act::Step(Step::Last)));
        assert_eq!(act("Down", Focused::List), Some(Act::Move(0, 1)));
        assert_eq!(act("Left", Focused::List), Some(Act::Open(false)));
        assert_eq!(act("Left", Focused::Other), None);
        assert_eq!(act("Enter", Focused::Other), Some(Act::Pick));
        assert_eq!(act("Ctrl+Left", Focused::Grid), None);
        assert_eq!(act("n", Focused::Grid), None);
    }

    #[test]
    fn a_suggested_key_is_used_only_when_free() {
        assert_eq!(usable("n").as_deref(), Some("n"));
        assert_eq!(usable("ctrl+right").as_deref(), Some("Ctrl+Right"));
        for taken in ["Left", "Enter", "Tab", "F3", "Space", "Ctrl+C", "Esc", "PageDown", "", "nonsense"] {
            assert_eq!(usable(taken), None, "{taken}");
        }
    }

    #[test]
    fn help_has_its_texts() {
        for (_, what) in help() {
            assert!(!what.starts_with("preview."), "{what}");
        }
    }
}
