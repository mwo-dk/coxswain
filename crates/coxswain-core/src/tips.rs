//! Feature tips: now and then, at most once a day, one line on the status line about a feature
//! worth knowing that this user has not used yet. It never takes the focus or a key. Settings →
//! Overview holds the latest one whole, with *Don't show again* and the switch for them all.
//!
//! `TIPS` is picked by hand. What was used is not counted for the tips: the hint that names an
//! action's key after runs from a menu already keeps that in `state.json` (`menu::ran_in`), and
//! nothing leaves the machine. A tip's texts are the feature's own in F1 → Features
//! (`feature.<id>.title` and `.what`).
//!
//! *Don't show again* is `notices::dismiss` with the tip's id (`tip:feature:<feature>`), taken
//! back with `notices::unsilence`. Model advice (`setup::poor`) is kept the same way, with ids of
//! its own: one list, `AppState::notices_dismissed`.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::config::{Action, Config, written};
use crate::features::{self, Feature};
use crate::state::AppState;
use crate::t;
use Action::*;

/// A silenced tip's id starts with this, then the feature's id.
pub const PREFIX: &str = "tip:feature:";

/// In `AppState::hints_shown`, with the feature's id after it: when its tip was last shown
/// (Unix seconds).
const AT: &str = "tip_at.";

/// One tip a day at most.
const EVERY: u32 = 24 * 60 * 60;

/// A feature worth a tip.
struct Pick {
    /// Its id in `features::FEATURES`.
    feature: &'static str,
    /// Any of these having run counts as having used it. The first is the one the tip names; a
    /// desktop-only one keeps the tip out of the terminal app.
    uses: &'static [Action],
    /// Whether what it needs is here: a repository, a program, a setting.
    here: fn(&Config, &AppState) -> bool,
}

const fn p(feature: &'static str, uses: &'static [Action], here: fn(&Config, &AppState) -> bool) -> Pick {
    Pick { feature, uses, here }
}

fn always(_: &Config, _: &AppState) -> bool {
    true
}

/// The last repository visited is git's: jj and hg have no blame or config of these kinds.
fn git(_: &Config, st: &AppState) -> bool {
    st.recent_repos.first().is_some_and(|r| r.join(".git").exists()) && program("git")
}

fn program(name: &str) -> bool {
    crate::tools::which(name).is_some()
}

/// Told in this order, the most useful first. None of the basics: nobody needs a tip for Enter.
const TIPS: &[Pick] = &[
    p("action_menu", &[ActionMenu], always),
    p("find_file", &[Search], always),
    p("space", &[SpaceView], always),
    p("undo", &[Undo], always),
    p("batch_rename", &[BatchRename], always),
    p("compare_folders", &[CompareFolders], always),
    p("compare_files", &[CompareFiles], always),
    p("text", &[SearchText], |cfg, _| cfg.search.text),
    p("duplicates", &[Duplicates], always),
    p("git_blame", &[Blame], git),
    p("find_replace", &[Replace], always),
    p("views", &[ToggleView, Columns], always),
    p("bin", &[Bin], always),
    p("cloud_storage", &[CloudStorage], always),
    p("git_branches", &[Branches, Worktrees, SwitchBranch, NewBranch], git),
    p("editor", &[EditHere], always),
    p("user_menu", &[UserMenu], always),
    p("tags", &[Tag], always),
    p("pack_and_extract", &[Pack, Extract], always),
    p("properties", &[Properties], always),
    p("git_line_history", &[LineHistory], git),
    p("tabs_and_panes", &[NewTab, NextTab, PrevTab], always),
    p("checksums", &[MakeChecksums, VerifyChecksums], always),
    p("notes", &[Notes], always),
    p("fetch_pull", &[Fetch, Pull], git),
    p("ask", &[Ask], |cfg, _| crate::find::ask_ready(&cfg.search).is_ok()),
    p("split_and_join", &[SplitFile, JoinParts], always),
    p("permissions_and_dates", &[Attrs], always),
    p("logs", &[FollowLog], always),
    p("disk_use", &[DiskUse], always),
    p("full_guide", &[FullGuide], always),
    p("git_config", &[GitConfig], git),
    p("convert_media", &[ConvertMedia], |_, _| program("ffmpeg")),
    p("edit_pictures", &[EditPictures], |_, _| program("magick")),
    p("searchable_pdf", &[SearchablePdf], |_, _| program("ocrmypdf")),
    p("ebooks", &[ConvertEbook], |_, _| program("ebook-convert")),
    p("geodata", &[ConvertGeodata], |_, _| program("ogr2ogr")),
    p("openscad", &[ExportModel], |_, _| program("openscad")),
    p("kicad", &[ExportKicad], |_, _| program("kicad-cli")),
    p("adoc_pdf", &[AdocPdf], |_, _| program("asciidoctor-pdf")),
    p("disk_images", &[DiskImages], |cfg, _| !cfg.archive.disk_images && crate::disk_image::seven_zip().is_some()),
];

impl Pick {
    fn id(&self) -> String {
        format!("{PREFIX}{}", self.feature)
    }

    /// Whether this app has it (`gui`: the desktop app): a viewer turned off has nothing to tell.
    fn fits(&self, gui: bool) -> bool {
        (gui || !self.uses[0].gui_only()) && crate::modules::MODULES.iter().all(|m| m.feature != self.feature || crate::modules::on(m.id))
    }

    fn used(&self, counts: &BTreeMap<String, u32>) -> bool {
        self.uses.iter().any(|&a| crate::menu::was_run(a, counts))
    }

    fn shown_at(&self, st: &AppState) -> Option<u32> {
        st.hints_shown.get(&format!("{AT}{}", self.feature)).copied()
    }

    fn tip(&self, cfg: &Config, gui: bool) -> Option<Tip> {
        let f: &Feature = features::find(self.feature)?;
        let e = features::entry(cfg, f, gui);
        let key = |a| if gui { cfg.key_for(a) } else { cfg.tty_key(a) }.map(written);
        // With no key of its own it is named in the command list.
        let how = key(self.uses[0]).unwrap_or_else(|| format!("{} → {}", key(Menu).unwrap_or_else(|| Menu.label()), self.uses[0].label()));
        let settings = key(Settings).unwrap_or_else(|| Settings.label());
        Some(Tip { id: self.id(), feature: f.id, line: t!("tip.line", "title" => e.title, "how" => how), more: t!("tip.more", "key" => settings), title: e.title, what: e.what, how })
    }
}

/// A tip, as the apps show it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Tip {
    /// What *Don't show again* remembers: `tip:feature:<feature>`.
    pub id: String,
    pub feature: &'static str,
    pub title: String,
    pub what: String,
    /// Its key as configured, or where F9 has it.
    pub how: String,
    /// "Tip: Undo (Ctrl+Z)": the status line.
    pub line: String,
    /// Where it can be read, silenced and switched off.
    pub more: String,
}

/// The tip to show at `now` (Unix seconds), if one is due: tips are on, none was shown in the
/// last day, and one is left that fits here and was not used or silenced. Those never shown go
/// first, in the order of `TIPS`, then the one shown longest ago. It is put down in `st` as
/// shown: an app shows it only once that is saved, or it would come again and again.
pub fn next(cfg: &Config, st: &mut AppState, gui: bool, now: u32) -> Option<Tip> {
    // A clock once set ahead does not hold the tips back until then, nor, once one is shown at
    // the right time, let one come at every look. The first-run guide is the first thing a new
    // user is told.
    let last = TIPS.iter().filter_map(|p| p.shown_at(st)).filter(|&t| t <= now).max();
    if !cfg.tips || st.guide_due() || last.is_some_and(|t| now - t < EVERY) {
        return None;
    }
    let mut left: Vec<&Pick> = TIPS.iter().filter(|p| p.fits(gui) && !p.used(&st.hints_shown) && !crate::notices::silenced(&st.notices_dismissed, &p.id())).collect();
    left.sort_by_key(|p| p.shown_at(st));
    let p = left.into_iter().find(|p| (p.here)(cfg, st))?;
    let tip = p.tip(cfg, gui)?;
    st.hints_shown.insert(format!("{AT}{}", p.feature), now);
    Some(tip)
}

/// The tip shown last at `now` (Unix seconds), for Settings → Overview, while tips are on and it
/// is not silenced. A time ahead of `now` (a clock once set ahead) is not counted, as in `next`.
pub fn latest(cfg: &Config, st: &AppState, gui: bool, now: u32) -> Option<Tip> {
    let p = TIPS.iter().filter(|p| p.fits(gui) && p.shown_at(st).is_some_and(|t| t <= now)).max_by_key(|p| p.shown_at(st))?;
    (cfg.tips && !crate::notices::silenced(&st.notices_dismissed, &p.id())).then(|| p.tip(cfg, gui)).flatten()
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
pub fn now() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::ran_in;

    const T: u32 = 1_000_000;

    fn due() -> (Config, AppState) {
        (Config::default(), AppState { seen_version: "1.0.0".into(), guide_seen: true, ..Default::default() })
    }

    /// Every tip that comes, a day apart, until one comes again.
    fn all(cfg: &Config, st: &mut AppState, gui: bool) -> Vec<Tip> {
        let mut out: Vec<Tip> = vec![];
        for day in 0.. {
            match next(cfg, st, gui, T + day * EVERY) {
                Some(t) if !out.iter().any(|o| o.id == t.id) => out.push(t),
                _ => break,
            }
        }
        out
    }

    #[test]
    fn every_tip_names_a_feature_that_exists_and_how_to_reach_it() {
        let (cfg, _) = due();
        let mut seen = std::collections::BTreeSet::new();
        for p in TIPS {
            let f = features::find(p.feature).unwrap_or_else(|| panic!("no feature {}", p.feature));
            assert!(seen.insert(p.feature), "{} twice", p.feature);
            assert!(f.actions.contains(&p.uses[0]), "{}: {:?} is not one of its actions in F1", p.feature, p.uses[0]);
            for gui in [true, false] {
                let t = p.tip(&cfg, gui).unwrap();
                assert!(t.line.contains(&t.title) && t.line.contains(&t.how) && !t.how.contains('—') && !t.what.contains('{'), "{t:?}");
            }
        }
        assert!((30..=50).contains(&TIPS.len()));
    }

    #[test]
    fn one_a_day_each_before_any_again_then_the_longest_ago() {
        let (cfg, mut st) = due();
        let first = next(&cfg, &mut st, true, T).expect("a tip");
        assert_eq!(latest(&cfg, &st, true, T), Some(first.clone()));
        assert!(next(&cfg, &mut st, true, T + EVERY - 1).is_none());
        let mut rest = all(&cfg, &mut AppState { hints_shown: BTreeMap::new(), ..st.clone() }, true);
        assert_eq!(rest.remove(0), first);
        for (day, t) in (1..).zip(&rest) {
            assert_eq!(next(&cfg, &mut st, true, T + day * EVERY).as_ref(), Some(t));
        }
        let again = T + (rest.len() as u32 + 1) * EVERY;
        assert_eq!(next(&cfg, &mut st, true, again), Some(first));
        // The clock was ahead: no wait until then.
        assert!(next(&cfg, &mut st, true, T).is_some());
        // And then one a day again, though the other tips' times are still ahead.
        assert!(next(&cfg, &mut st, true, T + 1).is_none());
    }

    #[test]
    fn the_tip_shown_last_leaves_out_a_time_ahead_of_now() {
        let (cfg, mut st) = due();
        let first = next(&cfg, &mut st, true, T).expect("a tip");
        assert_eq!(latest(&cfg, &st, true, T), Some(first.clone()));
        assert_eq!(latest(&cfg, &st, true, T + EVERY), Some(first.clone()));
        // One stamp ahead of now, every other never shown: no tip was shown yet.
        assert_eq!(latest(&cfg, &st, true, T - 1), None);
        // A later one shown while the clock was ahead does not take the place of the first.
        let second = next(&cfg, &mut st, true, T + 10 * EVERY).expect("a tip");
        assert_ne!(second, first);
        assert_eq!(latest(&cfg, &st, true, T + EVERY), Some(first));
        assert_eq!(latest(&cfg, &st, true, T + 10 * EVERY), Some(second));
    }

    #[test]
    fn what_was_used_silenced_or_switched_off_gets_no_tip() {
        let (mut cfg, mut st) = due();
        // By key or from a menu, with the hints on or off.
        ran_in(ActionMenu, false, false, &cfg, &mut st.hints_shown);
        ran_in(Search, true, false, &cfg, &mut st.hints_shown);
        let came = all(&cfg, &mut st.clone(), true);
        assert!(!came.iter().any(|t| ["action_menu", "find_file"].contains(&t.feature)));
        // Looking at a file is not having used blame: F3 is one of its keys in F1.
        ran_in(View, false, false, &cfg, &mut st.hints_shown);
        assert_eq!(all(&cfg, &mut st.clone(), true), came);
        for t in &came {
            crate::notices::dismiss(&mut st, &t.id);
        }
        assert!(next(&cfg, &mut st, true, T).is_none());
        assert_eq!(silenced(&st).len(), came.len());
        crate::notices::unsilence(&mut st, &came[0].id);
        assert_eq!(next(&cfg, &mut st, true, T).as_ref(), Some(&came[0]));
        cfg.tips = false;
        assert!(next(&cfg, &mut st, true, T + EVERY).is_none() && latest(&cfg, &st, true, T).is_none());
    }

    #[test]
    fn only_what_is_here_is_told() {
        let (mut cfg, mut st) = due();
        let git = |tips: Vec<Tip>| tips.iter().any(|t| t.feature == "git_blame");
        // No desktop feature in the terminal app, no git without a repository.
        let tui = all(&cfg, &mut st.clone(), false);
        assert!(!tui.iter().any(|t| ["views", "tags", "batch_rename"].contains(&t.feature)), "{tui:?}");
        // Tabs are in both apps.
        assert!(tui.iter().any(|t| t.feature == "tabs_and_panes"));
        assert!(all(&cfg, &mut st.clone(), true).iter().any(|t| t.feature == "tabs_and_panes"));
        assert!(!git(tui));
        let dir = std::env::temp_dir().join(format!("coxswain-tips-{}", std::process::id()));
        st.recent_repos = vec![dir.clone()];
        assert!(!git(all(&cfg, &mut st.clone(), false)), "a Mercurial repository");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert_eq!(git(all(&cfg, &mut st.clone(), false)), program("git"));
        // What the search is not set up for.
        (cfg.search.text, cfg.search.meaning) = (false, false);
        assert!(!all(&cfg, &mut st, false).iter().any(|t| ["text", "ask"].contains(&t.feature)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_first_run_guide_comes_first() {
        let (cfg, mut st) = due();
        (st.guide_seen, st.seen_version) = (false, String::new());
        assert!(next(&cfg, &mut st, true, T).is_none());
    }
}
