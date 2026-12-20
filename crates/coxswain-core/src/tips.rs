//! Feature tips: now and then, at most once a day, one feature this user has not used yet, with
//! its keys and where to read more. Both apps show one at start or when idle, never in the
//! middle of work. What was used is counted here, in `state.json` (`menu::ran` marks an action
//! as used); nothing leaves the machine.
//!
//! A tip's texts are the feature's own in F1 → Features (`feature.<id>.title` and `.what`), so
//! they follow the keymap and cost no translation of their own.
//!
//! *Don't show again* is `notices::dismiss` with the tip's id (`tip:feature:<feature>`); *No more
//! tips* is `tips = false` in config.toml. Settings lists the silenced ones (`silenced`) and
//! brings one back with `notices::unsilence`. Model advice (`setup::poor`) is kept the same way,
//! with ids of its own: one list, `AppState::notices_dismissed`.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::config::{Action, Config};
use crate::features::{self, Feature};
use crate::state::AppState;

/// A silenced tip's id starts with this, then the feature's id.
pub const PREFIX: &str = "tip:feature:";

/// One tip a day at most.
const EVERY: u64 = 24 * 60 * 60;

/// The count of the action `a` having run (`menu::ran`) in `AppState::hints_shown`.
pub fn used_key(a: Action) -> String {
    format!("used.{}", a.name())
}

/// Whether a count in `hints_shown` is usage or the tips' own count (`tip_at`, `tip_n.*`): it survives *Show the hints again*.
pub fn is_usage(key: &str) -> bool {
    key.starts_with("used.") || key.starts_with("tip_")
}

/// Note that `a` ran; whether that is news.
pub fn mark_used(a: Action, shown: &mut BTreeMap<String, u32>) -> bool {
    shown.insert(used_key(a), 1).is_none()
}

/// The actions that make a feature worth a tip: not those that lead to the tips themselves.
fn counts(a: Action, gui: bool) -> bool {
    !matches!(a, Action::Help | Action::Menu | Action::Features | Action::FullGuide | Action::ActionMenu | Action::Settings | Action::KeyTest | Action::Quit)
        && (gui || !a.gui_only())
}

fn used(f: &Feature, shown: &BTreeMap<String, u32>) -> bool {
    f.actions.iter().any(|&a| shown.contains_key(&used_key(a)))
}

/// A tip, as the apps show it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Tip {
    /// What *Don't show again* remembers: `tip:feature:<feature>`.
    pub id: String,
    /// The feature's id: F1 → Features at it.
    pub feature: &'static str,
    pub title: String,
    pub what: String,
    /// Its keys as configured: "Copy: F5".
    pub keys: String,
    /// Its docs page.
    pub url: String,
}

impl Tip {
    fn of(cfg: &Config, f: &Feature, gui: bool) -> Tip {
        let e = features::entry(cfg, f, gui);
        let keys = e.keys.iter().filter(|(_, k)| k != "—").take(3).map(|(a, k)| format!("{a}: {k}")).collect::<Vec<_>>().join(" · ");
        Tip { id: format!("{PREFIX}{}", f.id), feature: f.id, title: e.title, what: e.what, keys, url: e.url }
    }

    /// As the terminal app says it: title, line and keys.
    pub fn text(&self) -> String {
        let keys = if self.keys.is_empty() { String::new() } else { format!("\n\n{}: {}", crate::t!("features.tab_keys"), self.keys) };
        format!("{}\n\n{}{keys}", self.title, self.what)
    }
}

/// The tip to show at `now` (Unix seconds), if one is due: tips are on, none was shown in the
/// last day, and a feature is left that has a key of its own and was not used or silenced. The
/// one shown least often goes first, the order of F1 → Features breaking ties, so every
/// feature comes up once before any comes again.
pub fn next(cfg: &Config, st: &AppState, gui: bool, now: u64) -> Option<Tip> {
    let last = u64::from(st.hints_shown.get("tip_at").copied().unwrap_or(0));
    // The first-run guide is the first thing a new user is told.
    if !cfg.tips || st.guide_due() || now.saturating_sub(last) < EVERY {
        return None;
    }
    let f = features::FEATURES
        .iter()
        .filter(|f| {
            features::shown(f)
                && f.actions.iter().any(|&a| counts(a, gui))
                && !used(f, &st.hints_shown)
                && !crate::notices::silenced(&st.notices_dismissed, &format!("{PREFIX}{}", f.id))
        })
        .min_by_key(|f| st.hints_shown.get(&format!("tip_n.{}", f.id)).copied().unwrap_or(0))?;
    Some(Tip::of(cfg, f, gui))
}

/// `tip` is on show now: counted, and the day starts.
pub fn shown(st: &mut AppState, tip: &Tip, now: u64) {
    *st.hints_shown.entry(format!("tip_n.{}", tip.feature)).or_default() += 1;
    st.hints_shown.insert("tip_at".into(), u32::try_from(now).unwrap_or(u32::MAX));
}

/// The silenced tips for Settings: each one's id (`notices::unsilence` takes it back) and its
/// feature's title.
pub fn silenced(st: &AppState) -> Vec<(String, String)> {
    st.notices_dismissed
        .iter()
        .filter_map(|d| Some((d.clone(), d.strip_prefix(PREFIX)?)))
        .filter(|(_, id)| features::find(id).is_some())
        .map(|(d, id)| (d, crate::i18n::tr(&format!("feature.{id}.title"), &[])))
        .collect()
}

/// Unix seconds now.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due() -> (Config, AppState) {
        let st = AppState { seen_version: "1.0.0".into(), guide_seen: true, ..Default::default() };
        (Config::default(), st)
    }

    #[test]
    fn a_tip_is_about_an_unused_feature_once_a_day_and_each_comes_before_any_repeats() {
        let (cfg, mut st) = due();
        let t = next(&cfg, &st, true, 1_000_000).expect("a tip");
        assert!(t.id.starts_with(PREFIX));
        shown(&mut st, &t, 1_000_000);
        assert!(next(&cfg, &st, true, 1_000_000 + EVERY - 1).is_none());
        let t2 = next(&cfg, &st, true, 1_000_000 + EVERY).expect("next day");
        assert_ne!(t.id, t2.id);
    }

    #[test]
    fn what_was_used_or_silenced_or_switched_off_gets_no_tip() {
        let (mut cfg, mut st) = due();
        let first = next(&cfg, &st, true, 1_000_000).unwrap();
        let f = features::find(first.feature).unwrap();
        for &a in f.actions {
            mark_used(a, &mut st.hints_shown);
        }
        assert_ne!(next(&cfg, &st, true, 1_000_000).unwrap().id, first.id);
        // Silenced ones never come, and come back when unsilenced.
        let all: Vec<_> = features::FEATURES.iter().map(|f| format!("{PREFIX}{}", f.id)).collect();
        for id in &all {
            crate::notices::dismiss(&mut st, id);
        }
        assert!(next(&cfg, &st, true, 1_000_000).is_none());
        assert_eq!(silenced(&st).len(), all.len());
        crate::notices::unsilence(&mut st, &all[0]);
        assert_eq!(silenced(&st).len(), all.len() - 1);
        cfg.tips = false;
        crate::notices::unsilence(&mut st, &all[1]);
        assert!(next(&cfg, &st, true, 1_000_000).is_none());
    }

    #[test]
    fn the_first_run_guide_comes_first_and_usage_survives_a_reset_of_the_hints() {
        let (cfg, mut st) = due();
        st.guide_seen = false;
        st.seen_version.clear();
        assert!(next(&cfg, &st, true, 1_000_000).is_none());
        mark_used(Action::Copy, &mut st.hints_shown);
        st.hints_shown.insert("find_scope".into(), 3);
        crate::menu::clear_counts(&mut st.hints_shown);
        assert!(st.hints_shown.contains_key(&used_key(Action::Copy)) && !st.hints_shown.contains_key("find_scope"));
    }
}
