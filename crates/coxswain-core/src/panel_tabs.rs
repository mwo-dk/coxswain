//! Tabs in a panel, in both apps: each side holds one or more folders, one of them shown. The
//! rules for opening, closing, switching and moving them, a tab's back and forward history, and
//! what the terminal app keeps of its tabs in `state.json` (the desktop app keeps its own in its
//! session, by the same rules).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::fs::SortKey;

/// A side's tabs and which one is shown. Never empty: the last tab of a side does not close
/// and does not move away.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip<T> {
    pub tabs: Vec<T>,
    pub active: usize,
}

impl<T> Strip<T> {
    pub fn new(first: T) -> Self {
        Strip { tabs: vec![first], active: 0 }
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    /// Always false: a strip holds a tab at least. For clippy's `len_without_is_empty`.
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// A new tab after the last, made the one shown.
    pub fn open(&mut self, t: T) {
        self.tabs.push(t);
        self.active = self.tabs.len() - 1;
    }

    /// Tab `i` closed, unless it is the last: the one shown stays shown, and when it is the
    /// one closed, the tab that takes its place (the one before, when it was the last).
    pub fn close(&mut self, i: usize) -> Option<T> {
        if self.tabs.len() < 2 || i >= self.tabs.len() {
            return None;
        }
        let t = self.tabs.remove(i);
        if i < self.active {
            self.active -= 1;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
        }
        Some(t)
    }

    /// The next tab (`delta` 1) or the one before (-1) shown, round from the last to the
    /// first. Whether another one is shown now.
    pub fn step(&mut self, delta: isize) -> bool {
        let n = self.tabs.len() as isize;
        let to = (self.active as isize + delta).rem_euclid(n) as usize;
        std::mem::replace(&mut self.active, to) != to
    }

    /// Tab `i` shown. Whether that changed anything.
    pub fn select(&mut self, i: usize) -> bool {
        i < self.tabs.len() && std::mem::replace(&mut self.active, i) != i
    }

    /// The tab shown moved one place left (`delta` -1) or right (1), still shown; not round
    /// the ends. Whether it moved.
    pub fn shift(&mut self, delta: isize) -> bool {
        let to = self.active as isize + delta;
        if to < 0 || to >= self.tabs.len() as isize {
            return false;
        }
        self.tabs.swap(self.active, to as usize);
        self.active = to as usize;
        true
    }

    /// The tab shown taken out, to go to the other side (`open` there); the tab that takes its
    /// place is shown, as by `close`. None when it is the last.
    pub fn take_active(&mut self) -> Option<T> {
        self.close(self.active)
    }
}

/// How many steps back a tab remembers.
pub const HISTORY_MAX: usize = 100;

/// A tab's back and forward history: the folders it showed before and, after going back, the
/// ones it came back from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
}

impl History {
    /// The tab went from `from` to another folder: a step back to it, and no forward steps
    /// any more, as in a web browser.
    pub fn went(&mut self, from: &Path) {
        if self.back.last().is_some_and(|b| b == from) {
            return;
        }
        self.back.push(from.to_path_buf());
        if self.back.len() > HISTORY_MAX {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    /// Where Back goes from `now`, which Forward then returns to.
    pub fn back(&mut self, now: &Path) -> Option<PathBuf> {
        let to = self.back.pop()?;
        self.forward.push(now.to_path_buf());
        Some(to)
    }

    /// Where Forward goes from `now`, which Back then returns to.
    pub fn forward(&mut self, now: &Path) -> Option<PathBuf> {
        let to = self.forward.pop()?;
        self.back.push(now.to_path_buf());
        Some(to)
    }
}

/// A tab as the terminal app keeps it: its folder and order. Marks, the cursor and the history
/// belong to the run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab {
    pub dir: PathBuf,
    pub sort: SortKey,
    pub reverse: bool,
}

/// A side's tabs as kept, and which one was shown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSide {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
}

/// The terminal app's tabs, both sides (`AppState::terminal_tabs`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub sides: Vec<SavedSide>,
}

impl Saved {
    /// What is kept of these sides: nothing when each has one tab, so a start with one tab a
    /// side is the same as before tabs.
    pub fn of(sides: [SavedSide; 2]) -> Option<Saved> {
        sides.iter().any(|s| s.tabs.len() > 1).then(|| Saved { sides: sides.into() })
    }

    /// Side `side`'s tabs at a start in `start`: the tabs kept come back, and the one shown is
    /// the one of `start` (which takes the place of the one shown before, when none was of it),
    /// so the app starts where it is started, as it does without tabs. Tabs whose folder is
    /// gone, or doubles another, are left out. `start`'s own order comes from its tab, when it
    /// had one.
    pub fn side(&self, side: usize, start: &Path) -> SavedSide {
        let start_tab = |sort, reverse| SavedTab { dir: start.to_path_buf(), sort, reverse };
        let Some(kept) = self.sides.get(side) else {
            return SavedSide { tabs: vec![start_tab(SortKey::Name, false)], active: 0 };
        };
        let mut tabs: Vec<SavedTab> = Vec::new();
        let mut active = None;
        for (i, t) in kept.tabs.iter().enumerate() {
            let shown = i == kept.active.min(kept.tabs.len().saturating_sub(1));
            if t.dir == start {
                active = Some(tabs.len());
            } else if shown && !kept.tabs.iter().any(|o| o.dir == start) {
                // The start folder in the place of the tab shown, with its order.
                active = Some(tabs.len());
                tabs.push(SavedTab { dir: start.to_path_buf(), ..t.clone() });
                continue;
            } else if !t.dir.is_dir() {
                continue;
            }
            if tabs.iter().any(|o| o.dir == t.dir) {
                continue;
            }
            tabs.push(t.clone());
        }
        match active {
            Some(a) => SavedSide { tabs, active: a },
            None => {
                tabs.push(start_tab(SortKey::Name, false));
                SavedSide { active: tabs.len() - 1, tabs }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(n: usize, active: usize) -> Strip<usize> {
        Strip { tabs: (0..n).collect(), active }
    }

    #[test]
    fn a_new_tab_goes_last_and_is_shown() {
        let mut s = Strip::new(0);
        s.open(1);
        s.open(2);
        assert_eq!((s.tabs.clone(), s.active), (vec![0, 1, 2], 2));
    }

    #[test]
    fn the_last_tab_never_closes_or_moves_away() {
        let mut s = Strip::new(7);
        assert_eq!(s.close(0), None);
        assert_eq!(s.take_active(), None);
        assert_eq!(s.tabs, vec![7]);
    }

    #[test]
    fn closing_keeps_the_tab_shown_or_its_neighbour() {
        // One before the shown one: the shown one stays shown.
        let mut s = strip(3, 2);
        assert_eq!(s.close(0), Some(0));
        assert_eq!((s.tabs.clone(), s.active), (vec![1, 2], 1));
        // The shown one: the next takes its place.
        let mut s = strip(3, 1);
        s.close(1);
        assert_eq!((s.tabs.clone(), s.active), (vec![0, 2], 1));
        // The shown one, last: the one before.
        let mut s = strip(3, 2);
        s.close(2);
        assert_eq!((s.tabs.clone(), s.active), (vec![0, 1], 1));
        // One after: nothing moves.
        let mut s = strip(3, 0);
        s.close(2);
        assert_eq!((s.tabs.clone(), s.active), (vec![0, 1], 0));
        assert_eq!(s.close(5), None);
    }

    #[test]
    fn next_and_previous_go_round() {
        let mut s = strip(3, 2);
        assert!(s.step(1));
        assert_eq!(s.active, 0);
        assert!(s.step(-1));
        assert_eq!(s.active, 2);
        let mut one = Strip::new(0);
        assert!(!one.step(1));
        assert!(!s.select(2));
        assert!(s.select(0));
        assert!(!s.select(9));
    }

    #[test]
    fn moving_stops_at_the_ends_and_keeps_the_tab_shown() {
        let mut s = strip(3, 0);
        assert!(!s.shift(-1));
        assert!(s.shift(1));
        assert_eq!((s.tabs.clone(), s.active), (vec![1, 0, 2], 1));
        assert!(s.shift(1));
        assert!(!s.shift(1));
        assert_eq!((s.tabs.clone(), s.active), (vec![1, 2, 0], 2));
    }

    #[test]
    fn moving_to_the_other_side_shows_it_there() {
        let (mut a, mut b) = (strip(2, 1), Strip::new(10));
        let t = a.take_active().unwrap();
        b.open(t);
        assert_eq!((a.tabs.clone(), a.active), (vec![0], 0));
        assert_eq!((b.tabs.clone(), b.active), (vec![10, 1], 1));
    }

    #[test]
    fn history_is_a_browsers() {
        let mut h = History::default();
        let (a, b, c, d) = (Path::new("/a"), Path::new("/b"), Path::new("/c"), Path::new("/d"));
        h.went(a);
        h.went(b);
        // At c: back to b, back to a, forward to b.
        assert_eq!(h.back(c).as_deref(), Some(b));
        assert_eq!(h.back(b).as_deref(), Some(a));
        assert_eq!(h.back(a), None);
        assert_eq!(h.forward(a).as_deref(), Some(b));
        // Somewhere new from b: the forward step to c is gone.
        h.went(b);
        assert!(h.forward.is_empty());
        assert_eq!(h.back(d).as_deref(), Some(b));
        for i in 0..HISTORY_MAX + 10 {
            h.went(Path::new(&format!("/{i}")));
        }
        assert_eq!(h.back.len(), HISTORY_MAX);
    }

    fn tab(dir: &Path) -> SavedTab {
        SavedTab { dir: dir.to_path_buf(), sort: SortKey::Name, reverse: false }
    }

    #[test]
    fn one_tab_a_side_is_not_kept() {
        let one = |d: &Path| SavedSide { tabs: vec![tab(d)], active: 0 };
        let tmp = std::env::temp_dir();
        assert_eq!(Saved::of([one(&tmp), one(&tmp)]), None);
        let two = SavedSide { tabs: vec![tab(&tmp), tab(&tmp.join("x"))], active: 1 };
        assert!(Saved::of([one(&tmp), two]).is_some());
    }

    #[test]
    fn a_start_comes_back_around_the_folder_started_in() {
        let root = std::env::temp_dir().join(format!("coxswain-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let [a, b, c, start] = ["a", "b", "c", "start"].map(|n| {
            let p = root.join(n);
            std::fs::create_dir(&p).unwrap();
            p
        });
        let saved = Saved {
            sides: vec![SavedSide { tabs: vec![tab(&a), SavedTab { sort: SortKey::Size, ..tab(&b) }, tab(&c)], active: 1 }],
        };
        // A folder not among them takes the place of the tab shown, with its order.
        let s = saved.side(0, &start);
        assert_eq!(s.tabs.iter().map(|t| t.dir.clone()).collect::<Vec<_>>(), vec![a.clone(), start.clone(), c.clone()]);
        assert_eq!((s.active, s.tabs[1].sort), (1, SortKey::Size));
        // A folder among them: that tab is shown, the others stay.
        let s = saved.side(0, &c);
        assert_eq!((s.tabs.len(), s.active), (3, 2));
        // A folder gone is left out; a side never kept is the start folder alone.
        std::fs::remove_dir(&a).unwrap();
        assert_eq!(saved.side(0, &c).tabs.len(), 2);
        assert_eq!(saved.side(1, &start), SavedSide { tabs: vec![tab(&start)], active: 0 });
        // A kept side that says nothing of a tab shown past its end still starts in `start`.
        let odd = Saved { sides: vec![SavedSide { tabs: vec![tab(&b)], active: 9 }] };
        let s = odd.side(0, &start);
        assert_eq!(s.tabs[s.active].dir, start);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
