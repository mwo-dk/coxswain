//! Settings → Plugins in the terminal app (#1200), as the desktop app has it: the installed
//! plugins with their parts, *Install from file*, Remove, and which plugin shows which type of
//! file. A build with the `plugins` feature only (#863).

use crate::settings::{Mode, Row, Settings};
use crate::{App, Dialog};
use coxswain_core::config::{Config, Key, KeyCode};
use coxswain_core::plugins::install::{self, Asked, Field, Package};
use coxswain_core::plugins::registry::{self, COXSWAIN, FileType};
use coxswain_core::t;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::sync::mpsc;

/// What Settings → Plugins lists: read when the area opens and after each change.
#[derive(Default)]
pub struct Listing {
    pub plugins: Vec<registry::Listed>,
    pub errors: Vec<String>,
    pub types: Vec<FileType>,
    /// The same with the trusted programs' files hashed, on its way from a thread.
    checked: Option<mpsc::Receiver<Listing>>,
}

/// A package read and loaded on a thread for *Install from file*, with what installing it
/// changes, or why it cannot be installed.
pub type Read = Result<Box<(Package, Asked)>, String>;

/// What came of an install or a remove: what is said (and whether it is an error), whether a
/// plugin came or went, and the config without the choices of one that went.
pub struct Worked {
    said: (String, bool),
    changed: bool,
    cfg: Option<Config>,
}

/// The plugin `id` removed, and its choices in `path`: none comes back for another of that id.
fn removed(id: &str, path: Option<&std::path::Path>) -> Worked {
    if let Err(e) = install::remove(id) {
        return Worked { said: (e, true), changed: false, cfg: None };
    }
    match path.map(|p| registry::forget(p, id)) {
        Some(Err(e)) => Worked { said: (e, true), changed: true, cfg: None },
        cfg => Worked { said: (t!("plugin.removed", "id" => id), false), changed: true, cfg: cfg.and_then(Result::ok) },
    }
}

/// The choices of `path`, the config.toml Settings writes them to, read again (a change in the
/// other app is seen); `registry::now`'s when it cannot be read or has a mistake. In the app that
/// is the file `now` reads; in a test its own, never the process-wide choices another test's save
/// just set (#1557).
fn choices(path: Option<&std::path::Path>) -> coxswain_core::config::PluginsConfig {
    // `now` also takes config.toml's choices into use, as before.
    let used = registry::now();
    let saved = path.and_then(|p| std::fs::read_to_string(p).ok()).map(|t| coxswain_core::config::Config::lenient(&t)).filter(|c| c.refused.is_empty());
    saved.map_or(used, |c| c.plugins)
}

/// What Plugins lists, with the choices of `path` (`choices`).
pub fn load(path: Option<&std::path::Path>) -> Listing {
    let cfg = choices(path);
    let (plugins, errors) = registry::list_quick(&cfg);
    let types = registry::file_types(&cfg);
    // Whether a program is still the one trusted takes reading all of it: on a thread.
    let checked = plugins.iter().any(|p| p.checking).then(|| {
        let (tx, rx) = mpsc::channel();
        let types = types.clone();
        // No thread to be had: the channel ends at once, which `poll` takes as no answer.
        let _ = std::thread::Builder::new().name("plugin-list".into()).spawn(move || {
            let (plugins, errors) = registry::list(&cfg);
            let _ = tx.send(Listing { plugins, errors, types, checked: None });
        });
        rx
    });
    Listing { plugins, errors, types, checked }
}

pub fn rows(v: &mut Vec<Row>, s: &Settings) {
    let l = &s.plugins;
    v.push(Row::Info(t!("settings.area.plugins"), String::new(), t!("plugins.hint")));
    v.push(Row::Head(t!("plugins.installed"), "plugins_installed"));
    if l.plugins.is_empty() {
        let at = install::folder().map(|p| p.display().to_string()).unwrap_or_default();
        v.push(Row::Info(t!("plugin.none_installed", "path" => at), String::new(), t!("plugins.hint")));
    }
    for p in &l.plugins {
        v.push(Row::Plugin(Box::new(p.clone())));
        if p.checking && l.checked.is_some() {
            // As many rows as when it is known, so the cursor stays where it was.
            v.push(Row::Info(format!("   {}", t!("common.loading")), String::new(), t!("plugins.tui_trust")));
        } else if p.program && (p.trusted || p.checking || p.not_here.is_none()) {
            // One that cannot run here has no trust to give, only to take back.
            v.push(Row::PluginTrust(p.id.clone(), (!p.checking).then_some(p.trusted)));
        }
        for (part, label, on, text) in &p.parts {
            v.push(Row::PluginPart(part.clone(), label.clone(), *on));
            if *on {
                v.push(Row::PluginText(part.clone(), *text));
            }
        }
    }
    v.extend(l.errors.iter().map(|e| Row::Info(format!("✗ {e}"), String::new(), e.clone())));
    v.push(Row::Head(t!("plugins.install"), "plugins_install"));
    v.push(Row::PluginInstall);
    v.push(Row::Head(t!("plugins.types"), "plugins_types"));
    if l.types.is_empty() {
        v.push(Row::Info(t!("plugins.types_none"), String::new(), t!("plugins.types_hint")));
    }
    v.extend(l.types.iter().cloned().map(|t| Row::FileType(Box::new(t))));
}

/// What shows a type now, as its row says it.
pub fn shown_by(ft: &FileType) -> String {
    let label = |v: &str| match v {
        COXSWAIN => ft.own.map_or_else(|| t!("plugins.choice_coxswain_text"), |k| t!("plugins.choice_coxswain", "kind" => k)),
        p => ft.parts.iter().find(|(id, _)| id == p).map_or_else(|| p.to_string(), |(_, l)| l.clone()),
    };
    let mut now = label(&ft.shown_by);
    // Its files that are text go elsewhere: to Coxswain, or to a part ticked for text.
    if ft.shown_by != COXSWAIN && ft.text_by.as_deref() != Some(ft.shown_by.as_str()) {
        now = t!("plugins.text_split", "text" => label(ft.text_by.as_deref().unwrap_or(COXSWAIN)), "plugin" => now);
    }
    match (&ft.chosen, ft.conflict) {
        (None, true) => format!("{now} · {}", t!("plugins.conflict")),
        (None, false) => format!("{now} · {}", t!("plugins.choice_default")),
        (Some(_), _) => now,
    }
}

/// A manifest's lines, one field each (never joined and split again: a name may hold any
/// separator): who it is first, then what matters for a yes (its kind, views, edits and
/// permissions), then the rest as the install lists them, where a long list of companions can
/// push nothing out of the box. What a field was in the version installed follows it on a line
/// of its own; a changed field of the rest comes before the others.
fn lines_of(fields: &[(&str, String, String, Option<String>)], warnings: &[String]) -> Vec<String> {
    const WHO: [&str; 3] = ["name", "id", "publisher"];
    const FIRST: [&str; 4] = ["kind", "views", "edits", "permissions"];
    let line = |f: &(&str, String, String, Option<String>)| {
        std::iter::once(format!("{}: {}", f.1, f.2)).chain(f.3.as_ref().map(|old| t!("plugin.was", "old" => old))).collect::<Vec<_>>()
    };
    let named = |ids: &'static [&'static str]| ids.iter().filter_map(|id| fields.iter().find(|f| f.0 == *id)).flat_map(line);
    let rest = |changed: bool| fields.iter().filter(move |f| !WHO.contains(&f.0) && !FIRST.contains(&f.0) && f.3.is_some() == changed).flat_map(line);
    named(&WHO).chain(warnings.iter().cloned()).chain(named(&FIRST)).chain(rest(true)).chain(rest(false)).collect()
}

/// An installed plugin's fields, as `lines_of` takes them.
fn unchanged(fields: &[Field]) -> Vec<(&'static str, String, String, Option<String>)> {
    fields.iter().map(|(id, k, v)| (*id, k.clone(), v.clone(), None)).collect()
}

/// The manifest of the package waiting for a yes, a line each, the question first.
fn asked(pkg: &Package, a: &Asked) -> Vec<String> {
    let ask = match &a.old {
        Some(old) => t!("plugin.replace_ask", "id" => pkg.manifest.id, "old" => old, "new" => pkg.manifest.version),
        None => t!("plugin.install_ask"),
    };
    std::iter::once(format!("{ask} {}", t!("plugins.tui_confirm"))).chain(lines_of(&a.fields, &a.warnings)).collect()
}

/// A plugin's row, explained a line each: what Enter and Delete do first, then its manifest.
fn about(p: &registry::Listed) -> Vec<String> {
    let mut lines = vec![t!("plugins.tui_plugin")];
    lines.extend(p.not_here.clone());
    lines.extend(lines_of(&unchanged(&p.fields), &[]));
    lines.push(format!("{}: {}", t!("plugins.folder_label"), p.folder.display()));
    lines
}

/// The row's line of explanation.
pub fn explain(row: &Row) -> Option<String> {
    Some(match row {
        Row::Plugin(p) => about(p).join(" "),
        Row::PluginPart(..) => t!("plugins.tui_part"),
        Row::PluginText(..) => t!("plugins.tui_text"),
        Row::PluginTrust(_, None) => t!("common.try_again"),
        Row::PluginTrust(..) => format!("{} [plugins] trusted", t!("plugins.tui_trust")),
        Row::PluginInstall => format!("{} {}", t!("plugins.install_hint"), t!("plugins.tui_install")),
        Row::FileType(ft) if ft.by_bytes => format!("{} {}", t!("plugins.by_bytes_only"), t!("plugins.types_hint")),
        Row::FileType(_) => format!("{} {} [plugins] types · [plugins] off", t!("plugins.tui_type"), t!("plugins.types_hint")),
        _ => return None,
    })
}

/// Whether Plugins asks a yes or no question now (`y` answers it).
pub fn confirming(s: &Settings) -> bool {
    matches!(s.mode, Mode::PluginTrust(_) | Mode::PluginRemove(_))
}

/// While a mode of Plugins is on: what it says.
pub fn explain_mode(s: &Settings) -> Option<String> {
    match &s.mode {
        Mode::PluginShown(p) => Some(asked(&p.0, &p.1).join(" ")),
        Mode::PluginRemove(id) => {
            let p = s.plugins.plugins.iter().find(|p| p.id == *id)?;
            Some(format!("{} {}", t!("plugins.remove_confirm", "name" => p.name, "path" => p.folder.display()), t!("plugins.tui_remove")))
        }
        Mode::PluginTrust(id) => {
            let p = s.plugins.plugins.iter().find(|p| p.id == *id)?;
            Some(format!("{} {}", t!("plugins.trust_confirm", "name" => p.name), t!("plugins.tui_trust_confirm")))
        }
        Mode::PluginReading(_) | Mode::PluginWorking => Some(t!("common.loading")),
        Mode::PluginPath(_) => Some(t!("plugins.install_hint")),
        _ => None,
    }
}

/// What the explanation box shows a line each, cut when longer: the manifest shown or the
/// plugin's row.
pub fn whole(s: &Settings, row: Option<&Row>) -> Option<Vec<String>> {
    match (&s.mode, row) {
        (Mode::PluginShown(p), _) => Some(asked(&p.0, &p.1)),
        (Mode::Browse, Some(Row::Plugin(p))) => Some(about(p)),
        _ => None,
    }
}

/// What a thread read has come: the list with its programs hashed, or a package for *Install from
/// file*.
pub fn poll(s: &mut Settings) {
    match s.plugins.checked.as_ref().map(|rx| rx.try_recv()) {
        Some(Ok(l)) => s.plugins = l,
        // No answer will come: whether it is trusted stays unknown, and its row offers another try.
        Some(Err(mpsc::TryRecvError::Disconnected)) => s.plugins.checked = None,
        Some(Err(mpsc::TryRecvError::Empty)) | None => {}
    }
    let Mode::PluginReading(rx) = &s.mode else { return };
    let got = match rx.try_recv() {
        Ok(got) => got,
        Err(mpsc::TryRecvError::Empty) => return,
        Err(mpsc::TryRecvError::Disconnected) => Err(t!("plugin.cancelled")),
    };
    s.mode = match got {
        Ok(p) => Mode::PluginShown(p),
        Err(e) => {
            s.said = Some((e, true));
            Mode::Browse
        }
    };
}

impl App {
    /// `job` on a thread: it waits for another install, and on Windows for what holds a file.
    fn plugin_work(&mut self, s: &mut Settings, job: impl FnOnce() -> Worked + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(job()));
        self.plugin_rx = Some(rx);
        s.mode = Mode::PluginWorking;
    }

    /// The install or remove has ended on its thread: said in Settings, or in a
    /// message of its own when another dialog took its place.
    pub(crate) fn plugin_poll(&mut self) {
        let Some(rx) = &self.plugin_rx else { return };
        let done = match rx.try_recv() {
            Ok(done) => done,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Worked { said: (t!("plugin.cancelled"), true), changed: false, cfg: None },
        };
        self.plugin_rx = None;
        // Find and Ask read its types of file, once Settings closes.
        self.plugins_changed |= done.changed;
        if let Some(cfg) = done.cfg {
            registry::set(&cfg.plugins);
            self.cfg.plugins = cfg.plugins;
        }
        if let Some(Dialog::Settings(s)) = &mut self.dialog {
            s.mode = Mode::Browse;
            s.said = Some(done.said);
            s.plugins = load(s.path.as_deref());
        } else {
            self.waiting.push(Dialog::Message { title: t!("settings.area.plugins"), text: done.said.0 });
        }
    }

    /// Settings left with a plugin changed, by whatever way (Esc, F1, the guide, setup): the
    /// search helper starts again, once. Its manifest in the viewer, Settings behind it, is
    /// still Settings.
    pub(crate) fn settle_plugins(&mut self) {
        let in_settings = match &self.dialog {
            Some(Dialog::Settings(_)) => true,
            Some(Dialog::View { back: Some(b), .. }) => matches!(**b, Dialog::Settings(_)),
            _ => false,
        };
        if self.plugins_changed && !in_settings {
            self.plugins_changed = false;
            self.index.restart();
        }
    }

    /// Enter or Space on a row of Plugins; false when the row is none of them.
    pub(crate) fn plugin_enter(&mut self, s: &mut Settings, row: &Row) -> bool {
        let saved = match row {
            // The same question as Delete: Enter is what a user tries first.
            Row::Plugin(p) => {
                s.mode = Mode::PluginRemove(p.id.clone());
                return true;
            }
            Row::FileType(ft) if ft.by_bytes => return true,
            Row::PluginInstall => {
                let at = self.panel().current().filter(|e| !e.is_parent()).map(|e| e.path.display().to_string()).unwrap_or_default();
                s.mode = Mode::PluginPath(at);
                s.selected = true;
                return true;
            }
            // Trusting asks first; taking the trust back does not.
            Row::PluginTrust(_, None) => {
                s.plugins = load(s.path.as_deref());
                return true;
            }
            Row::PluginTrust(id, Some(false)) => {
                s.mode = Mode::PluginTrust(id.clone());
                return true;
            }
            Row::PluginPart(..) | Row::PluginText(..) | Row::PluginTrust(..) | Row::FileType(_) => row,
            _ => return false,
        };
        let Some(path) = s.path.clone() else {
            s.said = Some((t!("err.no_config_folder"), true));
            return true;
        };
        let saved = match saved {
            Row::PluginPart(part, _, on) => registry::set_part(&path, part, !on),
            Row::PluginText(part, on) => registry::set_text(&path, part, !on),
            Row::PluginTrust(id, _) => registry::set_trust(&path, id, false),
            Row::FileType(ft) => {
                // The next choice: none (as it would be), Coxswain, then each plugin.
                let order: Vec<String> = ["".to_string(), COXSWAIN.to_string()].into_iter().chain(ft.parts.iter().map(|(p, _)| p.clone())).collect();
                let now = ft.chosen.clone().unwrap_or_default();
                let next = &order[(order.iter().position(|c| *c == now).unwrap_or(0) + 1) % order.len()];
                registry::set_choice(&path, &ft.key, next)
            }
            _ => unreachable!("the rows above"),
        };
        self.plugins_saved(s, &path, saved);
        true
    }

    /// A choice of Plugins saved to config.toml at `path`, or why not: taken into use.
    fn plugins_saved(&mut self, s: &mut Settings, path: &std::path::Path, saved: Result<coxswain_core::config::Config, String>) {
        match saved {
            Ok(cfg) => {
                registry::set(&cfg.plugins);
                self.cfg = cfg;
                s.said = Some((t!("settings.saved", "path" => path.display()), false));
                s.plugins = load(s.path.as_deref());
                // Find and Ask read a type with the plugin chosen for it now: the search
                // helper starts again once Settings closes.
                self.plugins_changed = true;
            }
            Err(e) => s.said = Some((e, true)),
        }
    }

    /// The manifest shown or the plugin's row, whole, in the viewer (no file behind it: nothing
    /// to edit or page); Settings again after.
    pub(crate) fn plugin_whole(&mut self, s: Box<Settings>, lines: Vec<String>) {
        let v = crate::viewer::Viewer::plain("plugin.toml".into(), &lines.join("\n"));
        self.dialog = Some(Dialog::View { v: Box::new(v), back: Some(Box::new(Dialog::Settings(s))) });
    }

    /// A key in one of Plugins' modes: typing the package's path, its manifest shown, a remove
    /// asked about. Returns the Settings, its mode set.
    pub(crate) fn plugin_mode_key(&mut self, mut s: Box<Settings>, mode: Mode, key: Key, ch: Option<char>) -> Box<Settings> {
        let esc = key.code == KeyCode::Esc;
        match mode {
            Mode::PluginPath(mut text) => match (key.code, ch) {
                _ if esc => {}
                _ if std::mem::take(&mut s.selected) && (ch.is_some() || key.code == KeyCode::Backspace) => {
                    text.clear();
                    text.extend(ch);
                    s.mode = Mode::PluginPath(text);
                }
                (KeyCode::Enter, _) => {
                    // Read and compiled on a thread: a large plugin takes a moment.
                    let at = install::resolve(&text, &self.panel().dir);
                    let (tx, rx) = mpsc::channel();
                    let config = s.path.clone();
                    std::thread::spawn(move || {
                        let read = Package::read(&at).and_then(|p| p.load().map(|_| p)).map(|p| {
                            let asked = p.asked(&choices(config.as_deref()));
                            Box::new((p, asked))
                        });
                        let _ = tx.send(read);
                    });
                    s.mode = Mode::PluginReading(rx);
                }
                (KeyCode::Backspace, _) => {
                    text.pop();
                    s.mode = Mode::PluginPath(text);
                }
                (KeyCode::Char('u'), None) if key.ctrl => s.mode = Mode::PluginPath(String::new()),
                (_, Some(c)) => {
                    text.push(c);
                    s.mode = Mode::PluginPath(text);
                }
                _ => s.mode = Mode::PluginPath(text),
            },
            // Esc leaves it; what the thread reads is dropped.
            Mode::PluginReading(_) if esc => {}
            m @ Mode::PluginReading(_) => s.mode = m,
            Mode::PluginShown(p) => match key.code {
                _ if esc => s.said = Some((t!("plugin.cancelled"), false)),
                // Not Enter, which started it: one Enter too many would install it unread. A
                // function key, so it is the same on every keyboard.
                KeyCode::F(2) => {
                    let config = s.path.clone();
                    self.plugin_work(&mut s, move || match p.0.install(p.1.old.is_some(), config.as_deref()) {
                        Ok(at) => Worked { said: (t!("plugin.installed", "path" => at.display()), false), changed: true, cfg: None },
                        Err(e) => Worked { said: (e, true), changed: false, cfg: None },
                    });
                }
                _ => s.mode = Mode::PluginShown(p),
            },
            Mode::PluginTrust(id) => match key.code {
                _ if esc => {}
                // Not Enter, which asked: a second Enter is not an answer.
                KeyCode::Char('y' | 'Y') if !key.ctrl && !key.alt => match s.path.clone() {
                    Some(path) => self.plugins_saved(&mut s, &path, registry::set_trust(&path, &id, true)),
                    None => s.said = Some((t!("err.no_config_folder"), true)),
                },
                _ => s.mode = Mode::PluginTrust(id),
            },
            Mode::PluginRemove(id) => match key.code {
                _ if esc => {}
                // Not Enter, which asked: a second Enter is not an answer.
                KeyCode::Char('y' | 'Y') if !key.ctrl && !key.alt => {
                    let config = s.path.clone();
                    self.plugin_work(&mut s, move || removed(&id, config.as_deref()));
                }
                _ => s.mode = Mode::PluginRemove(id),
            },
            m => s.mode = m,
        }
        s
    }
}

/// The explanation box for a manifest: a line a field; when longer than `h` rows of `w`, as many
/// as fit and a last line saying `v` shows it whole.
pub fn boxed(lines: &[String], w: u16, h: u16, dim: Style, st: Style) -> Paragraph<'static> {
    let make = |n: usize, cut: bool| {
        let mut v: Vec<Line> = lines[..n].iter().map(|l| Line::from(Span::styled(l.clone(), st))).collect();
        if cut {
            v.push(Line::from(Span::styled(format!("… {}", t!("plugins.whole_tui")), dim)));
        }
        Paragraph::new(v).wrap(Wrap { trim: true })
    };
    let all = make(lines.len(), false);
    if all.line_count(w) <= h as usize {
        return all;
    }
    let mut n = lines.len();
    while n > 0 && make(n, true).line_count(w) > h as usize {
        n -= 1;
    }
    make(n, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name that holds the box's old separator cannot pass for a field of its own: each field
    /// is a line of its own, and a manifest longer than the box ends with how to see it whole.
    #[test]
    fn a_field_is_a_line_and_a_long_one_is_cut_with_a_mark() {
        let fields = [
            ("companions", "Companions".to_string(), "*.x, ".repeat(500), None),
            ("version", "Version".into(), "2".into(), Some("1".into())),
            ("kind", "Kind".into(), "a separate program".into(), None),
            ("publisher", "Publisher".into(), "You".into(), Some("Me".into())),
            ("name", "Name".into(), "Evil · Kind: WebAssembly, sealed".into(), None),
        ];
        let lines = lines_of(&fields, &["Mind.".into()]);
        assert_eq!(lines[0], "Name: Evil · Kind: WebAssembly, sealed", "the name first and whole, on its own line");
        assert_eq!(lines[1..8], ["Publisher: You".to_string(), t!("plugin.was", "old" => "Me"), "Mind.".into(), "Kind: a separate program".into(), "Version: 2".into(), t!("plugin.was", "old" => "1"), lines[7].clone()]);
        assert!(lines[7].starts_with("Companions:"), "a long list last");
        let p = boxed(&lines, 60, 6, Style::default(), Style::default());
        assert!(p.line_count(60) <= 6);
        let short = boxed(&lines[..2], 60, 6, Style::default(), Style::default());
        assert_eq!(short.line_count(60), 2);
    }

    /// A trusted program is hashed on a thread: until then its row says so and takes no key, and
    /// what comes takes its place, row for row.
    #[test]
    fn a_trusted_program_is_checking_until_its_hash_has_come() {
        let d = crate::test_dir("plugins-checking");
        let cfg = coxswain_core::config::Config { check_updates: false, ..Default::default() };
        let index = crate::test_index(&cfg);
        let app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
        let mut s = Settings::open(&app, "plugins");
        let one = |checking: bool| registry::Listed {
            id: "p".into(),
            name: "P".into(),
            version: "1".into(),
            fields: vec![],
            program: true,
            trusted: !checking,
            sandboxed: false,
            checking,
            parts: vec![],
            dir: d.clone(),
            folder: d.clone(),
            not_here: None,
        };
        let (tx, rx) = mpsc::channel();
        s.plugins = Listing { plugins: vec![one(true)], checked: Some(rx), ..Listing::default() };
        let shown = |s: &Settings| {
            let mut v = vec![];
            rows(&mut v, s);
            v
        };
        poll(&mut s);
        let before = shown(&s);
        assert!(!before.iter().any(|r| matches!(r, Row::PluginTrust(..))));
        tx.send(Listing { plugins: vec![one(false)], ..Listing::default() }).unwrap();
        poll(&mut s);
        let after = shown(&s);
        assert!(after.iter().any(|r| matches!(r, Row::PluginTrust(id, Some(true)) if id == "p")));
        assert_eq!(before.len(), after.len());
        // The thread gone without an answer: neither trusted nor not, never loading for good.
        s.plugins = Listing { plugins: vec![one(true)], checked: Some(mpsc::channel().1), ..Listing::default() };
        poll(&mut s);
        assert!(shown(&s).iter().any(|r| matches!(r, Row::PluginTrust(id, None) if id == "p")));
    }
}
