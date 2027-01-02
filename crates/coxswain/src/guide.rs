//! The first-run guide in the terminal app (`coxswain_core::guide`): its four steps full screen
//! in the panel colours. ↑ ↓ choose, Space (or ← →) changes, Enter goes on, Backspace back, Esc
//! skips. Each change is written to config.toml at once, as in Settings.

use crate::ui::{dstyle, fit, frame, sty};
use crate::{App, Dialog};
use coxswain_core::config::Config;
use coxswain_core::guide::{self as cg, IMAGE_CHOICES, THEMES};
use coxswain_core::notices;
use coxswain_core::settings::{self as cs, Level};
use coxswain_core::state::AppState;
use coxswain_core::t;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use serde_json::{Map, Value};

#[derive(Default)]
pub struct Guide {
    pub step: usize,
    /// The row chosen in the step.
    pub cursor: usize,
    /// What the last change did: saved, copied, or why not.
    said: Option<(String, bool)>,
    /// A level that sends the files' text to a server: the question, and what a yes saves.
    ask: Option<(String, Map<String, Value>)>,
    /// The folder and file icon of the looks step were drawn: the notice that asks about them
    /// (`icons-check`) has nothing left to ask.
    icons_seen: bool,
}

impl Guide {
    /// Closed, done or skipped: not shown by itself again, nor the icon question when its icons
    /// were seen here.
    fn closed(&self, st: &mut AppState) {
        cg::seen(st);
        if self.icons_seen {
            notices::dismiss(st, notices::ICONS_CHECK);
        }
    }
}

/// What a row of a step changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Level(Level),
    Typing,
    Theme,
    Language,
    Icons,
    /// The line that installs a Nerd Font, to copy.
    Font,
    Updates,
    /// How the pulled images are kept up to date, and whether unused ones go.
    Images,
    Prune,
}

/// The rows of step `kind` (its number, `cg::plan`).
fn rows(kind: usize) -> Vec<Row> {
    match kind {
        2 => Level::ALL.into_iter().map(Row::Level).collect(),
        3 => [Row::Theme, Row::Language, Row::Icons].into_iter().chain(crate::settings::install_line("nerd-font").map(|_| Row::Font)).collect(),
        4 => vec![Row::Updates],
        5 => vec![Row::Images, Row::Prune],
        1 => vec![Row::Typing],
        _ => vec![],
    }
}

/// `text` on the terminal's clipboard (OSC 52): the terminal puts it there, over ssh too.
pub fn copy(text: &str) {
    use std::io::Write;
    // In Termux, Android's clipboard through Termux:API when it is there.
    if coxswain_core::termux::copy(text) {
        return;
    }
    use base64::Engine;
    let out = base64::engine::general_purpose::STANDARD.encode(text);
    let _ = write!(std::io::stdout(), "\x1b]52;c;{out}\x07");
    let _ = std::io::stdout().flush();
}

/// The next (or, `back`, the previous) of `all` after `now`.
fn next<'a>(all: &[&'a str], now: &str, back: bool) -> &'a str {
    let i = all.iter().position(|x| *x == now).unwrap_or(all.len() - 1);
    all[if back { (i + all.len() - 1) % all.len() } else { (i + 1) % all.len() }]
}

impl App {
    /// A key in the guide.
    pub fn guide_key(&mut self, mut g: Box<Guide>, key: coxswain_core::config::Key, esc: bool) {
        use coxswain_core::config::KeyCode;
        let plan = cg::plan(&self.cfg);
        let rows = rows(plan[g.step.min(plan.len() - 1)]);
        g.said = None;
        if let Some((_, changes)) = g.ask.take_if(|_| esc || key.code == KeyCode::Enter) {
            if !esc {
                self.guide_save(&mut g, &changes);
            }
            return self.dialog = Some(Dialog::Guide(g));
        }
        if g.ask.is_some() {
            return self.dialog = Some(Dialog::Guide(g));
        }
        match key.code {
            _ if esc => return Self::guide_close(&g),
            KeyCode::Enter if g.step + 1 >= plan.len() => return Self::guide_close(&g),
            KeyCode::Enter => (g.step, g.cursor) = (g.step + 1, 0),
            KeyCode::Backspace => (g.step, g.cursor) = (g.step.saturating_sub(1), 0),
            KeyCode::Up => g.cursor = g.cursor.saturating_sub(1),
            KeyCode::Down => g.cursor = (g.cursor + 1).min(rows.len().saturating_sub(1)),
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right => {
                if let Some(&row) = rows.get(g.cursor) {
                    return self.guide_change(g, row, key.code == KeyCode::Left);
                }
            }
            _ => {}
        }
        self.dialog = Some(Dialog::Guide(g));
    }

    fn guide_close(g: &Guide) {
        // A test never writes the user's state.
        let _ = AppState::edit_if(|st| ((), {
            g.closed(st);
            !cfg!(test)
        }));
    }

    fn guide_change(&mut self, mut g: Box<Guide>, row: Row, back: bool) {
        let set = |name: &str, v: Value| Map::from_iter([(name.to_string(), v)]);
        let changes = match row {
            Row::Level(l) => match cs::level_changes(l, &self.cfg.search, coxswain_core::meaning::installed_for(&self.cfg.search)) {
                Some(c) => {
                    use coxswain_core::meaning;
                    let old = &self.cfg.search;
                    let on = |k: &str, was| c.get(k).and_then(Value::as_bool).unwrap_or(was);
                    let new = coxswain_core::config::SearchConfig { text: on("search_text", old.text), meaning: on("search_meaning", old.meaning), ..old.clone() };
                    // Never read again here: the model stays.
                    if let Some(q) = meaning::may_ask(old, &new).then(|| meaning::change_notice(old, &new, Some(Default::default()))).flatten() {
                        g.ask = Some((q.why, c));
                        return self.dialog = Some(Dialog::Guide(g));
                    }
                    c
                }
                // A model to choose first: the search setup guide, then back here.
                None => {
                    self.setup_guide();
                    return self.dialog = Some(Dialog::Guide(g));
                }
            },
            Row::Typing => set("typing", if self.cfg.type_to_jump(false) { "command" } else { "find" }.into()),
            Row::Theme => set("tui_theme", next(&THEMES, &self.cfg.theme, back).into()),
            Row::Language => {
                let all: Vec<&str> = std::iter::once("auto").chain(coxswain_core::i18n::LANGUAGES.iter().map(|l| l.code)).collect();
                set("language", next(&all, &self.cfg.language, back).into())
            }
            Row::Icons => set("glyphs", if self.cfg.plain_glyphs() { "nerd" } else { "ascii" }.into()),
            Row::Updates => set("check_updates", (!self.cfg.check_updates).into()),
            Row::Images => set("image_updates", next(&IMAGE_CHOICES, if self.cfg.preview.image_updates == "ask-monthly" { "ask" } else { &self.cfg.preview.image_updates }, back).into()),
            Row::Prune => set("image_prune", (!self.cfg.preview.image_prune).into()),
            Row::Font => {
                let line = crate::settings::install_line("nerd-font").unwrap_or_default();
                copy(&line);
                g.said = Some((t!("guide.copied", "command" => line), false));
                return self.dialog = Some(Dialog::Guide(g));
            }
        };
        self.guide_save(&mut g, &changes);
        self.dialog = Some(Dialog::Guide(g));
    }

    fn guide_save(&mut self, g: &mut Guide, changes: &Map<String, Value>) {
        if let Some(path) = Config::path() {
            g.said = self.save_options(&path, changes).err().map(|e| (e, true));
        }
    }
}

/// Full screen, in the panel colours: the step's title, what it says, its rows, the keys.
pub fn draw(f: &mut Frame, app: &mut App) {
    let t = app.theme.clone();
    let Some(Dialog::Guide(g)) = &app.dialog else { return };
    let plan = cg::plan(&app.cfg);
    let (step, cursor, said) = (g.step.min(plan.len() - 1), g.cursor, g.said.clone());
    let ask = g.ask.as_ref().map(|(why, _)| format!("{why} Enter: {} · Esc: {}", t!("common.apply"), t!("common.cancel")));
    let inner = frame(f, app, f.area(), &cg::title(&plan, step));
    if inner.height < 6 || inner.width < 30 {
        return;
    }
    let base = dstyle(&t);
    let selected = sty(&t.dialog_input);
    let head = base.fg(sty(&t.header).fg.unwrap_or(Color::Reset)).add_modifier(Modifier::BOLD);
    let dim = base.add_modifier(Modifier::DIM);
    let red = base.fg(Color::Red);
    let w = inner.width.saturating_sub(4) as usize;
    let cfg = &app.cfg;
    let para = |s: String| Line::from(Span::raw(s));
    let mut lines: Vec<Line> = vec![];
    let row = |i: usize, text: String| Line::from(Span::styled(fit(&format!(" {text}"), w), if i == cursor { selected } else { base }));
    match plan[step] {
        1 => {
            lines.push(para(t!("guide.panels_intro")));
            lines.push(Line::from(""));
            for (label, key) in cg::keys(cfg) {
                lines.push(Line::from(vec![Span::styled(format!("  {key:<10}"), head), Span::raw(label)]));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(t!("guide.panels_more"), dim)));
            lines.push(Line::from(Span::styled(coxswain_core::guide::menu_line(&app.cfg), dim)));
            lines.push(Line::from(Span::styled(coxswain_core::guide::features_line(&app.cfg), dim)));
            lines.push(Line::from(""));
            let typing = if cfg.type_to_jump(false) { t!("settings.typing_find") } else { t!("settings.typing_command") };
            lines.push(row(0, format!("{}: ‹ {typing} ›", t!("setting.typing"))));
        }
        2 => {
            lines.push(para(t!("guide.find_intro", "key" => app.key_label(coxswain_core::config::Action::Search))));
            lines.push(Line::from(""));
            let now = cs::level(&cfg.search);
            for (i, l) in Level::ALL.into_iter().enumerate() {
                let mark = if now == Some(l) { "(•)" } else { "( )" };
                lines.push(row(i, format!("{mark} {}", t!(&format!("settings.level.{}", l.id())))));
                lines.push(Line::from(Span::styled(fit(&format!("      {}", t!(&format!("settings.level.{}.hint", l.id()))), w), dim)));
            }
            lines.push(Line::from(""));
            lines.push(match ask {
                Some(ask) => Line::from(Span::styled(ask, red)),
                None => Line::from(Span::styled(t!("guide.find_setup"), dim)),
            });
        }
        3 => {
            lines.push(para(t!("guide.looks_intro")));
            lines.push(Line::from(""));
            // As Settings names them; a theme of the user's own by its name.
            let lang = crate::settings::choice_label("language", &cfg.language);
            let theme = crate::settings::choice_label("tui_theme", &cfg.theme);
            let icons = if cfg.plain_glyphs() { t!("settings.glyphs_ascii") } else { t!("settings.glyphs_nerd") };
            lines.push(row(0, format!("{}: ‹ {theme} ›", t!("setting.tui_theme"))));
            lines.push(row(1, format!("{}: ‹ {lang} ›", t!("setting.language"))));
            lines.push(row(2, format!("{}: ‹ {icons} ›", t!("setting.glyphs"))));
            if let Some(line) = crate::settings::install_line("nerd-font") {
                lines.push(row(3, format!("{} {line}", t!("guide.icons_install"))));
            }
            lines.push(Line::from(""));
            // The terminal's font is the terminal's: the user can see whether it has the icons.
            if !cfg.plain_glyphs() {
                lines.push(Line::from(vec![Span::styled("  \u{f07b} \u{f15b}  ", head), Span::raw(t!("guide.icons_unknown"))]));
            }
            lines.push(Line::from(Span::styled(t!("guide.looks_more"), dim)));
        }
        5 => {
            lines.push(para(t!("guide.images_intro")));
            lines.push(Line::from(""));
            let now = crate::settings::choice_label("image_updates", &cfg.preview.image_updates);
            lines.push(row(0, format!("{}: ‹ {now} ›", t!("setting.image_updates"))));
            let mark = if cfg.preview.image_prune { "[x]" } else { "[ ]" };
            lines.push(row(1, format!("{mark} {}", t!("setting.image_prune"))));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(t!("guide.images_where"), dim)));
        }
        _ => {
            lines.push(para(t!("guide.privacy_intro")));
            lines.push(Line::from(""));
            let mark = if cfg.check_updates { "[x]" } else { "[ ]" };
            lines.push(row(0, format!("{mark} {} (api.github.com)", t!("guide.privacy_update"))));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(t!("guide.privacy_now"), head)));
            let out = cs::outbound(cfg);
            if out.is_empty() {
                lines.push(para(format!("  {}", t!("settings.privacy_nothing"))));
            }
            for o in out {
                let local = if o.local { format!(" ({})", t!("settings.privacy_local")) } else { String::new() };
                lines.push(para(format!("  {} → {}{local}", o.what, o.to)));
            }
            lines.push(Line::from(""));
            lines.push(para(coxswain_core::features::with_keys(cfg, &t!("guide.modules_tui"))));
            lines.push(Line::from(Span::styled(coxswain_core::features::with_keys(cfg, &t!("guide.again_tui")), dim)));
        }
    }
    let body = Rect { x: inner.x + 2, y: inner.y + 1, width: inner.width.saturating_sub(4), height: inner.height.saturating_sub(3) };
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
    let (line, st) = match said {
        Some((s, bad)) => (s, if bad { red } else { dim }),
        None => (t!(if step + 1 < plan.len() { "guide.keys_tui" } else { "guide.keys_tui_last" }), dim),
    };
    f.render_widget(Paragraph::new(fit(&line, w)).style(st), Rect { x: inner.x + 2, y: inner.bottom() - 1, width: w as u16, height: 1 });
    // Only what reached the screen: a low window cuts the line with the icons off.
    let drawn = body.intersection(f.area()).positions().any(|p| f.buffer_mut()[p].symbol() == "\u{f15b}");
    if let Some(Dialog::Guide(g)) = &mut app.dialog {
        g.icons_seen |= drawn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coxswain_core::config::{Key, KeyCode};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn guide_goes_through_four_steps_and_skips() {
        let d = crate::test_dir("panels");
        let cfg = Config { check_updates: false, language: "en-GB".into(), ..Config::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d, index).unwrap();
        app.dialog = Some(Dialog::Guide(Box::default()));
        let key = |app: &mut App, code| app.dialog_key(Key::new(code, false, false, false));
        let screen = |app: &mut App| {
            let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
            term.draw(|f| crate::ui::draw(f, app)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..24).map(|y| (0..80).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        let steps = cg::plan(&app.cfg).len();
        for n in 1..=steps {
            let scr = screen(&mut app);
            assert!(scr.contains(&format!("{n} of {steps}")), "{scr}");
            assert!(scr.contains("Esc"), "the keys are said:\n{scr}");
            if n < steps {
                key(&mut app, KeyCode::Enter);
            }
        }
        assert!(screen(&mut app).contains("ask GitHub"), "step 4: the update check");
        key(&mut app, KeyCode::Backspace);
        assert!(matches!(&app.dialog, Some(Dialog::Guide(g)) if g.step == steps - 2));
        key(&mut app, KeyCode::Esc);
        assert!(app.dialog.is_none(), "Esc skips the rest");
        // A level that starts sending the files' text to a server set already is asked about.
        (app.cfg.search.text, app.cfg.search.meaning) = (true, false);
        (app.cfg.search.meaning_engine, app.cfg.search.meaning_url, app.cfg.search.meaning_model) = ("openai".into(), "http://box:8080/v1".into(), "m".into());
        app.dialog = Some(Dialog::Guide(Box::new(Guide { step: 1, cursor: Level::ALL.iter().position(|l| *l == Level::Meaning).unwrap(), ..Guide::default() })));
        key(&mut app, KeyCode::Char(' '));
        let scr = screen(&mut app);
        assert!(scr.contains("box:8080") && scr.contains("Apply"), "{scr}");
        key(&mut app, KeyCode::Char(' '));
        assert!(matches!(&app.dialog, Some(Dialog::Guide(g)) if g.ask.is_some()), "only Enter is a yes");
        key(&mut app, KeyCode::Esc);
        assert!(matches!(&app.dialog, Some(Dialog::Guide(g)) if g.ask.is_none() && g.step == 1), "Esc keeps the level, not the guide's end");
        assert!(!app.cfg.search.meaning);
        assert_eq!(next(&THEMES, "nc", false), "midnight");
        assert_eq!(next(&THEMES, "cyber", true), "nord");
    }

    /// Whoever saw the two icons in the guide is not asked about them again; whoever skipped it
    /// before them, or had them cut off by a low window still is.
    #[test]
    fn the_icon_question_goes_to_those_who_did_not_see_the_icons_in_the_guide() {
        let d = crate::test_dir("guide-icons");
        let cfg = Config { glyphs_unset: true, language: "en-GB".into(), ..Config::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d, index).unwrap();
        let looks = cg::plan(&app.cfg).iter().position(|k| *k == 3).unwrap();
        // The guide drawn at each step up to `last` in a window `height` lines high, then closed.
        let mut asked = |last: usize, height: u16| {
            app.dialog = Some(Dialog::Guide(Box::default()));
            for step in 0..=last {
                if step > 0 {
                    app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
                }
                Terminal::new(TestBackend::new(80, height)).unwrap().draw(|f| crate::ui::draw(f, &mut app)).unwrap();
            }
            let Some(Dialog::Guide(g)) = &app.dialog else { panic!("no guide") };
            let mut st = AppState::default();
            g.closed(&mut st);
            assert!(st.guide_seen);
            notices::all(&app.cfg, &Default::default(), &st, true).iter().any(|n| n.id == notices::ICONS_CHECK)
        };
        assert!(asked(looks - 1, 24), "skipped before the icons");
        assert!(!asked(looks, 24), "skipped at the icons");
        assert!(!asked(looks + 1, 24), "gone past them");
        assert!(asked(looks, 9), "the icons cut off");
    }
}
