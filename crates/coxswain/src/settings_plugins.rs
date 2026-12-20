//! Settings → Plugins in the terminal app (#1200), as the desktop app has it: the installed
//! plugins with their parts, *Install from file*, Remove, and which plugin shows which type of
//! file. A build with the `plugins` feature only (#863).

use crate::settings::{Mode, Row, Settings};
use crate::{App, Dialog};
use coxswain_core::config::{Key, KeyCode};
use coxswain_core::plugins::install::{self, Field, Package};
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
}

/// A package read and loaded on a thread for *Install from file*, with the version installed
/// already, or why it cannot be installed.
pub type Read = Result<(Box<Package>, Option<String>), String>;

pub fn load(app: &App) -> Listing {
    let (plugins, errors) = registry::list(&app.cfg.plugins);
    Listing { plugins, errors, types: registry::file_types(&app.cfg.plugins) }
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
/// separator), what matters for a yes first: its kind, permissions and companions, then the
/// rest as the install lists them.
fn fields_first(fields: &[Field]) -> Vec<String> {
    const FIRST: [&str; 5] = ["kind", "views", "edits", "permissions", "companions"];
    let line = |(_, k, v): &Field| format!("{k}: {v}");
    FIRST.iter().filter_map(|id| fields.iter().find(|f| f.0 == *id)).chain(fields.iter().filter(|f| !FIRST.contains(&f.0))).map(line).collect()
}

/// The manifest of the package waiting for a yes, a line each, the question first.
fn asked(pkg: &Package, old: &Option<String>) -> Vec<String> {
    let ask = match old {
        Some(old) => t!("plugin.replace_ask", "id" => pkg.manifest.id, "old" => old, "new" => pkg.manifest.version),
        None => t!("plugin.install_ask"),
    };
    std::iter::once(format!("{ask} {}", t!("plugins.tui_confirm"))).chain(fields_first(&pkg.shown())).collect()
}

/// A plugin's row, explained a line each: what Enter and Delete do first, then its manifest.
fn about(p: &registry::Listed) -> Vec<String> {
    let mut lines = vec![t!("plugins.tui_plugin")];
    lines.extend(p.not_here.clone());
    lines.extend(fields_first(&p.fields));
    lines.push(format!("{}: {}", t!("plugins.folder_label"), p.folder.display()));
    lines
}

/// The row's line of explanation.
pub fn explain(row: &Row) -> Option<String> {
    Some(match row {
        Row::Plugin(p) => about(p).join(" "),
        Row::PluginPart(..) => t!("plugins.tui_part"),
        Row::PluginText(..) => t!("plugins.tui_text"),
        Row::PluginInstall => format!("{} {}", t!("plugins.install_hint"), t!("plugins.tui_install")),
        Row::FileType(ft) if ft.by_bytes => format!("{} {}", t!("plugins.by_bytes_only"), t!("plugins.types_hint")),
        Row::FileType(_) => format!("{} {} [plugins] types · [plugins] off", t!("plugins.tui_type"), t!("plugins.types_hint")),
        _ => return None,
    })
}

/// While a mode of Plugins is on: what it says.
pub fn explain_mode(s: &Settings) -> Option<String> {
    match &s.mode {
        Mode::PluginShown(pkg, old) => Some(asked(pkg, old).join(" ")),
        Mode::PluginRemove(id) => {
            let p = s.plugins.plugins.iter().find(|p| p.id == *id)?;
            Some(format!("{} {}", t!("plugins.remove_confirm", "name" => p.name, "path" => p.folder.display()), t!("plugins.tui_remove")))
        }
        Mode::PluginReading(_) => Some(t!("common.loading")),
        Mode::PluginPath(_) => Some(t!("plugins.install_hint")),
        _ => None,
    }
}

/// What the explanation box shows a line each, cut when longer: the manifest shown or the
/// plugin's row.
pub fn whole(s: &Settings, row: Option<&Row>) -> Option<Vec<String>> {
    match (&s.mode, row) {
        (Mode::PluginShown(pkg, old), _) => Some(asked(pkg, old)),
        (Mode::Browse, Some(Row::Plugin(p))) => Some(about(p)),
        _ => None,
    }
}

/// A package read for *Install from file* has come from its thread.
pub fn poll(s: &mut Settings) {
    let Mode::PluginReading(rx) = &s.mode else { return };
    let got = match rx.try_recv() {
        Ok(got) => got,
        Err(mpsc::TryRecvError::Empty) => return,
        Err(mpsc::TryRecvError::Disconnected) => Err(t!("plugin.cancelled")),
    };
    s.mode = match got {
        Ok((pkg, old)) => Mode::PluginShown(pkg, old),
        Err(e) => {
            s.said = Some((e, true));
            Mode::Browse
        }
    };
}

impl App {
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
            Row::PluginPart(..) | Row::PluginText(..) | Row::FileType(_) => row,
            _ => return false,
        };
        let Some(path) = s.path.clone() else {
            s.said = Some((t!("err.no_config_folder"), true));
            return true;
        };
        let saved = match saved {
            Row::PluginPart(part, _, on) => registry::set_part(&path, part, !on),
            Row::PluginText(part, on) => registry::set_text(&path, part, !on),
            Row::FileType(ft) => {
                // The next choice: none (as it would be), Coxswain, then each plugin.
                let order: Vec<String> = ["".to_string(), COXSWAIN.to_string()].into_iter().chain(ft.parts.iter().map(|(p, _)| p.clone())).collect();
                let now = ft.chosen.clone().unwrap_or_default();
                let next = &order[(order.iter().position(|c| *c == now).unwrap_or(0) + 1) % order.len()];
                registry::set_choice(&path, &ft.key, next)
            }
            _ => unreachable!("the rows above"),
        };
        match saved {
            Ok(cfg) => {
                registry::set(&cfg.plugins);
                self.cfg = cfg;
                s.said = Some((t!("settings.saved", "path" => path.display()), false));
                s.plugins = load(self);
                // Find and Ask read a type with the plugin chosen for it now: the search
                // helper starts again once Settings closes.
                self.plugins_changed = true;
            }
            Err(e) => s.said = Some((e, true)),
        }
        true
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
                    std::thread::spawn(move || {
                        let read = Package::read(&at).and_then(|p| p.load().map(|_| p)).map(|p| {
                            let old = install::installed(&p.manifest.id).map(|r| r.map_or_else(|_| "?".into(), |(o, _)| o.version));
                            (Box::new(p), old)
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
            Mode::PluginShown(p, old) => match (key.code, ch) {
                _ if esc => s.said = Some((t!("plugin.cancelled"), false)),
                (KeyCode::Enter, _) => {
                    s.said = Some(match p.install(old.is_some()) {
                        Ok(at) => {
                            // Find and Ask read its types of file, once Settings closes.
                            self.plugins_changed = true;
                            (t!("plugin.installed", "path" => at.display()), false)
                        }
                        Err(e) => (e, true),
                    });
                    s.plugins = load(self);
                }
                _ => s.mode = Mode::PluginShown(p, old),
            },
            Mode::PluginRemove(id) => match key.code {
                _ if esc => {}
                KeyCode::Enter => {
                    s.said = Some(match install::remove(&id) {
                        Ok(()) => {
                            self.plugins_changed = true;
                            // Its choices go with it: none comes back for another plugin of that id.
                            match s.path.as_ref().map(|p| registry::forget(p, &id)) {
                                Some(Ok(cfg)) => {
                                    registry::set(&cfg.plugins);
                                    self.cfg = cfg;
                                    (t!("plugin.removed", "id" => id), false)
                                }
                                Some(Err(e)) => (e, true),
                                None => (t!("plugin.removed", "id" => id), false),
                            }
                        }
                        Err(e) => (e, true),
                    });
                    s.plugins = load(self);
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
        let fields: Vec<Field> = vec![
            ("name", "Name".into(), "Evil · Kind: WebAssembly, sealed".into()),
            ("kind", "Kind".into(), "a separate program".into()),
            ("reads", "Reads".into(), "x".repeat(4000)),
        ];
        let lines = fields_first(&fields);
        assert_eq!(lines[0], "Kind: a separate program", "the kind first");
        assert_eq!(lines[1], "Name: Evil · Kind: WebAssembly, sealed", "the name whole, on its own line");
        let p = boxed(&lines, 60, 6, Style::default(), Style::default());
        assert!(p.line_count(60) <= 6);
        let short = boxed(&lines[..2], 60, 6, Style::default(), Style::default());
        assert_eq!(short.line_count(60), 2);
    }
}
