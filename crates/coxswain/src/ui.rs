//! Drawing. Everything here reads `App`; the only writes are scroll offsets and hit areas.

use crate::{App, Dialog};
use coxswain_core::{t, tn};
use coxswain_core::config::{self, Action, Key, KeyCode};
use coxswain_core::git::Kind;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use std::str::FromStr;
use unicode_width::UnicodeWidthChar;

pub(crate) fn sty(s: &config::Style) -> Style {
    // `#rrggbb`, what the themes write, read directly: `Color::from_str` tries the colour
    // names first, which costs more than the rest of a row's drawing.
    let color = |c: &str| match c.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|h| u32::from_str_radix(h, 16).ok()) {
        Some(n) => Some(Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)),
        _ => (!c.is_empty()).then(|| Color::from_str(c).ok()).flatten(),
    };
    let mut out = Style::default();
    if let Some(c) = color(&s.fg) {
        out = out.fg(c);
    }
    if let Some(c) = color(&s.bg) {
        out = out.bg(c);
    }
    if s.bold {
        out = out.add_modifier(Modifier::BOLD);
    }
    out
}

/// `s` with each control character (a newline, a tab, an escape in a file's name) as `?`, as
/// `ls` shows them: printed, they would move the cursor or talk to the terminal.
pub(crate) fn printable(s: &str) -> std::borrow::Cow<'_, str> {
    if s.chars().any(char::is_control) {
        s.chars().map(|c| if c.is_control() { '?' } else { c }).collect::<String>().into()
    } else {
        s.into()
    }
}

/// The columns a text takes in a terminal: the sum of its letters', each in a cell of its own,
/// as the terminal and ratatui place them. `UnicodeWidthStr` counts Arabic lam-alef as one
/// column (a ligature), which pushed a Persian "بالاتر" one column past its border.
// ponytail: letters, not grapheme clusters; an emoji with a variation selector may differ.
pub(crate) trait Cols {
    fn width(&self) -> usize;
}

impl Cols for str {
    fn width(&self) -> usize {
        self.chars().map(|c| c.width().unwrap_or(0)).sum()
    }
}

/// Cut to `w` columns, marking the cut with `…`; pad to exactly `w`.
pub(crate) fn fit(s: &str, w: usize) -> String {
    let s = &*printable(s);
    if s.width() <= w {
        return format!("{s}{}", " ".repeat(w - s.width()));
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    format!("{out}{}", " ".repeat(w.saturating_sub(used + 1)))
}

/// `s` centred in `w` columns, by display width: a CJK letter takes two, which `{:^w$}` miscounts.
fn center(s: &str, w: usize) -> String {
    let s = &*printable(s);
    let gap = w.saturating_sub(s.width());
    format!("{}{s}{}", " ".repeat(gap / 2), " ".repeat(gap - gap / 2))
}

/// `s` against the right edge of `w` columns, cut to fit.
fn right(s: &str, w: usize) -> String {
    fit(&format!("{}{s}", " ".repeat(w.saturating_sub(s.width()))), w)
}

/// `s` for the middle of a border `w` wide whose ends hold `left` and `right` columns of titles:
/// cut so that, centred, it stays clear of both (the git line on ZFS keeps its branch); none
/// when too little is left to say anything.
fn centred_between(s: &str, w: usize, left: usize, right: usize) -> Option<String> {
    // The corners, both ends' titles as wide as the wider one, and the spaces around `s`.
    let room = w.saturating_sub(2 + 2 * left.max(right) + 2);
    if s.width() <= room {
        Some(s.to_string())
    } else if room >= 12 {
        Some(fit(s, room).trim_end().to_string())
    } else {
        None
    }
}

/// `fit`, cutting the text before its last ` · ` part, which stays whole while it fits: the
/// Find kind line keeps "Tab: About this" on a narrow terminal (#1262).
fn fit_keeping_end(s: &str, w: usize) -> String {
    match s.rsplit_once(" · ") {
        Some((text, end)) if s.width() > w && end.width() + 4 < w => format!("{} · {end}", fit(text, w - end.width() - 3).trim_end()),
        _ => fit(s, w),
    }
}

/// Keep the tail of a path, which is the informative part.
pub(crate) fn fit_left(s: &str, w: usize) -> String {
    let s = &*printable(s);
    if s.width() <= w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut used = 1;
    let mut start = chars.len();
    while start > 0 && used + chars[start - 1].width().unwrap_or(0) <= w {
        start -= 1;
        used += chars[start].width().unwrap_or(0);
    }
    format!("…{}", chars[start..].iter().collect::<String>())
}

/// `fit`, but one too long is cut in its middle: why something failed names a path first or last.
pub(crate) fn fit_ends(s: &str, w: usize) -> String {
    if printable(s).width() <= w {
        return fit(s, w);
    }
    // One column more: its own `…` goes.
    let end = fit_left(s, w * 2 / 3 + 1);
    fit(&format!("{}{}", fit(s, w - w * 2 / 3).trim_end(), end.trim_start_matches('…')), w)
}

/// `fit`, for a line being typed: `before` the cursor (`▏`) and `after` it. One too long is cut at
/// its start, the prompt first, then what is typed, so that the cursor stays in sight. What
/// follows the cursor goes first.
pub(crate) fn fit_typed(before: &str, after: &str, w: usize) -> String {
    if printable(before).width() + 1 + usize::from(!after.is_empty()) <= w {
        fit(&format!("{before}▏{after}"), w)
    } else {
        fit(&fit_left(&format!("{before}▏"), w), w)
    }
}

pub(crate) fn size(n: u64) -> String {
    coxswain_core::i18n::digits(size_latin(n))
}

fn size_latin(n: u64) -> String {
    if n < 100_000_000 {
        return n.to_string();
    }
    let mut v = n as f64;
    for unit in ["K", "M", "G", "T", "P"] {
        v /= 1024.0;
        if v < 10_000.0 {
            return format!("{v:.0}{unit}");
        }
    }
    format!("{v:.0}E")
}

pub(crate) fn date(secs: u64) -> String {
    coxswain_core::i18n::digits(coxswain_core::clock::local(secs as i64, "%Y-%m-%d %H:%M").unwrap_or_default())
}

pub fn draw(f: &mut Frame, app: &mut App) {
    // A long message on the status line takes the lines it needs, four at most: it is often
    // why something did not open, and cut it would not say.
    let status_h = status_text(app).map_or(1, |s| wrap(&s, f.area().width as usize).len().clamp(1, 4)) as u16;
    let [main, cmd, keys] = Layout::vertical([Constraint::Min(0), Constraint::Length(status_h), Constraint::Length(1)]).areas(f.area());
    let [l, r] = Layout::horizontal([Constraint::Percentage(50); 2]).areas(main);
    let (l, r) = (tab_line(f, app, 0, l), tab_line(f, app, 1, r));
    app.areas = [l, r];
    panel(f, app, 0, l);
    panel(f, app, 1, r);
    cmdline(f, app, cmd);
    keybar(f, app, keys);
    let theme = app.theme.clone();
    match &mut app.dialog {
        Some(Dialog::GitConfig(v)) => v.draw(f, &theme),
        Some(Dialog::Replace(v)) => v.draw(f, &theme),
        Some(Dialog::Attrs(v)) => v.draw(f, &theme),
        Some(Dialog::Sync(v)) => v.draw(f, &theme),
        Some(Dialog::View { v, .. }) => v.draw(f, &theme),
        Some(Dialog::Edit { e, .. }) => e.draw(f, &theme),
        Some(Dialog::Compare(v)) => v.draw(f, &theme),
        Some(Dialog::Space(v)) => v.draw(f, &theme),
        Some(Dialog::Preview(v)) => v.draw(f, &theme),
        Some(Dialog::Settings(_)) => crate::settings::draw(f, app),
        Some(Dialog::Guide(_)) => crate::guide::draw(f, app),
        // A preview's menus and F1: over the preview, which stays in sight.
        Some(Dialog::Menu { back: Some(b), .. }) if matches!(**b, Dialog::Preview(_)) => {
            if let Dialog::Preview(v) = &mut **b {
                v.draw(f, &theme);
            }
            dialog(f, app)
        }
        // A guide page's action menu: over the page, which stays in sight.
        Some(Dialog::Menu { back: Some(b), .. }) if matches!(**b, Dialog::View { .. }) => {
            if let Dialog::View { v, .. } = &mut **b {
                v.draw(f, &theme);
            }
            dialog(f, app)
        }
        Some(_) => dialog(f, app),
        None => {}
    }
    // Whatever was drawn without `fit` (a dialog's text, an error): no control character
    // reaches the terminal, where it would move the cursor or start an escape sequence. Drawn
    // as taking no room, it rides along in the cell before it; taken out, the row stays even.
    // A sixel picture (`pictures`) is the one sequence let through: it is marked as one column.
    for cell in f.buffer_mut().content.iter_mut() {
        if !matches!(cell.diff_option, ratatui::buffer::CellDiffOption::ForcedWidth(_)) && cell.symbol().chars().any(char::is_control) {
            let clean: String = cell.symbol().chars().filter(|c| !c.is_control()).collect();
            cell.set_symbol(if clean.is_empty() { " " } else { &clean });
        }
    }
}

/// The name a tab goes by: its folder's last part, the whole path at a top folder.
pub fn tab_name(dir: &std::path::Path) -> String {
    dir.file_name().map_or_else(|| dir.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

/// A side with more than one tab: its tab line, ` 1 rocket │ 2 src `, the one shown in the
/// theme's `tab_active` colours, the others in `tab`, each cut to share the width. The rest of
/// `area` is the panel's. With one tab nothing is drawn: the panel is as it always was.
fn tab_line(f: &mut Frame, app: &mut App, side: usize, area: Rect) -> Rect {
    let (dirs, active) = app.tab_dirs(side);
    if dirs.len() < 2 || area.height < 8 {
        app.tab_hits[side] = None;
        return area;
    }
    let t = &app.theme;
    let (on, off) = (sty(&t.tab_active), sty(&t.tab));
    let border = sty(&t.border).bg(sty(&t.panel).bg.unwrap_or(Color::Reset));
    let n = dirs.len();
    // Each tab its share, " 9 name ", and a bar between.
    let share = (usize::from(area.width).saturating_sub(n - 1) / n).max(4);
    let mut spans = vec![];
    let mut hits = vec![];
    let mut x = area.x;
    // More than fit: the line starts late enough for the one shown to be on it.
    let room = (usize::from(area.width) + 1) / (share + 1);
    let first = (active + 1).saturating_sub(room.max(1));
    for (i, d) in dirs.iter().enumerate().skip(first) {
        let label = format!(" {} {} ", i + 1, tab_name(d));
        let w = label.width().min(share);
        if usize::from(x - area.x) + w > usize::from(area.width) {
            break;
        }
        let text = if label.width() > w { format!("{} ", fit(label.trim_end(), w - 1).trim_end()) } else { label };
        let text = fit(&text, w);
        spans.push(Span::styled(text, if i == active { on } else { off }));
        hits.push((x, x + w as u16, i));
        x += w as u16;
        if i + 1 < n && x < area.x + area.width {
            spans.push(Span::styled("│", border));
            x += 1;
        }
    }
    let row = Rect { height: 1, ..area };
    f.render_widget(Paragraph::new(Line::from(spans)).style(sty(&t.panel)), row);
    app.tab_hits[side] = Some((row, hits));
    Rect { y: area.y + 1, height: area.height - 1, ..area }
}

/// What a panel's folder is, as its title's badge says: what its path says at once (`of`), and
/// what git or the disk must be asked once per folder, on a thread (`read`), `None` until then.
#[derive(Clone)]
pub enum Place {
    /// Inside an archive; `true` inside an archive inside another (read-only). Once read:
    /// whether it is read-only (a disk image), and a container image's tag.
    Archive(bool, Option<(bool, Option<String>)>),
    /// With what a list against the upstream is against (`history::upstream_line`).
    History(coxswain_core::history::At, Option<String>),
    /// A dataset's list of snapshots.
    Snapshots,
    /// The system's bin: what it holds (`bin::summary_text`).
    Bin(Option<String>),
    /// Cloud storage (`storage`): read-only.
    Storage,
    Plain,
}

impl Place {
    /// What `dir` is, with what must be read left out.
    pub fn of(dir: &std::path::Path) -> Place {
        if coxswain_core::storage::inside(dir) {
            Place::Storage
        } else if coxswain_core::archive::split(dir).is_some() {
            Place::Archive(coxswain_core::archive::nested_dir(dir), None)
        } else if let Some(at) = coxswain_core::history::split(dir) {
            Place::History(at, None)
        } else if coxswain_core::zfs::split(dir).is_some() {
            Place::Snapshots
        } else if coxswain_core::bin::is_bin(dir) {
            Place::Bin(None)
        } else {
            Place::Plain
        }
    }

    /// Whether `read` has something to read for it.
    pub fn unread(&self) -> bool {
        match self {
            Place::Archive(_, facts) => facts.is_none(),
            Place::History(at, None) => at.scope == coxswain_core::history::Scope::Upstream && at.commit.is_none(),
            Place::Bin(what) => what.is_none(),
            _ => false,
        }
    }

    /// `of` with what it left out read: git asked against the upstream, the archive's file
    /// looked at, the bin counted. Seconds on a big repository: on a thread.
    pub fn read(dir: &std::path::Path) -> Place {
        match Place::of(dir) {
            Place::Archive(nested, _) => {
                let archive = coxswain_core::archive::split(dir).map(|(a, _)| a);
                let ro = nested || archive.as_deref().is_some_and(coxswain_core::archive::read_only);
                let tag = archive.as_deref().filter(|a| coxswain_core::archive::is_image(a)).and_then(coxswain_core::container_image::title);
                Place::Archive(nested, Some((ro, tag)))
            }
            Place::History(at, _) => {
                let line = (at.scope == coxswain_core::history::Scope::Upstream && at.commit.is_none()).then(|| coxswain_core::history::upstream_line(&at.base)).flatten();
                Place::History(at, line)
            }
            Place::Bin(_) => Place::Bin(Some(coxswain_core::bin::summary_text(&coxswain_core::bin::summary()))),
            other => other,
        }
    }
}

/// Widths of the git glyph, name, size and date columns in a panel `w` wide (date 0 when narrow).
pub fn header_cols(w: usize) -> (usize, usize, usize, usize) {
    let (gw, sw, dw) = (2, 9, if w >= 44 { 16 } else { 0 });
    (gw, w.saturating_sub(gw + sw + 1 + if dw > 0 { dw + 1 } else { 0 }), sw, dw)
}

/// A header label centred in `w` columns; the sorted column's arrow always shows: the label is
/// cut to `w - 2` first.
fn header_label(label: &str, sorted: Option<bool>, w: usize) -> String {
    let text = match sorted {
        Some(reverse) => format!("{} {}", fit(label, w.saturating_sub(2)).trim_end(), if reverse { '\u{25B2}' } else { '\u{25BC}' }),
        None => label.to_string(),
    };
    fit(&center(&text, w), w)
}

/// The key a click at column `x` (from the panel's left inner edge) of the header sorts by;
/// none in a panel too small for `panel` to draw its header.
pub fn header_key(w: usize, x: usize) -> Option<coxswain_core::fs::SortKey> {
    let (gw, nw, sw, dw) = header_cols(w);
    if w < 12 {
        None
    } else if x < gw {
        None
    } else if x < gw + nw {
        Some(coxswain_core::fs::SortKey::Name)
    } else if x == gw + nw {
        None
    } else if x < gw + nw + 1 + sw {
        Some(coxswain_core::fs::SortKey::Size)
    } else {
        (dw > 0 && x > gw + nw + sw + 1).then_some(coxswain_core::fs::SortKey::Time)
    }
}

impl crate::Panel {
    /// Sort by `key`; the same key again reverses.
    pub fn sort_by(&mut self, key: coxswain_core::fs::SortKey) {
        self.reverse = self.sort == key && !self.reverse;
        self.sort = key;
        self.resort();
    }
}

fn panel(f: &mut Frame, app: &mut App, side: usize, area: Rect) {
    // What drawing needs from the disk, read when the folder or the symlink under the cursor
    // is new, not at every frame.
    let p = &app.panels[side];
    if p.place.as_ref().is_none_or(|(d, _)| *d != p.dir) {
        let (dir, place) = (p.dir.clone(), Place::of(&p.dir));
        if place.unread() {
            app.read_place(dir.clone());
        }
        let p = &mut app.panels[side];
        p.models = Some((dir.clone(), coxswain_core::local_models::names(&dir)));
        p.place = Some((dir, place));
    }
    let p = &mut app.panels[side];
    if let Some(e) = p.current().filter(|e| e.is_symlink)
        && p.link.as_ref().is_none_or(|(at, _)| *at != e.path)
    {
        p.link = Some((e.path.clone(), std::fs::read_link(&e.path).ok()));
    }
    let t = &app.theme;
    let active = side == app.active && app.dialog.is_none();
    let (base, border) = (sty(&t.panel), sty(&t.border).bg(sty(&t.panel).bg.unwrap_or(Color::Reset)));
    let p = &app.panels[side];

    let title_style = if side == app.active { sty(&t.cursor) } else { border };
    // Inside an archive the title says so, so a copy out is not taken for one between folders.
    // So is a history, with the commit looked into.
    let place = p.place.as_ref().map_or(&Place::Plain, |(_, pl)| pl);
    // `..` out of an archive or the bin is no folder above to size (#1269).
    let up_plain = matches!(place, Place::Archive(..) | Place::Bin(_));
    let dir = match place {
        // Until the archive's file is looked at (`Place::read`), the folder alone.
        Place::Archive(_, None) => p.dir.to_string_lossy().into_owned(),
        // A disk image (CHM, CBR) says it is read-only instead.
        Place::Archive(_, Some((ro, tag))) => {
            let badge = if *ro { t!("dialogs.readonly") } else { t!("archive.badge") };
            // A container image says which: its tag.
            match tag {
                Some(tag) => format!("{} [{tag} · {badge}]", p.dir.to_string_lossy()),
                None => format!("{} [{badge}]", p.dir.to_string_lossy()),
            }
        }
        Place::History(at, _) => match (&at.commit, at.view) {
            (Some(c), _) => format!("{} [{}]", p.dir.to_string_lossy(), t!("history.badge_at", "commit" => &c[..c.len().min(7)])),
            // Only git's history has scopes to switch between.
            (None, coxswain_core::history::View::History) if !coxswain_core::history::scoped(&at.base) => p.dir.to_string_lossy().into_owned(),
            (None, coxswain_core::history::View::History) => {
                // Which commits, and the key that lists the others.
                let key = app.key_label(Action::HistoryAll);
                let badge = match at.scope {
                    coxswain_core::history::Scope::All => t!("history.badge_all", "key" => key),
                    coxswain_core::history::Scope::Branch => t!("history.badge_branch", "key" => key),
                    coxswain_core::history::Scope::Upstream => t!("history.badge_upstream", "key" => app.key_label(Action::HistoryUpstream)),
                };
                format!("{} [{badge}]", p.dir.to_string_lossy())
            }
            (None, coxswain_core::history::View::Branches) => format!("{} [{}]", p.dir.to_string_lossy(), t!("branches.badge")),
            (None, coxswain_core::history::View::Worktrees) => format!("{} [{}]", p.dir.to_string_lossy(), t!("worktrees.badge")),
        },
        // The bin: what it holds, and the key of its actions.
        // Cloud storage: where in it, and that it is read-only.
        Place::Storage => format!("{} [{}]", storage_title(&p.dir), t!("storage.badge", "key" => app.key_label(Action::Copy))),
        Place::Bin(Some(what)) => format!("{} [{what} · {}]", t!("sidebar.bin"), t!("bin.badge_keys", "key" => app.key_label(Action::ActionMenu))),
        Place::Bin(None) => format!("{} [{}]", t!("sidebar.bin"), t!("bin.badge_keys", "key" => app.key_label(Action::ActionMenu))),
        // Among a dataset's snapshots: which, of which dataset.
        _ => match (coxswain_core::zfs::in_snapshot(&p.dir), matches!(place, Place::Snapshots).then_some(()), &p.package) {
            (Some(s), ..) => {
                let ds = p.zfs.as_ref().map_or(String::new(), |f| f.dataset.clone());
                format!("{} [{}]", p.dir.to_string_lossy(), t!("zfs.badge_at", "name" => s.name, "dataset" => ds))
            }
            (_, Some(_), _) => format!("{} [{}]", p.dir.to_string_lossy(), t!("zfs.badge_list", "dataset" => p.zfs.as_ref().map_or("", |f| f.dataset.as_str()))),
            (.., Some(pkg)) => format!("{} [{}]", p.dir.to_string_lossy(), t!("pkg.badge", "name" => pkg)),
            _ => p.dir.to_string_lossy().into_owned(),
        },
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(border)
        .style(base)
        .title(Line::from(Span::styled(format!(" {} ", fit_left(&dir, area.width.saturating_sub(6) as usize)), title_style)).centered());
    let mut git_w = 0;
    if let Some(g) = &p.git {
        let prompt = g.prompt(&app.glyphs);
        git_w = prompt.width() + 2;
        block = block.title_bottom(Line::from(Span::styled(format!(" {prompt} "), sty(&t.git_branch))).left_aligned());
    }
    let sort = match p.sort {
        coxswain_core::fs::SortKey::Name => "n",
        coxswain_core::fs::SortKey::Ext => "x",
        coxswain_core::fs::SortKey::Time => "t",
        coxswain_core::fs::SortKey::Size => "s",
        coxswain_core::fs::SortKey::Commit => "c",
    };
    let sort = if p.reverse { sort.to_uppercase() } else { sort.to_string() };
    // On ZFS: the dataset, its compression ratio and its space, between the git line and the sort.
    // Against the upstream: which, how far ahead and behind, and the last fetch.
    let upstream = match &p.place {
        Some((_, Place::History(_, Some(line)))) => Some(line.clone()),
        _ => None,
    };
    if let Some(u) = upstream.and_then(|u| centred_between(&u, area.width as usize, git_w, sort.width() + 2)) {
        block = block.title_bottom(Line::from(Span::styled(format!(" {u} "), border)).centered());
    } else if let Some(z) = p.zfs.as_ref().and_then(|z| centred_between(&crate::App::zfs_line(z), area.width as usize, git_w, sort.width() + 2)) {
        block = block.title_bottom(Line::from(Span::styled(format!(" {z} "), border)).centered());
    }
    block = block.title_bottom(Line::from(Span::styled(format!(" {sort} "), border)).right_aligned());
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height < 4 || inner.width < 12 {
        return;
    }

    // Columns: git glyph | name | size | date
    let w = inner.width as usize;
    let show_date = w >= 44;
    let (gw, nw, sw, dw) = header_cols(w);
    let bar = Span::styled("│", border);

    let header = {
        let hs = sty(&t.header).bg(base.bg.unwrap_or(Color::Reset));
        let mark = |key: coxswain_core::fs::SortKey| (p.sort == key).then_some(p.reverse);
        let mut v = vec![Span::styled(" ".repeat(gw), hs), Span::styled(header_label(&t!("tui.col.name"), mark(coxswain_core::fs::SortKey::Name), nw), hs), bar.clone(), Span::styled(header_label(&t!("tui.col.size"), mark(coxswain_core::fs::SortKey::Size), sw), hs)];
        if show_date {
            v.push(bar.clone());
            v.push(Span::styled(header_label(&t!("tui.col.modified"), mark(coxswain_core::fs::SortKey::Time), dw), hs));
        }
        Line::from(v)
    };
    f.render_widget(Paragraph::new(header), Rect { height: 1, ..inner });

    // An error wider than the panel wraps onto up to four rows, taken from the list: it is
    // read whole where it happened, not only on the status line.
    let errs: Vec<String> = app.panels[side].error.as_ref().map_or_else(Vec::new, |e| {
        let mut l = wrap(&coxswain_core::fs::plain_words(e), w);
        let most = (inner.height as usize).saturating_sub(4).div_ceil(2).clamp(1, 4);
        if l.len() > most {
            l.truncate(most);
            if let Some(last) = l.last_mut() {
                *last = format!("{}…", fit(last, w.saturating_sub(1)).trim_end());
            }
        }
        l
    });
    let rows = (inner.height as usize).saturating_sub(2 + errs.len().max(1));
    let p = &mut app.panels[side];
    p.page = rows;
    if p.cursor < p.offset {
        p.offset = p.cursor;
    } else if p.cursor >= p.offset + rows {
        p.offset = p.cursor + 1 - rows;
    }
    p.offset = p.offset.min(p.entries.len().saturating_sub(rows));
    let p = &app.panels[side];

    let plain = app.cfg.plain_glyphs().then_some(&app.glyphs);
    // A history's list of commits: the graph's rows for the commits in view (`..` is none),
    // worked out in core as far down as this.
    let graph = match p.place.as_ref().map(|(_, pl)| pl) {
        Some(Place::History(at, _)) if at.commit.is_none() && at.view == coxswain_core::history::View::History => coxswain_core::history::graph(&p.dir, p.offset.saturating_sub(1), p.offset + rows),
        _ => vec![],
    };
    // As many lanes as the widest row in view, at most a third of the name column.
    let lanes = graph.iter().map(|r| r.width()).max().unwrap_or(0).min((nw / 6).max(1) as u16);
    let colours = [&t.git_branch, &t.git_added, &t.git_modified, &t.git_renamed, &t.git_untracked, &t.symlink];
    let mut lines = vec![];
    for (i, e) in p.entries.iter().enumerate().skip(p.offset).take(rows) {
        let e = &p.full(e);
        let marked = p.marked.contains(&e.path);
        let at = i == p.cursor && active;
        let mut s = if marked {
            sty(&t.marked)
        } else if e.is_dir {
            sty(&t.directory)
        } else if e.is_symlink {
            sty(&t.symlink)
        } else if e.is_exec {
            sty(&t.executable)
        } else if e.hidden {
            sty(&t.hidden)
        } else {
            base
        };
        // Pick mode: a file the filter does not take is dimmed.
        if app.pick.as_ref().is_some_and(|r| !e.is_parent() && r.dims(&e.name, e.is_dir)) {
            s = s.add_modifier(Modifier::DIM);
        }
        s = s.bg(base.bg.unwrap_or(Color::Reset));
        if at {
            s = if marked { sty(&t.marked_cursor) } else { sty(&t.cursor) };
        }
        let row_bg = s.bg.unwrap_or(Color::Reset);
        // Compare folders: how it stands against the other side, before git's mark.
        let cmp = p.cmp.as_ref().filter(|_| !e.is_parent()).and_then(|c| c.f.state(c.side, &e.path).map(|st| (c, st)));
        let (glyph, gstyle) = if let Some((c, st)) = cmp {
            use coxswain_core::compare::folders::State;
            let gs = match if c.side == 0 { st } else { st.flip() } {
                State::OnlyLeft => &t.git_added,
                State::NewerLeft => &t.git_modified,
                State::NewerRight => &t.git_renamed,
                State::Different => &t.git_conflict,
                State::Same | State::OnlyRight => &t.git_ignored,
            };
            (st.glyph(c.side).to_string(), sty(gs).bg(row_bg))
        } else {
            match p.git.as_ref().and_then(|g| g.get(&e.path)).filter(|_| !e.is_parent()) {
                Some(st) => {
                    let gs = match st.kind {
                        Kind::Modified => &t.git_modified,
                        Kind::Added => &t.git_added,
                        Kind::Untracked => &t.git_untracked,
                        Kind::Deleted => &t.git_deleted,
                        Kind::Renamed => &t.git_renamed,
                        Kind::Conflict => &t.git_conflict,
                        Kind::Ignored => &t.git_ignored,
                    };
                    (st.kind.glyph(&app.glyphs).to_string(), sty(gs).bg(row_bg))
                }
                // Only in the cloud: the glyph says so, and nothing reads it unasked.
                None if e.online => (app.glyphs.cloud.clone(), s),
                None => (String::new(), s),
            }
        };
        let row = graph.iter().find(|r| !e.is_parent() && e.path.ends_with(&r.id));
        let name = if e.is_parent() {
            format!("  {}", e.name)
        } else if row.is_some() {
            e.name.clone()
        } else {
            format!("{} {}", coxswain_core::icons::entry(&e.name, e.is_dir, e.is_symlink, plain).glyph, e.name)
        };
        // In a model store: the model it is, before the hashed name.
        let name = match p.models.as_ref().and_then(|(_, m)| m.as_ref()).and_then(|m| m.get(&e.name)) {
            Some(m) => format!("{} {m} [{}]", coxswain_core::icons::entry(&e.name, e.is_dir, e.is_symlink, plain).glyph, e.name),
            None => name,
        };
        // In the bin: the folder it was deleted from, after its name.
        let name = if e.origin.as_os_str().is_empty() { name } else { format!("{name}  ← {}", e.origin.display()) };
        let name = &name;
        let sz = if e.is_parent() && up_plain {
            t!("tui.updir")
        } else if let Some(n) = p.sizes.get(&e.path) {
            size(*n)
        } else if e.is_parent() {
            t!("tui.updir")
        } else if e.is_dir {
            t!("tui.subdir")
        } else {
            size(e.size)
        };
        let bar = Span::styled("│", border.bg(row_bg).fg(border.fg.unwrap_or(Color::Reset)));
        let mut v = vec![Span::styled(fit(&glyph, gw), gstyle)];
        let mut left = nw;
        if let Some(r) = row {
            // Each lane in a colour of its own; the cursor's row in the cursor's.
            let tint = |k: usize| if at { s } else { sty(colours[k % colours.len()]).bg(row_bg) };
            for (k, ch) in coxswain_core::graph::boxes(r, lanes).chars().enumerate().take(left) {
                v.push(Span::styled(ch.to_string(), tint(k / 2)));
            }
            left = left.saturating_sub(lanes as usize * 2);
            // Against the upstream: not pushed, or not merged.
            if let Some(side) = r.side {
                let (g, st) = match side {
                    coxswain_core::graph::Side::Ahead => (&app.glyphs.ahead, &t.git_added),
                    coxswain_core::graph::Side::Behind => (&app.glyphs.behind, &t.git_modified),
                };
                let g = fit(&format!("{g} "), (g.width() + 1).min(left));
                left -= g.width();
                v.push(Span::styled(g, if at { s } else { sty(st).bg(row_bg) }));
            }
            if !r.refs.is_empty() {
                let refs = format!("({}) ", r.refs.join(", "));
                let refs = fit(&refs, refs.width().min(left / 2));
                left -= refs.width();
                v.push(Span::styled(refs, if at { s } else { sty(&t.git_branch).bg(row_bg) }));
            }
        }
        v.extend([Span::styled(fit(name, left), s), bar.clone(), Span::styled(right(&sz, sw), s)]);
        if show_date {
            v.push(bar);
            // 0: no date known (a store, a bucket, an entry in an archive without one).
            v.push(Span::styled(fit(&if e.is_parent() || e.modified == 0 { String::new() } else { date(e.modified) }, dw), s));
        }
        lines.push(Line::from(v));
    }
    // Keep the column bars running to the bottom.
    while lines.len() < rows {
        let mut v = vec![Span::raw(" ".repeat(gw + nw)), bar.clone(), Span::raw(" ".repeat(sw))];
        if show_date {
            v.push(bar.clone());
        }
        lines.push(Line::from(v));
    }
    f.render_widget(Paragraph::new(lines), Rect { y: inner.y + 1, height: rows as u16, ..inner });

    // Separator and info line.
    let sep_y = inner.y + 1 + rows as u16;
    f.render_widget(Paragraph::new(Span::styled("─".repeat(w), border)), Rect { y: sep_y, height: 1, ..inner });
    if !errs.is_empty() {
        let lines: Vec<Line> = errs.iter().map(|l| Line::from(Span::styled(fit(l, w), sty(&t.git_conflict)))).collect();
        f.render_widget(Paragraph::new(lines), Rect { y: sep_y + 1, height: errs.len() as u16, ..inner });
        return;
    }
    let info = if !p.marked.is_empty() {
        Line::from(Span::styled(fit(&center(&tn!("tui.selected", p.marked.len(), "size" => size(p.marked_bytes)), w), w), sty(&t.marked)))
    } else if let Some(e) = p.current() {
        let mut right = if e.is_dir { String::new() } else { format!(" {}", size(e.size)) };
        // A snapshot in the list: its own space, and the data it refers to.
        if e.referenced > 0 {
            right = format!(" {}", t!("zfs.used_referenced", "used" => size(e.size), "referenced" => size(e.referenced)));
        }
        // The last commit that changed it, when git has said.
        match p.last.as_ref().and_then(|l| coxswain_core::history::last_of(l, &e)) {
            Some(Some(c)) => right = format!(" {} {} {}{right}", c.hash, date(c.time), c.author),
            Some(None) => right = format!(" {}{right}", t!("history.older")),
            None => {}
        }
        // A repository's folder, or `..` in one: its branch, upstream, remote and last fetch.
        if let Some((at, Some(line))) = &p.facts
            && p.facts_dir().as_ref() == Some(at)
        {
            right = format!(" {}{right}", fit(line, w.saturating_sub(e.name.width() + 2).min(line.width())));
        }
        if e.online {
            right = format!(" {}{right}", t!("tui.online", "key" => app.key_label(coxswain_core::config::Action::View)));
        }
        let mut name = e.name.clone();
        if let Some((_, Some(target))) = p.link.as_ref().filter(|(at, _)| e.is_symlink && *at == e.path) {
            name = format!("{name} -> {}", target.display());
        }
        // A narrow panel keeps room for the name: the facts on the right give way first, from
        // their start, so the size at their end stays.
        let keep = name.width().min(w / 2);
        let right = if right.width() + keep > w { fit_left(&right, w.saturating_sub(keep)) } else { right };
        Line::from(vec![Span::styled(fit(&name, w.saturating_sub(right.width())), base), Span::styled(right, base)])
    } else {
        Line::default()
    };
    f.render_widget(Paragraph::new(info), Rect { y: sep_y + 1, height: 1, ..inner });
}

/// What the status line shows instead of the command line: quick search, else the status
/// while the command line is empty.
fn status_text(app: &App) -> Option<String> {
    if let Some(q) = &app.quick {
        return Some(t!("quick_search", "query" => q));
    }
    let status = app.status.as_ref().filter(|s| !s.is_empty() && app.cmdline.is_empty()).map(|s| s.replace('\n', " "));
    // Pick mode says what is asked for until something else is said.
    status.or_else(|| app.pick.as_ref().filter(|_| app.cmdline.is_empty() && !app.cmd_open).map(|r| r.ask()))
}

fn cmdline(f: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let st = sty(&t.cmdline);
    if let Some(text) = status_text(app) {
        let (w, h) = (area.width as usize, area.height.max(1) as usize);
        let mut parts = wrap(&text, w);
        // Past the lines it has, the rest on the last one, cut.
        if parts.len() > h {
            let rest = parts.split_off(h - 1).join(" ");
            parts.push(rest);
        }
        let lines: Vec<Line> = parts.iter().map(|l| Line::from(Span::styled(fit(l, w), st))).collect();
        f.render_widget(Paragraph::new(lines).style(st), area);
        return;
    }
    let (line, cursor) = {
        let prompt = format!("{}> ", fit_left(&app.panel().dir.to_string_lossy(), area.width as usize / 2));
        let x = area.x + (prompt.width() + app.cmdline.width()) as u16;
        let full = format!("{prompt}{}", app.cmdline);
        let mut line = Line::from(Span::styled(fit_left(&full, area.width as usize), st));
        // While the line is empty: what Enter does here, and a hint that fits what is under the
        // cursor, dimmed.
        let enter = app.enter_on.as_ref().and_then(|(_, l)| l.as_deref());
        let mut said: Vec<&str> = vec![];
        // Typing jumps to names: where the command line is, first so it is never cut off.
        let open_it = t!("tui.command_line_key", "key" => app.key_label(Action::CommandLine));
        if app.cfg.type_to_jump(false) && !app.cmd_open && !app.key_label(Action::CommandLine).is_empty() {
            said.push(&open_it);
        }
        said.extend(enter.into_iter().chain(app.hint.as_ref().map(|(_, h)| h.as_str())));
        if let (false, true, None) = (said.is_empty(), app.cmdline.is_empty(), &app.dialog) {
            let room = (area.width as usize).saturating_sub(prompt.width());
            line.push_span(Span::styled(fit(&said.join(" · "), room), st.add_modifier(Modifier::DIM)));
        }
        (line, Some(x.min(area.right().saturating_sub(1))))
    };
    f.render_widget(Paragraph::new(line).style(st), area);
    if let (Some(x), None) = (cursor, &app.dialog) {
        f.set_cursor_position(Position::new(x, area.y));
    }
}

fn keybar(f: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    // Pick mode has its own few keys.
    if let Some(req) = &app.pick {
        let key = |a| app.cfg.tty_key(a).unwrap_or("").to_string();
        let mut line = if req.save.is_some() { t!("pick.keys_save", "parent" => key(Action::Parent)) } else { t!("pick.keys", "mark" => key(Action::Mark), "parent" => key(Action::Parent)) };
        if !req.filter.is_empty() {
            line = format!("{line} · {}", t!(if req.show_all { "pick.key_filter" } else { "pick.key_show_all" }, "key" => coxswain_core::pick::SHOW_ALL_KEY));
        }
        return f.render_widget(Paragraph::new(fit(&line, area.width as usize)).style(sty(&t.keybar_num)), area);
    }
    // F1 to F10 as in NC, then F11 and F12 when they run something (F12: Settings).
    let fkey = |n| app.keymap.get(&Key::new(KeyCode::F(n), false, false, false));
    let keys: Vec<u8> = (1..=12u8).filter(|&n| n <= 10 || fkey(n).is_some()).collect();
    // The keymap, so the bar names the action the key runs when two share it.
    // Norton Commander's short words where the plain ones do not fit: RenMov, Mkdir, PullDn.
    let labels: Vec<String> = keys
        .iter()
        .map(|&n| {
            fkey(n).map_or(String::new(), |a| match a {
                // In the bin, F8 deletes for good.
                Action::Delete | Action::DeleteForever if coxswain_core::bin::is_bin(&app.panel().dir) => t!("tui.keybar.bin_delete"),
                Action::Move | Action::NewFolder | Action::Menu => t!(&format!("tui.keybar.{}", a.name())),
                a => a.label(),
            })
        })
        .collect();
    let nums: Vec<String> = keys.iter().map(|n| n.to_string()).collect();
    let widths = keybar_widths(&nums.iter().map(|n| n.len()).collect::<Vec<_>>(), &labels.iter().map(|l| l.width()).collect::<Vec<_>>(), area.width as usize);
    let mut spans = vec![];
    for ((num, label), lw) in nums.into_iter().zip(&labels).zip(widths) {
        spans.push(Span::styled(num, sty(&t.keybar_num)));
        spans.push(Span::styled(fit(label, lw), sty(&t.keybar_label)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)).style(sty(&t.keybar_num)), area);
}

/// The columns each F-key label gets: even slots, as in NC, when every label fits in its own
/// (the last slot takes what is left over, so "12Settings" fits in 80 columns). When one does
/// not, as in most languages at 80 columns, short labels lend their spare room to long ones,
/// so only the longest are cut.
fn keybar_widths(nums: &[usize], labels: &[usize], width: usize) -> Vec<usize> {
    let k = nums.len().max(1);
    let slot = width / k;
    let even: Vec<usize> = (0..nums.len()).map(|i| if i + 1 == k { width - slot * i } else { slot }.saturating_sub(nums[i])).collect();
    if labels.iter().zip(&even).all(|(l, e)| l <= e) {
        return even;
    }
    let avail = width.saturating_sub(nums.iter().sum());
    // The largest cap that fits, then what is left makes whole the labels it cut least.
    let mut cap = labels.iter().copied().max().unwrap_or(0);
    while cap > 0 && labels.iter().map(|&l| l.min(cap)).sum::<usize>() > avail {
        cap -= 1;
    }
    let mut out: Vec<usize> = labels.iter().map(|&l| l.min(cap)).collect();
    let mut spare = avail - out.iter().sum::<usize>();
    let mut cut: Vec<usize> = (0..out.len()).filter(|&i| out[i] < labels[i]).collect();
    cut.sort_by_key(|&i| labels[i] - out[i]);
    for i in cut {
        let more = (labels[i] - out[i]).min(spare);
        out[i] += more;
        spare -= more;
    }
    // Any room still over pads the labels evenly, from the left.
    let n = out.len();
    for i in 0..spare {
        out[i % n] += 1;
    }
    out
}

pub(crate) fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

/// A box of `w` columns, as tall as `p` wraps in it plus `extra` rows (the frame, a gap, the
/// keys), at most the screen: a translated text is never cut off.
fn text_box(full: Rect, w: u16, p: &Paragraph, extra: u16) -> Rect {
    let w = w.min(full.width);
    let h = (p.line_count(w.saturating_sub(2)) as u16).saturating_add(extra);
    centered(full, w, h)
}

pub(crate) fn frame(f: &mut Frame, app: &App, area: Rect, title: &str) -> Rect {
    let t = &app.theme;
    let bg = sty(&t.dialog);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(sty(&t.dialog_border).bg(bg.bg.unwrap_or(Color::Reset)))
        .style(bg)
        .title(Line::from(format!(" {title} ")).centered());
    f.render_widget(Clear, area);
    let inner = block.inner(area);
    f.render_widget(block, area);
    inner
}

fn input_line(f: &mut Frame, app: &App, area: Rect, value: &str) {
    let w = area.width as usize;
    let shown = fit_left(value, w.saturating_sub(1));
    f.render_widget(Paragraph::new(fit(&shown, w)).style(sty(&app.theme.dialog_input)), area);
    f.set_cursor_position(Position::new(area.x + shown.width() as u16, area.y));
}

fn dialog(f: &mut Frame, app: &mut App) {
    let full = f.area();
    let t = app.theme.clone();
    let dstyle = sty(&t.dialog);
    match app.dialog.as_ref().unwrap() {
        Dialog::Input { title, label, value, prompt } => {
            let inner = frame(f, app, centered(full, (label.width() as u16 + 4).clamp(70, 110), 6), title);
            let [a, b, note, c] = Layout::vertical([Constraint::Length(1); 4]).areas(inner.inner(ratatui::layout::Margin::new(1, 0)));
            f.render_widget(Paragraph::new(label.as_str()), a);
            // That the disk may be short of room for an archive written anew.
            if let (Some(n), crate::Prompt::Pack(_) | crate::Prompt::Copy(_) | crate::Prompt::Move(_)) = (&app.input_note, prompt) {
                f.render_widget(Paragraph::new(fit(n, note.width as usize)).style(sty(&app.theme.git_conflict)), note);
            }
            // A password shows as stars.
            let shown = if matches!(prompt, crate::Prompt::Password(..) | crate::Prompt::Unlock(..) | crate::Prompt::Peek(..) | crate::Prompt::PackPassword(..) | crate::Prompt::PackConfirm(..)) { "*".repeat(value.chars().count()) } else { value.clone() };
            input_line(f, app, b, &shown);
            f.render_widget(Paragraph::new(keys(&prompt.verb())).centered(), c);
        }
        Dialog::Confirm { title, text, .. } | Dialog::Overwrite { title, text, .. } | Dialog::Switch { title, text, .. } | Dialog::Server { title, text, .. } | Dialog::Bin { title, text, .. } | Dialog::CloseOpen { title, text, .. } => {
            let verb = match app.dialog.as_ref() {
                Some(Dialog::CloseOpen { .. }) => t!("bin.close_and_trash"),
                Some(Dialog::Overwrite { .. }) => t!("pick.overwrite_yes"),
                Some(Dialog::Bin { free_name: true, .. }) => t!("bin.free_name"),
                Some(Dialog::Bin { op, .. }) => Action::from_bin(*op).label(),
                Some(Dialog::Confirm { forever: false, .. }) => t!("app.move_to_trash"),
                Some(Dialog::Confirm { .. }) => t!("common.delete"),
                Some(Dialog::Server { .. }) => t!("history.ask_server_yes"),
                _ => t!("verb.switch"),
            };
            let p = Paragraph::new(text.as_str()).centered().wrap(Wrap { trim: true });
            let inner = frame(f, app, text_box(full, 60, &p, 4), title);
            let [a, _, b] = Layout::vertical([Constraint::Min(0), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
            f.render_widget(p, a);
            f.render_widget(Paragraph::new(keys(&verb)).centered(), b);
        }
        Dialog::RunUser { title, text, .. } => {
            // Every character of the command, left-aligned and cut by width alone (no space
            // dropped where a line breaks); Enter runs it only when all of it was on screen.
            let w = full.width.saturating_sub(4).min(100);
            let inner = usize::from(w.saturating_sub(2)).max(1);
            let (ask, command) = text.split_once("\n\n").unwrap_or((text.as_str(), ""));
            let mut lines = wrap(ask, inner);
            lines.push(String::new());
            lines.extend(cut(command, inner));
            let h = lines.len() + 4;
            let whole = inner >= 20 && h <= usize::from(full.height) && lines.iter().all(|l| l.width() <= inner);
            let title = title.clone();
            let inner = frame(f, app, centered(full, w, h.min(1000) as u16), &title);
            let [a, _, b] = Layout::vertical([Constraint::Min(0), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
            f.render_widget(Paragraph::new(lines.join("\n")), a);
            f.render_widget(Paragraph::new(keys(&t!("usermenu.run"))).centered(), b);
            if let Some(Dialog::RunUser { fits, .. }) = &mut app.dialog {
                *fits = whole;
            }
        }
        Dialog::Link { link, .. } => {
            let w = full.width.saturating_sub(4).min(100);
            let inner = usize::from(w.saturating_sub(2)).max(1);
            let mut lines = wrap(&link.host, inner);
            lines.push(String::new());
            lines.extend(wrap(&link.href, inner));
            let h = lines.len() + 4;
            // Enter opens it only when every line of it was on screen, whole.
            let whole = inner >= 20 && h <= usize::from(full.height) && lines.iter().all(|l| l.width() <= inner);
            let inner = frame(f, app, centered(full, w, h.min(1000) as u16), &t!("preview.open_in_browser"));
            let [a, _, b] = Layout::vertical([Constraint::Min(0), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
            f.render_widget(Paragraph::new(lines.join("\n")), a);
            f.render_widget(Paragraph::new(keys(&t!("action.open"))).centered(), b);
            if let Some(Dialog::Link { fits, .. }) = &mut app.dialog {
                *fits = whole;
            }
        }
        Dialog::Transcribe { title, text, .. } => {
            let p = Paragraph::new(text.as_str()).wrap(Wrap { trim: true });
            let inner = frame(f, app, text_box(full, 64, &p, 4), title);
            let [a, _, b] = Layout::vertical([Constraint::Min(0), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
            f.render_widget(p, a);
            f.render_widget(Paragraph::new(keys(&t!("whisper.go"))).centered(), b);
        }
        d @ (Dialog::Searchable { title, text, .. } | Dialog::Beside { title, text, .. } | Dialog::Media { title, text, .. } | Dialog::Ebook { title, text, .. } | Dialog::Export { title, text, .. } | Dialog::VirusScan { title, text, .. }) => {
            let p = Paragraph::new(text.as_str()).wrap(Wrap { trim: true });
            let inner = frame(f, app, text_box(full, 64, &p, 4), title);
            let [a, _, b] = Layout::vertical([Constraint::Min(0), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
            f.render_widget(p, a);
            let verb = match d {
                Dialog::Media { .. } => t!("media.go"),
                Dialog::Ebook { .. } => t!("ebook.go"),
                Dialog::Export { op: coxswain_core::export::Op::AdocPdf, .. } => t!("export.go_adoc"),
                Dialog::Export { .. } => t!("export.go_drawio"),
                Dialog::VirusScan { .. } => t!("viruses.go"),
                Dialog::Beside { .. } => t!("chess.beside_go"),
                _ => t!("searchable.go"),
            };
            f.render_widget(Paragraph::new(keys(&verb)).centered(), b);
        }
        Dialog::Viruses(v) => crate::viruses::draw(f, app, full, v),
        Dialog::Keys { lines, .. } => {
            let mut text = vec![Line::from(t!("keytest.intro")), Line::from("")];
            text.extend(lines.iter().map(|l| Line::from(l.as_str())));
            let p = Paragraph::new(text).wrap(Wrap { trim: false });
            let inner = frame(f, app, text_box(full, 76, &p, 4 + 12_u16.saturating_sub(lines.len() as u16)), &t!("keytest.title"));
            let [body, key] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
            f.render_widget(p, body);
            f.render_widget(Paragraph::new(t!("keytest.keys", "verb" => t!("common.close"))).centered(), key);
        }
        Dialog::Message { title, text } => {
            let p = Paragraph::new(text.as_str()).wrap(Wrap { trim: false });
            let inner = frame(f, app, text_box(full, 76, &p, 4), title);
            let [body, key] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
            f.render_widget(p, body);
            f.render_widget(Paragraph::new(t!("dialog.keys_one", "verb" => t!("common.close"))).centered(), key);
        }
        Dialog::Refused { text, line } => {
            let p = Paragraph::new(text.as_str()).wrap(Wrap { trim: false });
            let inner = frame(f, app, text_box(full, 76, &p, 4), &t!("config.refused_title"));
            let [body, key] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
            f.render_widget(p, body);
            let verb = t!("config.open_at", "line" => line);
            f.render_widget(Paragraph::new(t!("dialog.keys", "verb" => verb, "cancel" => t!("common.close"))).centered(), key);
        }
        Dialog::Help { scroll } => {
            let area = centered(full, 120, full.height.saturating_sub(4));
            let inner = frame(f, app, area, &t!("help.title")).inner(ratatui::layout::Margin::new(1, 0));
            let [body, key] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
            let text = help_text(app, body.width as usize);
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).scroll((*scroll, 0)), body);
            f.render_widget(Paragraph::new(fit(&t!("help.features"), key.width as usize)).bold().centered(), key);
        }
        Dialog::Features { filter, list, cursor, said, .. } => {
            let area = centered(full, 120, full.height.saturating_sub(4));
            let inner = frame(f, app, area, &t!("features.title")).inner(ratatui::layout::Margin::new(1, 0));
            let [field, body, key] = Layout::vertical([Constraint::Length(1), Constraint::Min(0), Constraint::Length(1)]).areas(inner);
            let (lines, at) = feature_lines(list, *cursor, filter.is_empty(), body.width as usize, &t);
            let lines = if list.is_empty() { vec![Line::from(t!("features.none"))] } else { lines };
            // The feature under the cursor in the upper third.
            let skip = at.saturating_sub(body.height as usize / 3);
            f.render_widget(Paragraph::new(lines).scroll((skip as u16, 0)), body);
            let foot = said.clone().unwrap_or_else(|| t!("features.keys_tui"));
            f.render_widget(Paragraph::new(fit(&foot, key.width as usize)).centered(), key);
            input_line(f, app, field, filter);
        }
        Dialog::Manual { filter, rows, cursor, .. } => {
            let area = centered(full, 120, full.height.saturating_sub(4));
            let inner = frame(f, app, area, &t!("manual.title")).inner(ratatui::layout::Margin::new(1, 0));
            let [field, body, key] = Layout::vertical([Constraint::Length(1), Constraint::Min(0), Constraint::Length(1)]).areas(inner);
            let w = body.width as usize;
            let lines: Vec<Line> = if rows.is_empty() {
                vec![Line::from(t!("manual.none"))]
            } else {
                rows.iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let text = if r.text.is_empty() { format!(" {}", r.title) } else { format!(" {} — {}", r.title, r.text) };
                        let style = if i == *cursor { sty(&t.dialog_input) } else { dstyle };
                        Line::from(Span::styled(fit(&text, w), style))
                    })
                    .collect()
            };
            // The row under the cursor in the upper third.
            let skip = cursor.saturating_sub(body.height as usize / 3);
            f.render_widget(Paragraph::new(lines).scroll((skip as u16, 0)), body);
            f.render_widget(Paragraph::new(fit(&t!("manual.keys_tui"), key.width as usize)).centered(), key);
            input_line(f, app, field, filter);
        }
        Dialog::Menu { title, filter, items, cursor, direct, .. } => {
            let visible: Vec<&crate::MenuItem> = crate::menu_visible(items, filter).into_iter().map(|i| &items[i]).collect();
            let kw = items.iter().map(|i| i.key.width()).max().unwrap_or(0);
            let lw = items.iter().map(|i| i.label.width()).max().unwrap_or(0).max(items.iter().filter_map(|i| i.group.as_ref()).map(|g| g.width()).max().unwrap_or(0));
            // The rows: a heading where the group changes (the action menu), then the items;
            // `Some(i)` is the i-th visible item.
            let mut lines: Vec<(Option<usize>, &str)> = vec![];
            for (i, it) in visible.iter().enumerate() {
                // Not while filtering: the best matches first mix the groups (as the desktop app).
                if let Some(g) = it.group.as_deref().filter(|g| filter.is_empty() && (i == 0 || visible[i - 1].group.as_deref() != Some(*g))) {
                    lines.push((None, g));
                }
                lines.push((Some(i), ""));
            }
            let h = (lines.len() as u16 + 2 + !direct as u16).min(full.height.saturating_sub(2));
            // As wide as its title too: a guide page's menu is named after the page.
            let inner = frame(f, app, centered(full, (kw + lw + 6).max(title.width() + 4) as u16, h), title);
            let mut y = inner.y;
            if !direct {
                input_line(f, app, Rect { y, height: 1, ..inner }, filter);
                y += 1;
            }
            let rows = inner.bottom().saturating_sub(y) as usize;
            let at = lines.iter().position(|l| l.0 == Some(*cursor)).unwrap_or(0);
            let skip = at.saturating_sub(rows.saturating_sub(1));
            for (item, heading) in lines.into_iter().skip(skip).take(rows) {
                let (line, s) = match item {
                    Some(i) => (format!(" {} {}", fit(&visible[i].label, lw), fit(&visible[i].key, kw)), if i == *cursor { sty(&t.dialog_input) } else { dstyle }),
                    None => (format!(" {heading}"), dstyle.add_modifier(Modifier::BOLD | Modifier::DIM)),
                };
                f.render_widget(Paragraph::new(fit(&line, inner.width as usize)).style(s), Rect { y, height: 1, ..inner });
                y += 1;
            }
        }
        Dialog::Search { .. } => search(f, app, full),
        Dialog::GitConfig(_) | Dialog::Replace(_) | Dialog::Attrs(_) | Dialog::Sync(_) | Dialog::View { .. } | Dialog::Edit { .. } | Dialog::Compare(_) | Dialog::Space(_) | Dialog::Settings(_) | Dialog::Guide(_) | Dialog::Preview(_) => {}
    }
}

fn search(f: &mut Frame, app: &mut App, full: Rect) {
    use coxswain_core::find::{self, Kind, Row};
    let t = app.theme.clone();
    let area = centered(full, full.width.saturating_sub(8).max(40), full.height.saturating_sub(4));
    let inner = frame(f, app, area, &t!("search.title"));
    let dir = app.panel().dir.clone();
    let now = app.index.status();
    let Some(Dialog::Search { query, chip, here, found, cursor, show, .. }) = &app.dialog else { return };
    let (query, chip, here, show, cursor) = (query.clone(), *chip, *here, *show, *cursor);
    let rows = app.find_rows(&query, chip, found);
    let (prefix, question) = find::parse(&query);
    let kind = prefix.unwrap_or(chip);
    let answer = show == crate::Show::Answer || kind == Kind::Ask;
    let [q, chips, hint, list, foot, keys] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Length(1), Constraint::Min(0), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
    let dim = dstyle(&t).add_modifier(Modifier::DIM);
    let hit_style = sty(&t.search_hit);
    let folder = if coxswain_core::bin::is_bin(&dir) { t!("sidebar.bin") } else { dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string()) };

    // The field, and the scope at the right.
    let prompt = if answer { t!("search.ask") } else { t!("find.prompt") };
    // The scope as a choice of two, the one in force inverted: [everywhere | in rocket].
    let scope_key = app.cfg.handy_key(Action::Search).unwrap_or("").to_string();
    let short = fit_left(&folder, 30);
    let (all, inside) = (format!(" {} ", t!("dialogs.scope_everywhere").to_lowercase()), format!(" {} ", t!("dialogs.scope_in", "folder" => &short).to_lowercase()));
    let on = dstyle(&t).patch(hit_style).add_modifier(Modifier::REVERSED);
    let off = dstyle(&t).patch(hit_style);
    let scope = Line::from(vec![
        Span::styled(" [", off),
        Span::styled(all, if here { off } else { on }),
        Span::styled("|", off),
        Span::styled(inside, if here { on } else { off }),
        Span::styled("]", off),
    ]);
    f.render_widget(Paragraph::new(prompt.as_str()), q);
    let w = (q.width as usize).saturating_sub(prompt.width() + scope.width());
    let qa = Rect { x: q.x + prompt.width() as u16, width: w as u16, ..q };
    let shown = fit_left(&query, w.saturating_sub(1));
    if query.is_empty() && !answer {
        // The empty field names the scope and the key that changes it.
        let ph = if here { t!("find.placeholder_here", "folder" => &short, "key" => &scope_key) } else { t!("find.placeholder_everywhere", "folder" => &short, "key" => &scope_key) };
        f.render_widget(Paragraph::new(fit(&ph, w)).style(sty(&t.dialog_input).add_modifier(Modifier::DIM)), qa);
    } else {
        f.render_widget(Paragraph::new(fit(&shown, w)).style(sty(&t.dialog_input)), qa);
    }
    f.render_widget(Paragraph::new(scope), Rect { x: qa.x + w as u16, width: q.width.saturating_sub(prompt.width() as u16 + w as u16), ..q });
    f.set_cursor_position(Position::new(qa.x + shown.width() as u16, qa.y));

    // The kinds, the current one marked.
    let mut spans = vec![];
    for k in Kind::EVERY {
        let label = format!(" {} ", k.label());
        spans.push(if k == if answer { Kind::Ask } else { kind } { Span::styled(label, sty(&t.dialog_input)) } else { Span::styled(label, dstyle(&t)) });
        spans.push(Span::raw(" "));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), chips);
    f.render_widget(Paragraph::new(fit_keeping_end(&(if answer { Kind::Ask } else { kind }).hint(chip), hint.width as usize)).style(dim), hint);
    f.render_widget(Paragraph::new(fit(&find::footer(&now), foot.width as usize)).style(dim), foot);
    let keys_text = if answer {
        // Copy first: the line's end is cut where the window is narrow.
        let copy = app.chat.last().filter(|t| !t.answer.is_empty()).and(app.cfg.handy_key(Action::ClipCopy)).map(|_| format!("{} {} · ", app.key_label(Action::ClipCopy), t!("common.copy")));
        let links = app.chat.last().filter(|t| t.has_links()).map(|_| format!("{} · ", t!("find.keys_answer_links")));
        copy.unwrap_or_default() + &links.unwrap_or_default() + &t!("find.keys_answer_tui")
    } else {
        format!("{} · {}", t!("find.keys_tui", "scope" => scope_key), t!("replace.in_find", "key" => app.key_label(Action::Replace)))
    };
    f.render_widget(Paragraph::new(fit(&keys_text, keys.width as usize)).centered(), keys);

    if show == crate::Show::Syntax {
        let mut lines = syntax_lines();
        lines.extend([Line::from(""), Line::from(t!("find.f1_features")).bold()]);
        return f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), list);
    }
    if answer {
        let off = app.ask_state().err();
        return ask(f, &app.chat, app.ask_rx.is_some(), off.as_ref(), &app.cfg.search, &t, cursor, list);
    }
    let width = list.width as usize;
    if question.trim().is_empty() {
        let mut lines = vec![Line::from(t!("find.empty"))];
        if app.find_hint && !here {
            lines.extend([Line::from(""), Line::from(Span::styled(t!("hint.find_scope", "key" => &scope_key, "folder" => &folder), dim))]);
        }
        return f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), list);
    }
    if rows.is_empty() {
        let q = question.trim();
        let mut lines = vec![Line::from(if here { t!("find.nothing_in", "query" => q, "folder" => folder) } else { t!("find.nothing", "query" => q) })];
        if here {
            lines.push(Line::from(Span::styled(t!("find.try_everywhere", "key" => app.key_label(Action::Search)), dim)));
        }
        if find::asks(q) && app.ask_state().is_ok() {
            lines.push(Line::from(Span::styled(t!("find.try_ask", "key" => "Alt+Enter"), dim)));
        }
        return f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), list);
    }
    // The rows are rebuilt every frame and can shrink under the cursor (a tip dismissed, the
    // slow-model row going): the cursor goes back onto a row that is there.
    let cursor = find::step(&rows, cursor, 0);

    // Each row as lines; a hit with a passage takes two.
    let step_hint = |off: &find::Off| {
        let mut s = format!(" · Enter: {}", off.step());
        if off.dismiss_id().is_some() {
            s += &format!(" · {}", t!("find.dismiss"));
        }
        s
    };
    let header_fg = sty(&t.header).fg.unwrap_or(Color::Reset);
    // The cursor's row in sight; only the rows that fit are made into lines.
    let height = list.height as usize;
    let Some(Dialog::Search { cursor: at, offset, .. }) = &mut app.dialog else { return };
    *at = cursor;
    let shown_rows = in_sight(&rows, offset, cursor, height);
    let lines: Vec<Line> = rows[shown_rows.clone()]
        .iter()
        .zip(shown_rows)
        .flat_map(|(row, i)| {
            let base = if i == cursor { sty(&t.dialog_input) } else { dstyle(&t) };
            match row {
                Row::Ask { off: None } => vec![Line::from(Span::styled(fit(&format!(" ? {}", t!("find.ask_row", "query" => question.trim())), width), base.patch(hit_style).bg(base.bg.unwrap_or(Color::Reset))))],
                Row::Slow { poor } => {
                    let step = poor.button.clone().unwrap_or_else(|| t!(if poor.copy.is_some() { "common.copy" } else { "find.step_settings" }));
                    let hint = if poor.id.is_some() { format!(" · {}", t!("find.dismiss")) } else { String::new() };
                    // The keys stay whole; a long text gives way.
                    let keys = format!(" · Enter: {step}{hint}");
                    let text = format!("   {}", poor.short);
                    let text = fit(&text, text.width().min(width.saturating_sub(keys.width())));
                    vec![Line::from(Span::styled(fit(&format!("{text}{keys}"), width), if i == cursor { base } else { dim }))]
                }
                Row::Ask { off: Some(off) } => vec![Line::from(Span::styled(fit(&format!(" ? {}{}", off.text(), step_hint(off)), width), if i == cursor { base } else { dim }))],
                Row::Head { group, shown, total } => {
                    let label = coxswain_core::i18n::caps(&group.label());
                    let count = if *total > 0 { t!("find.of", "shown" => shown, "total" => total) } else { String::new() };
                    let gap = width.saturating_sub(label.width() + count.width() + 1);
                    vec![Line::from(Span::styled(format!("{label}{}{count} ", " ".repeat(gap)), dstyle(&t).fg(header_fg).add_modifier(Modifier::BOLD)))]
                }
                Row::More { n, .. } => vec![Line::from(Span::styled(fit(&format!("   {}", t!("find.more", "n" => n)), width), if i == cursor { base } else { dim }))],
                Row::Off { off, .. } => vec![Line::from(Span::styled(fit(&format!("   {}{}", off.text(), step_hint(off)), width), if i == cursor { base } else { dim }))],
                Row::Away { disks, hidden } => vec![Line::from(Span::styled(fit(&format!("   {}", find::away_text(disks, *hidden)), width), if i == cursor { base } else { dim }))],
                Row::Hit { hit: h, .. } => {
                    let p = h.path.to_string_lossy();
                    let (parent, name) = p.rsplit_once(std::path::MAIN_SEPARATOR).unwrap_or(("", &p));
                    let name = if h.is_dir { format!("{name}{}", std::path::MAIN_SEPARATOR) } else { name.to_string() };
                    // On a disk that is not plugged in: "on BACKUP1 — not plugged in" at the right.
                    let mark = h.away.as_ref().map(|a| format!(" [{}]", a.mark())).unwrap_or_default();
                    let pw = width.saturating_sub(name.width() + 2 + mark.width());
                    let mut file = vec![Span::styled(format!(" {name} "), base.patch(hit_style).bg(base.bg.unwrap_or(Color::Reset))), Span::styled(fit(&fit_left(parent, pw), pw), base)];
                    if !mark.is_empty() {
                        file.push(Span::styled(mark, if i == cursor { base } else { dim }));
                    }
                    let file = Line::from(file);
                    let Some(snippet) = h.snippet.as_deref() else { return vec![file] };
                    // The words found stand out; a passage close in meaning is in italics.
                    let mut passage = vec![Span::styled("   ", dim)];
                    let rest = if h.similar.is_some() { dim.add_modifier(Modifier::ITALIC) } else { dim };
                    // The marks are control characters, which `fit` prints as `?`: carried through
                    // it as private-use characters instead.
                    let (a, b) = coxswain_core::store::MARK;
                    let marked = snippet.replace(a, "\u{e000}").replace(b, "\u{e001}");
                    for (n, part) in fit(&marked, width.saturating_sub(3)).split(['\u{e000}', '\u{e001}']).enumerate() {
                        passage.push(Span::styled(part.to_string(), if n % 2 == 1 { dstyle(&t).patch(hit_style) } else { rest }));
                    }
                    vec![file, Line::from(passage)]
                }
            }
        })
        .take(height)
        .collect();
    f.render_widget(Paragraph::new(lines), list);
}

/// How many lines a row of Find takes: a hit with a passage two, every other row one.
fn row_lines(row: &coxswain_core::find::Row) -> usize {
    match row {
        coxswain_core::find::Row::Hit { hit, .. } if hit.snippet.is_some() => 2,
        _ => 1,
    }
}

/// Moves `offset` so the cursor's row is in sight in `height` lines, and gives the rows from
/// there that fit (the last one may be cut).
fn in_sight(rows: &[coxswain_core::find::Row], offset: &mut usize, cursor: usize, height: usize) -> std::ops::Range<usize> {
    *offset = (*offset).min(cursor);
    let mut used: usize = rows[*offset..=cursor].iter().map(row_lines).sum();
    while *offset < cursor && used > height {
        used -= row_lines(&rows[*offset]);
        *offset += 1;
    }
    let (mut end, mut used) = (*offset, 0);
    while end < rows.len() && used < height {
        used += row_lines(&rows[end]);
        end += 1;
    }
    *offset..end
}

/// Find file's name syntax and prefixes (F1 in Find, and in Help).
fn syntax_lines() -> Vec<Line<'static>> {
    let mut v = vec![Line::from(t!("help.syntax"))];
    // One query per line, so translations of any length line up.
    for (q, k) in [
        ("foo bar", "both"),
        ("foo|bar", "either"),
        ("!foo", "not"),
        ("*.rs  a?c", "wildcards"),
        ("ext:rs;toml", "ext"),
        ("file: folder:", "kind"),
        ("src/ foo", "path"),
        ("case:", "case"),
        ("\"a b\"", "phrase"),
    ] {
        v.push(Line::from(format!("  {q:<14} {}", t!(&format!("syntax.{k}")))));
    }
    v.push(Line::from(""));
    v.push(Line::from(t!("find.help_prefixes")));
    v
}

/// Ask in Find file: each question, its answer as it comes, and its numbered sources; the
/// newest at the bottom, in sight. `off`: why Ask cannot be asked yet.
#[allow(clippy::too_many_arguments)]
fn ask(f: &mut Frame, chat: &[crate::Turn], asking: bool, off: Option<&coxswain_core::find::Off>, search: &coxswain_core::config::SearchConfig, t: &config::Theme, cursor: usize, list: Rect) {
    let dim = dstyle(t).add_modifier(Modifier::DIM);
    let hit = sty(&t.search_hit);
    let mut lines: Vec<Line> = vec![];
    // Not set up, or a chat model that cannot answer: what is missing and the step, in place of the hint.
    match off {
        Some(off @ coxswain_core::find::Off::AskModel(_)) => lines.push(Line::from(Span::styled(off.text(), dstyle(t).fg(Color::Red)))),
        Some(off) => lines.push(Line::from(Span::styled(format!("{} · coxswain --setup-search", off.text()), dim))),
        None if chat.is_empty() => lines.push(Line::from(Span::styled(t!("dialogs.ask_hint", "model" => coxswain_core::chat::shown(&search.ask_model)), dim))),
        None => {}
    }
    // The line the link under the cursor is on.
    let mut picked = None;
    for (i, turn) in chat.iter().enumerate() {
        lines.push(Line::from(Span::styled(format!("› {}", turn.question), dstyle(t).patch(hit))));
        // The cursor goes on from the last answer's sources to its links.
        let at = if i + 1 == chat.len() { turn.link(cursor) } else { None };
        let answer = answer_lines(&turn.blocks, turn.sources.len(), at, list.width as usize, t);
        if at.is_some() {
            picked = answer.iter().position(|l| l.spans.iter().any(|s| s.style == picked_link(t))).map(|n| lines.len() + n);
        }
        lines.extend(answer);
        // The sources are found; the model has not said a word yet (it may be loading).
        if asking && i + 1 == chat.len() && turn.answer.is_empty() && !turn.sources.is_empty() {
            lines.push(Line::from(Span::styled(t!("dialogs.ask_waiting", "model" => coxswain_core::chat::shown(&search.ask_model)), dim)));
        }
        if let Some(e) = &turn.error {
            lines.push(Line::from(Span::styled(e.clone(), dstyle(t).fg(Color::Red))));
        }
        if !turn.sources.is_empty() {
            lines.push(Line::from(Span::styled(format!("  {}", turn.read), dim)));
        }
        for (n, src) in turn.sources.iter().enumerate() {
            let last = i + 1 == chat.len();
            let style = if last && n == cursor { sty(&t.dialog_input) } else { dim };
            let similar = match turn.similar.get(n) {
                Some(&k) if k > 0 => format!("  {}", coxswain_core::tn!("ask.similar_files", k)),
                _ => String::new(),
            };
            let away = turn.away.get(n).and_then(Option::as_ref).map(|a| format!("  [{}]", a.mark())).unwrap_or_default();
            lines.push(Line::from(Span::styled(format!("  [{}] {}{away}{similar}", n + 1, src.display()), style)));
        }
        lines.push(Line::from(""));
    }
    // Wrapped, the lines take more rows than there are lines: scroll so the end shows.
    // ponytail: counts characters and one row more per wrapped line, not the real word wraps (an
    // answer's lines are wrapped already).
    let width = list.width.max(1) as usize;
    let rows = |lines: &[Line]| lines.iter().map(|l| l.width().div_ceil(width).max(1) + usize::from(l.width() > width)).sum::<usize>();
    let end = rows(&lines).saturating_sub(list.height.into());
    let skip = picked.map_or(end, |n| end.min(rows(&lines[..n]))).min(u16::MAX.into()) as u16;
    let para = Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false });
    f.render_widget(para.scroll((skip, 0)), list);
}

/// Text in columns: each character with its style.
type Cells = Vec<(char, Style)>;

/// An answer's blocks as lines of at most `width` columns, so they need no more wrapping.
/// `sources`: how many there are; a `[7]` beyond them is text. `at`: the link under the cursor.
fn answer_lines(blocks: &[coxswain_core::answer::Block], sources: usize, at: Option<&str>, width: usize, t: &config::Theme) -> Vec<Line<'static>> {
    let mut out = vec![];
    answer_blocks(blocks, sources, at, width.max(8), t, &mut out);
    out.into_iter()
        .map(|cells| {
            let mut spans: Vec<Span> = vec![];
            for run in cells.chunk_by(|a, b| a.1 == b.1) {
                spans.push(Span::styled(run.iter().map(|c| c.0).collect::<String>(), run[0].1));
            }
            Line::from(spans)
        })
        .collect()
}

fn answer_blocks(blocks: &[coxswain_core::answer::Block], sources: usize, at: Option<&str>, width: usize, t: &config::Theme, out: &mut Vec<Cells>) {
    use coxswain_core::answer::Block as B;
    let base = dstyle(t);
    let dim = base.add_modifier(Modifier::DIM);
    let cells = |s: &str, st: Style| -> Cells { s.chars().map(|c| (c, st)).collect() };
    // `blocks` after `first`, and `again` it or as many spaces on the lines below.
    let hang = |blocks: &[B], first: Cells, again: bool, out: &mut Vec<Cells>| {
        let w = first.iter().map(|c| c.0.width().unwrap_or(0)).sum::<usize>();
        let mut inner = vec![];
        answer_blocks(blocks, sources, at, width.saturating_sub(w).max(8), t, &mut inner);
        for (i, l) in inner.into_iter().enumerate() {
            let mut line = if i == 0 || again { first.clone() } else { cells(&" ".repeat(w), base) };
            line.extend(l);
            out.push(line);
        }
    };
    for (i, b) in blocks.iter().enumerate() {
        // A list stands close under its line, as its items do.
        if i > 0 && !matches!(b, B::List { .. }) {
            out.push(vec![]);
        }
        match b {
            B::Para { spans } => out.extend(flow(&answer_cells(spans, sources, at, t, base), width)),
            B::Head { spans, .. } => out.extend(flow(&answer_cells(spans, sources, at, t, base.add_modifier(Modifier::BOLD)), width)),
            B::Code { text, .. } => {
                for l in text.split('\n') {
                    let l = cells(&printable(&l.replace('\t', "    ")), code_style(t));
                    out.extend(flow(&l, width.saturating_sub(2).max(8)).into_iter().map(|l| [cells("  ", base), l].concat()));
                }
            }
            B::Quote { blocks } => hang(blocks, cells("│ ", dim), true, out),
            B::List { start, items } => {
                // The numbers right under each other.
                let digits = start.map_or(0, |n| n.saturating_add(items.len() as u64).saturating_sub(1).to_string().len());
                for (k, item) in items.iter().enumerate() {
                    let mark = match start {
                        Some(n) => format!("{:>digits$}. ", n.saturating_add(k as u64)),
                        None => "• ".into(),
                    };
                    let at = out.len();
                    hang(item, cells(&mark, base), false, out);
                    if out.len() == at {
                        out.push(cells(&mark, base));
                    }
                }
            }
            B::Table { rows } => {
                let rows: Vec<Vec<Cells>> = rows
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let st = if i == 0 { base.add_modifier(Modifier::BOLD) } else { base };
                        r.iter().map(|c| answer_cells(c, sources, at, t, st).into_iter().map(|c| if c.0 == '\n' { (' ', c.1) } else { c }).collect()).collect()
                    })
                    .collect();
                let wide = |c: &Cells| c.iter().map(|c| c.0.width().unwrap_or(0)).sum::<usize>();
                let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
                let ws: Vec<usize> = (0..cols).map(|k| rows.iter().filter_map(|r| r.get(k)).map(&wide).max().unwrap_or(0)).collect();
                // Too wide to line up: its rows wrap, their cells still parted.
                let fits = ws.iter().sum::<usize>() + 3 * cols.saturating_sub(1) <= width;
                for r in &rows {
                    let mut line = vec![];
                    for (k, c) in r.iter().enumerate() {
                        if k > 0 {
                            line.extend(cells(" │ ", dim));
                        }
                        line.extend(c.iter().copied());
                        if fits && k + 1 < r.len() {
                            line.extend(cells(&" ".repeat(ws[k] - wide(c)), base));
                        }
                    }
                    out.extend(flow(&line, width));
                }
            }
            B::Rule => out.push(cells(&"─".repeat(width.min(20)), dim)),
        }
    }
}

/// The colour of code in the previews, on their background: it reads in every theme.
fn code_style(t: &config::Theme) -> Style {
    let s = sty(&t.executable);
    sty(&t.panel).bg.map_or(s, |bg| s.bg(bg))
}

/// A link of an answer under the cursor.
fn picked_link(t: &config::Theme) -> Style {
    sty(&t.dialog_input).add_modifier(Modifier::UNDERLINED)
}

/// A line of an answer. A formula is in Unicode where that can write it, else its LaTeX.
fn answer_cells(spans: &[coxswain_core::answer::Span], sources: usize, at: Option<&str>, t: &config::Theme, base: Style) -> Cells {
    use coxswain_core::answer::Kind;
    let mut out: Cells = vec![];
    // After a formula on a line of its own.
    let mut own = false;
    for (i, s) in spans.iter().enumerate() {
        let mut st = base;
        for (on, m) in [(s.bold, Modifier::BOLD), (s.italic, Modifier::ITALIC), (s.strike, Modifier::CROSSED_OUT), (s.href.is_some(), Modifier::UNDERLINED)] {
            if on {
                st = st.add_modifier(m);
            }
        }
        let picked = at.is_some() && s.href.as_deref() == at;
        if picked {
            st = picked_link(t);
        }
        let code = if picked { st } else { code_style(t) };
        let text = s.text.replace('\t', "    ");
        if std::mem::take(&mut own) && s.k != Kind::Break {
            out.push(('\n', base));
        }
        match s.k {
            Kind::Text => out.extend(text.chars().map(|c| (c, st))),
            Kind::Break => out.push(('\n', st)),
            Kind::Code => out.extend(text.chars().map(|c| (c, code))),
            Kind::Cite => {
                let here = s.text.parse().is_ok_and(|n: usize| (1..=sources).contains(&n));
                let st = if here { st.patch(sty(&t.search_hit)) } else { st };
                out.extend(format!("[{text}]").chars().map(|c| (c, st)));
            }
            Kind::Math | Kind::Display => {
                own = s.k == Kind::Display;
                if own {
                    while out.last().is_some_and(|c| c.0 == ' ') {
                        out.pop();
                    }
                    if out.last().is_some_and(|c| c.0 != '\n') {
                        out.push(('\n', base));
                    }
                }
                let (text, st) = match coxswain_core::latex::unicode(&text) {
                    Some(u) => (u, st),
                    None => (text, code),
                };
                for (i, l) in text.split('\n').enumerate() {
                    if i > 0 {
                        out.push(('\n', base));
                    }
                    if own {
                        out.extend([(' ', base); 2]);
                    }
                    out.extend(l.chars().map(|c| (c, st)));
                }
            }
        }
        // Where it goes, in plain sight: the link's text can say anything.
        if let Some(to) = s.href.as_ref().filter(|to| **to != s.text && spans.get(i + 1).is_none_or(|n| n.href != s.href)) {
            out.extend(format!(" ({to})").chars().map(|c| (c, base.add_modifier(Modifier::DIM))));
        }
    }
    out
}

/// `cells` in lines of at most `width` columns, broken at spaces and line breaks, or anywhere in
/// a word that does not fit or has wide letters (Japanese has no spaces): `wrap` with styles.
fn flow(cells: &[(char, Style)], width: usize) -> Vec<Cells> {
    let mut out = vec![];
    for line in cells.split(|c| c.0 == '\n') {
        let (mut from, mut space, mut w, mut i) = (0, None, 0, 0);
        while i < line.len() {
            let cw = line[i].0.width().unwrap_or(0);
            if w + cw > width && i > from && line[i].0 != ' ' {
                let to = space.filter(|_| cw < 2).unwrap_or(i);
                out.push(line[from..to].to_vec());
                (from, space, w, i) = (to, None, 0, to);
                continue;
            }
            w += cw;
            i += 1;
            if line[i - 1].0 == ' ' {
                space = Some(i);
            }
        }
        out.push(line[from..].to_vec());
    }
    for l in &mut out {
        while l.last().is_some_and(|c| c.0 == ' ') && l.len() > 1 {
            l.pop();
        }
    }
    out
}

/// Group blocks (a bold heading, then `label  keys` rows, a blank line between groups), laid
/// out in two columns when both fit in `width`, else in one.
fn key_columns(groups: &[(String, Vec<(String, String)>)], width: usize) -> Vec<Line<'static>> {
    let lw = groups.iter().flat_map(|(_, r)| r).map(|(l, _)| l.width()).max().unwrap_or(0);
    let block = |(head, rows): &(String, Vec<(String, String)>)| {
        let mut b = vec![(head.clone(), true)];
        b.extend(rows.iter().map(|(l, k)| (format!("  {l}{} {k}", " ".repeat(lw - l.width())), false)));
        b
    };
    let blocks: Vec<Vec<(String, bool)>> = groups.iter().map(block).collect();
    let join = |bs: &[Vec<(String, bool)>]| bs.join(&(String::new(), false));
    let cw = blocks.iter().flatten().map(|(t, _)| t.width()).max().unwrap_or(0);
    let line = |(t, head): &(String, bool)| if *head { Line::from(Span::raw(t.clone()).bold()) } else { Line::from(t.clone()) };
    if blocks.len() < 2 || width < 2 * cw + 3 {
        return join(&blocks).iter().map(line).collect();
    }
    // Split where the taller column is shortest.
    let rows = |bs: &[Vec<(String, bool)>]| join(bs).len();
    let k = (1..blocks.len()).min_by_key(|&k| rows(&blocks[..k]).max(rows(&blocks[k..]))).unwrap_or(1);
    let (left, right) = (join(&blocks[..k]), join(&blocks[k..]));
    let blank = (String::new(), false);
    (0..left.len().max(right.len()))
        .map(|i| {
            let (l, r) = (left.get(i).unwrap_or(&blank), right.get(i).unwrap_or(&blank));
            let mut spans = line(l).spans;
            spans.push(Span::raw(" ".repeat(cw + 3 - l.0.width())));
            spans.extend(line(r).spans);
            Line::from(spans)
        })
        .collect()
}

/// A dialog's keys, the line both apps show: "Enter Copy · Esc Cancel".
pub(crate) fn keys(verb: &str) -> String {
    t!("dialog.keys", "verb" => verb, "cancel" => t!("common.cancel"))
}

pub(crate) fn dstyle(t: &config::Theme) -> Style {
    sty(&t.dialog)
}

/// `s` in lines of at most `width` columns, broken where a line is full, every character kept.
pub(crate) fn cut(s: &str, width: usize) -> Vec<String> {
    let (mut out, mut line, mut w) = (vec![], String::new(), 0);
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > width && w > 0 {
            out.push(std::mem::take(&mut line));
            w = 0;
        }
        line.push(c);
        w += cw;
    }
    out.push(line);
    out
}

/// `s` in lines of at most `width` columns, broken at spaces, or anywhere in a word that does
/// not fit (Japanese has no spaces).
pub(crate) fn wrap(s: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let (mut out, mut line, mut w) = (vec![], String::new(), 0);
    for word in s.split_inclusive(' ') {
        let ww = word.trim_end().width();
        // Chinese, Japanese and Korean break between any two letters, so a word with wide letters
        // flows on from where the line is rather than starting a line of its own.
        let wide = word.chars().any(|c| c.width() == Some(2));
        if w + ww > width && w > 0 && !wide {
            out.push(std::mem::take(&mut line).trim_end().to_string());
            w = 0;
        }
        for c in word.chars() {
            let cw = c.width().unwrap_or(0);
            if w + cw > width && c != ' ' {
                // A space before a wide word's letters is not kept at the line's end.
                out.push(std::mem::take(&mut line).trim_end().to_string());
                w = 0;
            }
            line.push(c);
            w += cw;
        }
    }
    if !line.trim().is_empty() {
        out.push(line.trim_end().to_string());
    }
    out
}

/// F1 → Features as lines: an area heading where the area changes (unfiltered), each feature's
/// title with its keys, its line, its questions with their answers, and its tour (*Try it*)
/// when it has one. Also the line of the
/// feature under the cursor.
fn feature_lines(list: &[coxswain_core::features::Entry], cursor: usize, headings: bool, width: usize, t: &config::Theme) -> (Vec<Line<'static>>, usize) {
    let (mut v, mut at) = (vec![], 0);
    for (i, e) in list.iter().enumerate() {
        if headings && (i == 0 || list[i - 1].area != e.area) {
            if i > 0 {
                v.push(Line::from(""));
            }
            v.push(Line::from(Span::styled(e.area.clone(), dstyle(t).add_modifier(Modifier::BOLD | Modifier::DIM))));
        }
        if i == cursor {
            at = v.len();
        }
        let keys: Vec<String> = e.keys.iter().map(|(a, k)| format!("{a} {k}")).collect();
        let head = if keys.is_empty() { format!(" {} ", e.title) } else { format!(" {}   {} ", e.title, keys.join(" · ")) };
        let style = if i == cursor { sty(&t.dialog_input) } else { dstyle(t).add_modifier(Modifier::BOLD) };
        v.push(Line::from(Span::styled(fit(&head, width), style)));
        v.extend(wrap(&e.what, width.saturating_sub(3)).into_iter().map(|l| Line::from(format!("   {l}"))));
        for (q, a) in &e.qa {
            v.extend(wrap(q, width.saturating_sub(3)).into_iter().map(|l| Line::from(format!("   {l}")).bold()));
            v.extend(wrap(a, width.saturating_sub(5)).into_iter().map(|l| Line::from(format!("     {l}"))));
        }
        // After the questions (they stay in sight), Try it: the tour's steps, numbered, then where Enter goes.
        if !e.tour.is_empty() {
            v.push(Line::from(format!("   {}", t!("features.try_it"))).bold());
            for (n, step) in e.tour.iter().enumerate() {
                let lines = wrap(step, width.saturating_sub(8));
                v.extend(lines.into_iter().enumerate().map(|(i, l)| Line::from(if i == 0 { format!("   {}. {l}", n + 1) } else { format!("      {l}") })));
            }
            v.push(Line::from(format!("   {}", t!("features.tour_end_tui"))).dim());
        }
    }
    (v, at)
}

/// The help text, its keys under the group headings, in two columns when `width` allows.
fn help_text(app: &App, width: usize) -> Vec<Line<'static>> {
    // `{view}`, `{menu}` … in the texts: the keys of the user's keymap.
    let keys = |s: String| coxswain_core::features::with_keys(&app.cfg, &s);
    let mut v = vec![
        Line::from(t!("help.tagline", "version" => coxswain_core::update::VERSION)).bold(),
        Line::from(""),
        Line::from(t!("help.keys")).bold(),
        Line::from(""),
    ];
    let groups: Vec<(String, Vec<(String, String)>)> = config::Group::ALL
        .iter()
        .map(|g| {
            let rows = g
                .actions()
                .filter(|a| !a.gui_only())
                .map(|a| (app.action_label(a), app.cfg.keys.get(&a).map(|k| k.join(", ")).unwrap_or_default()))
                .collect();
            (g.label(), rows)
        })
        .filter(|(_, rows): &(String, Vec<_>)| !rows.is_empty())
        .collect();
    v.extend(key_columns(&groups, width));
    v.push(Line::from(""));
    for k in ["help.also1", "help.also2", "help.also3", "help.also4", "help.viewer", "help.bom", "help.provenance", "help.history"] {
        v.push(Line::from(keys(t!(k, "key" => app.key_label(Action::History)))));
    }
    let key = |a| app.key_label(a).to_string();
    v.push(Line::from(keys(t!("help.branches", "key" => key(Action::Branches), "switch" => key(Action::SwitchBranch), "worktrees" => key(Action::Worktrees)))));
    v.push(Line::from(keys(t!("help.fetch_pull", "fetch" => key(Action::Fetch), "pull" => key(Action::Pull)))));
    v.push(Line::from(keys(t!("help.git_tool", "key" => key(Action::GitTool)))));
    v.push(Line::from(keys(t!("help.git_config", "key" => key(Action::GitConfig)))));
    v.push(Line::from(keys(t!("help.searchable_pdf", "key" => key(Action::SearchablePdf)))));
    v.push(Line::from(keys(t!("help.adoc_pdf"))));
    v.push(Line::from(keys(t!("help.drawio_export"))));
    v.push(Line::from(keys(t!("help.scan_viruses", "key" => key(Action::ScanViruses)))));
    v.push(Line::from(keys(t!("help.replace", "key" => key(Action::Replace), "undo" => key(Action::Undo)))));
    v.push(Line::from(keys(t!("help.attrs", "key" => key(Action::Attrs), "undo" => key(Action::Undo)))));
    v.push(Line::from(keys(t!("help.chess", "key" => key(Action::Chess), "view" => key(Action::View)))));
    v.push(Line::from(keys(t!("help.space", "key" => key(Action::SpaceView)))));
    v.push(Line::from(""));
    v.extend(syntax_lines());
    v.push(Line::from(""));
    v.push(Line::from(t!("help.config", "path" => config::Config::path().map(|p| p.display().to_string()).unwrap_or_default())));
    v.push(Line::from(t!("help.dump")));
    v.push(Line::from(""));
    v.push(Line::from(t!("help.guide")).bold());
    v.push(Line::from(t!("help.full_guide")).bold());
    v
}

#[cfg(test)]
mod tests {
    /// The cursor is in sight however long the line, also where something follows it, and only the
    /// cursor: a `▏` in the text is text.
    #[test]
    fn a_typed_line_keeps_its_cursor() {
        for (before, after, w, want) in [
            ("ab", "", 4, "ab▏ "),
            ("abc", "", 4, "abc▏"),
            ("abcd", "", 4, "…cd▏"),
            ("abc", " x", 4, "abc▏"),
            ("ab", " x", 4, "ab▏…"),
            ("ab", "x", 4, "ab▏x"),
            ("a", "▏▏▏", 4, "a▏▏…"),
        ] {
            assert_eq!(super::fit_typed(before, after, w), want, "{before:?} {after:?}");
        }
        assert_eq!(super::fit_ends("No such file: /a/long/path/to/it.txt", 18), "No su…th/to/it.txt");
        assert_eq!(super::fit_ends("short", 7), "short  ");
    }

    /// The Find kind line cuts its description on a narrow terminal, never "Tab: …" (#1262).
    #[test]
    fn the_kind_line_keeps_its_tab_part() {
        let s = "Files whose text holds your words, all of them · Tab: About this";
        let got = super::fit_keeping_end(s, 40);
        assert!(got.ends_with(" · Tab: About this") && got.width() <= 40, "{got}");
        assert_eq!(super::fit_keeping_end(s, 200).trim_end(), s);
    }

    use super::*;

    /// On ZFS in a git repository, the dataset line is cut before it covers the branch.
    #[test]
    fn zfs_line_leaves_the_git_branch_and_the_sort_alone() {
        let z = "rpool/home/alice · 2.48x · 3670M used · 12G free";
        assert_eq!(centred_between(z, 120, 13, 3).as_deref(), Some(z));
        let cut = centred_between(z, 60, 13, 3).unwrap();
        assert!(cut.ends_with('…') && cut.width() <= 60 - 2 - 26 - 2, "{cut}");
        assert_eq!(centred_between(z, 60, 0, 3).as_deref(), Some(z), "without git it fits");
        assert_eq!(centred_between(z, 30, 13, 3), None);
    }

    /// The Make PDF searchable question, and the other text dialogs, show their last sentence
    /// however long it wraps, in English, German and Finnish, narrow and wide.
    #[test]
    fn text_dialogs_show_their_last_line() {
        let d = std::env::temp_dir().join(format!("coxswain-test-dialog-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let cfg = coxswain_core::config::Config { check_updates: false, ..Default::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
        for lang in ["en-GB", "de", "fi"] {
            // From the catalogue, not the process's language, which other tests share.
            let cat = coxswain_core::i18n::catalogue(lang);
            let tr = |k: &str| cat[k].as_str().unwrap().to_string();
            let image = "docker.io/jbarlow83/ocrmypdf-alpine:latest";
            let text = format!(
                "{} {} {}.",
                tr("searchable.confirm_one").replace("{target}", "Jahresbericht 2025 eingescannt.searchable.pdf").replace("{name}", "Jahresbericht 2025 eingescannt.pdf"),
                tr("searchable.runs_container").replace("{runtime}", "podman").replace("{image}", image),
                tr("convert.first_run_pulls_large").replace("{image}", image).replace("{size}", "180 MB"),
            );
            for kind in 0..3 {
                for w in [80, 140] {
                    let (title, text) = ("t".to_string(), text.clone());
                    app.dialog = Some(match kind {
                        0 => Dialog::Searchable { title, text, pdfs: vec![] },
                        1 => Dialog::Confirm { title, text, paths: vec![], forever: false },
                        _ => Dialog::Message { title, text },
                    });
                    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 30)).unwrap();
                    term.draw(|f| draw(f, &mut app)).unwrap();
                    let buf = term.backend().buffer();
                    let screen: String = (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n").collect();
                    assert!(screen.contains("MB)."), "{lang}, dialog {kind} at {w}:\n{screen}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// A panel's error wider than the panel wraps under the list, whole, its end there too; a
    /// very long one stops at four rows with `…`, and the list keeps the rest of the panel.
    #[test]
    fn a_long_panel_error_is_read_whole() {
        let d = std::env::temp_dir().join(format!("coxswain-test-panel-error-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let cfg = coxswain_core::config::Config { check_updates: false, ..Default::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
        let screen = |app: &mut App| -> String {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
            term.draw(|f| draw(f, app)).unwrap();
            let buf = term.backend().buffer();
            (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n").collect()
        };
        app.panels[0].error = Some("games.7z.002 is missing: a 7z split into parts opens only with all its parts, numbered without a gap".into());
        let s = screen(&mut app);
        assert!(s.contains("games.7z.002 is") && s.contains("without a gap"), "{s}");
        let page = app.panels[0].page;
        app.panels[0].error = Some("word ".repeat(200));
        let s = screen(&mut app);
        assert!(s.contains('…'), "{s}");
        assert!(app.panels[0].page <= page && app.panels[0].page >= 5, "the list keeps its rows: {}", app.panels[0].page);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn find_makes_lines_only_for_the_rows_in_sight() {
        use coxswain_core::find::{GroupId, Row};
        use coxswain_core::index::Hit;
        let hit = |i: usize| Row::Hit {
            group: GroupId::Names,
            hit: Hit { path: format!("/f{i}").into(), is_dir: false, snippet: i.is_multiple_of(2).then(|| "x".into()), similar: None, game: None , away: None },
        };
        let rows: Vec<Row> = (0..10_000).map(hit).collect();
        let mut offset = 0;
        // At the top: rows of 2, 1, 2, 1 … lines fill 10 lines with 7 rows (the last one cut).
        assert_eq!(in_sight(&rows, &mut offset, 0, 10), 0..7);
        // The cursor far down: the offset follows it, and only a few rows are made.
        let r = in_sight(&rows, &mut offset, 9_999, 10);
        assert_eq!(offset, 9_993);
        assert_eq!(r, 9_993..10_000);
        // Back up: the offset comes back to the cursor.
        assert_eq!(in_sight(&rows, &mut offset, 5_000, 10), 5_000..5_007);
    }

    #[test]
    fn persian_lam_alef_takes_two_columns() {
        assert_eq!("بالاتر".width(), 6);
        assert_eq!(fit("بالاتر", 8).width(), 8);
        assert_eq!("日本".width(), 4);
    }

    #[test]
    fn keybar_lends_room_to_long_labels() {
        let nums = [1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2];
        // British English fits: even slots of 7, the last one 10.
        let en = [4, 4, 4, 4, 4, 6, 5, 6, 6, 4, 8];
        assert_eq!(keybar_widths(&nums, &en, 80), [6, 6, 6, 6, 6, 6, 6, 6, 6, 5, 8]);
        // German does not: Hilfe Menü Ansicht Bearbeit. Kopieren RenMov Mkdir Löschen PullDn
        // Beenden Einstellungen. Only the longest are cut, and the bar still fills 80 columns.
        let de = [5, 4, 7, 9, 8, 6, 5, 7, 6, 7, 13];
        let w = keybar_widths(&nums, &de, 80);
        assert_eq!(w.iter().sum::<usize>() + nums.iter().sum::<usize>(), 80);
        let cut = w.iter().zip(&de).filter(|(w, l)| w < l).count();
        assert!(cut <= 3, "{w:?}");
        // Too narrow for anything: no panic, nothing wider than the bar.
        assert!(keybar_widths(&nums, &de, 10).iter().sum::<usize>() <= 10);
    }

    #[test]
    fn an_answer_is_drawn_in_styles_and_unicode() {
        let t = config::Theme::nc();
        let lines = |md: &str, w| answer_lines(&coxswain_core::answer::read(md), 2, None, w, &t);
        let text = |md: &str, w| lines(md, w).iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(text("# A\n\nSo $x^2 \\le \\sqrt{n}$ [1]:\n- one\n- two\n\n```sh\necho $HOME\n```", 40), ["A", "", "So x² ≤ √n [1]:", "• one", "• two", "", "  echo $HOME"]);
        assert_eq!(text("so \\[\\sum_{i=1}^n i\\] and", 40), ["so", "  ∑ᵢ₌₁ⁿ i", "and"]);
        assert_eq!(text("9. one two three\n10. b", 12), [" 9. one two", "    three", "10. b"]);
        assert_eq!(text("> one two three", 10), ["│ one two", "│ three"]);
        assert_eq!(text("| a | bb |\n|---|---|\n| ccc | $x_1$ |", 40), ["a   │ bb", "ccc │ x₁"]);
        assert_eq!(text("[a **b**](https://example.org) ![p](https://example.org/p.png)", 80), ["a b (https://example.org/) p (https://example.org/p.png)"]);
        let find = |l: &Line, s: &str| l.spans.iter().find(|x| x.content == s).unwrap_or_else(|| panic!("{s}: {l:?}")).style;
        let l = &lines("**b** `c` $\\foo{x}$ [1] [3]", 80)[0];
        assert!(find(l, "b").add_modifier.contains(Modifier::BOLD));
        assert_eq!((find(l, "c"), find(l, "\\foo{x}")), (code_style(&t), code_style(&t)), "a formula Unicode cannot write is its source, as code");
        assert_eq!(find(l, "[1]"), dstyle(&t).patch(sty(&t.search_hit)));
        assert!(l.to_string().ends_with(" [3]") && !l.spans.iter().any(|s| s.content == "[3]"), "no third source: text");
        let l = &answer_lines(&coxswain_core::answer::read("[a `c`](https://a.example) [b](https://b.example)"), 2, Some("https://a.example/"), 80, &t)[0];
        assert_eq!((find(l, "a c"), find(l, "b")), (picked_link(&t), dstyle(&t).add_modifier(Modifier::UNDERLINED)), "the link under the cursor, its code too");
        for w in [13, 30] {
            let all = lines("# 日本語のテキスト\n\nverylongwordwithoutspaces $\\foo{x}^2$ a b\n\n- `code and code` \n  - deeper text here\n\n```\n  let x = 1234567890;\n```", w);
            assert!(all.iter().all(|l| l.width() <= w), "{w}: {all:?}");
        }
    }

    /// The command of a user-menu entry that asks is cut by width alone: every character,
    /// spaces too, stays on screen.
    #[test]
    fn a_command_is_cut_keeping_every_character() {
        let lines = cut("vim  'a b'   日本", 5);
        assert_eq!(lines.concat(), "vim  'a b'   日本");
        assert!(lines.iter().all(|l| l.width() <= 5), "{lines:?}");
        assert_eq!(cut("", 5), vec![String::new()]);
    }

    #[test]
    fn features_wrap_to_the_width_and_mark_the_cursor() {
        assert_eq!(wrap("one two three four", 9), ["one two", "three", "four"]);
        assert!(wrap("日本語のテキストはスペースがない", 10).iter().all(|l| l.width() <= 10));
        // A Latin word in Japanese does not leave the line before it short.
        let ja = wrap("はい。F1 を押し、デスクトップアプリでは「ガイドを再表示」を押します", 20);
        assert!(ja[0].width() >= 18 && ja.iter().all(|l| l.width() <= 20), "{ja:?}");
        let list = coxswain_core::features::list(&config::Config::default(), "", false);
        let (lines, at) = feature_lines(&list, 2, true, 60, &config::Theme::nc());
        assert!(lines[at].to_string().contains(&list[2].title), "{}", lines[at]);
        assert!(lines.iter().all(|l| l.width() <= 60));
    }

    #[test]
    fn help_keys_take_two_columns_when_wide() {
        let g = |h: &str, n: usize| (h.to_string(), (0..n).map(|i| (format!("act{i}"), "F1".to_string())).collect::<Vec<_>>());
        let groups = [g("A", 3), g("B", 1), g("C", 2)];
        let text = |w| key_columns(&groups, w).iter().map(|l| l.to_string()).collect::<Vec<_>>();
        let narrow = text(20);
        assert_eq!(narrow.len(), 4 + 2 + 3 + 2, "one column: headings, rows and two blank lines");
        let wide = text(80);
        assert_eq!(wide.len(), 6, "A beside B and C");
        assert!(wide[0].starts_with('A') && wide[0].trim_end().ends_with('B'), "{wide:?}");
        assert!(wide.iter().all(|l| l.width() <= 80));
    }
}

/// Properties of a file or folder, as lines of text: the basics, then ZFS, the package and the
/// flags where the system has them. `snapshots_key` lists the snapshots.
/// `disk_next`: what can be done next with a disk image (`disk_image::next_line`).
pub(crate) fn properties(p: &coxswain_core::fs::Props, snapshots_key: &str, disk_next: &str) -> String {
    let mut v: Vec<(String, String)> = vec![];
    let mut add = |k: &str, val: String| v.push((t!(k), val));
    add("dialogs.location", p.path.parent().map_or(String::new(), |d| d.display().to_string()));
    let kind = t!(&format!("dialogs.kind.{}", p.kind));
    add("dialogs.type", match &p.link_target {
        Some(l) => format!("{kind} -> {}", l.display()),
        None => kind,
    });
    let mut sz = size(p.size);
    if p.kind == "folder" {
        sz = format!("{sz} {}", tn!("dialogs.in_files", p.files));
    }
    add("dialogs.size", p.unreadable.as_ref().map_or(sz, |why| t!("dialogs.unreadable", "why" => why)));
    if let Some(m) = p.modified {
        add("dialogs.modified", date(m));
    }
    if let (Some(mode), Some(uid), Some(gid)) = (p.mode, p.uid, p.gid) {
        let ids = t!("dialogs.owner_ids", "uid" => uid, "gid" => gid);
        add("dialogs.owner", p.owner.as_ref().map_or(ids.clone(), |o| format!("{o} · {ids}")));
        add("dialogs.permissions", format!("{mode:04o}"));
    }
    if let Some(z) = &p.zfs {
        add("props.dataset", z.dataset.clone());
        add("props.mountpoint", z.mountpoint.display().to_string());
        add("props.compression", t!("props.compression_value", "compression" => z.compression, "ratio" => z.compressratio));
        add("props.space", t!("props.space_value", "used" => size(z.used), "free" => size(z.available), "referenced" => size(z.referenced)));
        if z.quota > 0 || z.refquota > 0 {
            let q = |n: u64| if n > 0 { size(n) } else { t!("props.none") };
            add("props.quota", t!("props.quota_value", "quota" => q(z.quota), "refquota" => q(z.refquota)));
        }
        if let Some(n) = p.snapshots {
            add("props.snapshots", t!("props.snapshots_value", "n" => n, "key" => snapshots_key));
        }
    }
    if let Some(pkg) = &p.package {
        add("props.package", t!("props.package_tui", "name" => pkg));
    }
    if let Some(f) = &p.flags {
        add("props.flags", if f.set.is_empty() { t!("props.flags_none") } else { f.set.join(", ") });
    }
    for (k, val) in p.disk_image.iter().flatten() {
        v.push((k.clone(), val.clone()));
    }
    // One line each: a song's title may hold a newline, which would read as a line of ours.
    for (k, val) in p.facts.iter().flatten() {
        v.push((k.clone(), printable(val).into_owned()));
    }
    let w = v.iter().map(|(k, _)| k.width()).max().unwrap_or(0);
    let mut out: Vec<String> = v.iter().map(|(k, val)| format!("{k}{} {val}", " ".repeat(w - k.width()))).collect();
    if let Some(f) = &p.flags {
        if f.system {
            out.push(String::new());
            out.push(t!("props.flags_system"));
        }
        if f.can_set && !f.user.is_empty() {
            out.push(t!("props.flags_change_tui"));
        }
    }
    if p.disk_image.is_some() {
        out.push(String::new());
        // Wrapped here: the dialog is as tall as the lines it is given.
        out.extend(wrap(disk_next, 74));
    }
    out.join("\n")
}

#[cfg(test)]
mod sty_tests {
    use super::*;

    /// A theme's `#rrggbb`, read directly, is the colour `Color::from_str` reads.
    #[test]
    fn hex_colours_read_as_ratatui_reads_them() {
        for c in ["#ffffff", "#1A2b3C", "#000000", "red", "", "#12345", "#+12345"] {
            let s = config::Style { fg: c.into(), ..Default::default() };
            assert_eq!(sty(&s).fg, (!c.is_empty()).then(|| Color::from_str(c).ok()).flatten(), "{c}");
        }
    }

    #[test]
    fn header_click_picks_the_column() {
        use coxswain_core::fs::SortKey::*;
        // w = 60: glyph 0..2, name 2..33, bar 33, size 34..43, bar 43, date 44..60
        let k = |x| header_key(60, x);
        assert_eq!((k(0), k(2), k(32), k(33), k(34), k(42), k(43), k(44), k(59)), (None, Some(Name), Some(Name), None, Some(Size), Some(Size), None, Some(Time), Some(Time)));
        assert_eq!(header_key(30, 29), Some(Size));
        assert_eq!(header_key(8, 3), None);
    }

    #[test]
    fn the_arrow_shows_in_every_language() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../coxswain-core/locales");
        let (_, nw, sw, dw) = header_cols(70);
        let mut seen = 0;
        for f in std::fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "json")) {
            let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f.path()).unwrap()).unwrap();
            for (key, w) in [("tui.col.name", nw), ("tui.col.size", sw), ("tui.col.modified", dw)] {
                let Some(label) = j[key].as_str() else { continue };
                for (rev, arrow) in [(false, '\u{25BC}'), (true, '\u{25B2}')] {
                    let s = header_label(label, Some(rev), w);
                    assert!(s.contains(arrow) && s.width() == w, "{} {key}: {s:?}", f.path().display());
                }
                seen += 1;
            }
        }
        assert!(seen >= 60, "{seen}");
    }

    #[test]
    fn sorting_again_reverses_another_key_starts_over() {
        use coxswain_core::fs::SortKey::*;
        let mut p = crate::Panel::new(std::env::temp_dir(), false);
        p.sort_by(Size);
        assert_eq!((p.sort, p.reverse), (Size, false));
        p.sort_by(Size);
        assert!(p.reverse);
        p.sort_by(Size);
        assert!(!p.reverse);
        p.sort_by(Size);
        p.sort_by(Time);
        assert_eq!((p.sort, p.reverse), (Time, false));    }
}

/// Secondary text: the theme's colour for hidden files, on the dialog's own background (the
/// hidden style's background is the panel's).
pub(crate) fn faint(theme: &config::Theme) -> Style {
    sty(&theme.hidden).fg.map_or_else(Style::default, |c| Style::default().fg(c))
}

/// A folder in cloud storage as its title shows it: `Cloud storage/<store>/<bucket>/…`.
fn storage_title(dir: &std::path::Path) -> String {
    let at = coxswain_core::storage::split(dir).unwrap_or_default();
    [t!("sidebar.storage"), at.store, at.bucket, at.key].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}
