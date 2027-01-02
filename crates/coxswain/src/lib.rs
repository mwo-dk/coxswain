//! Coxswain TUI: two panels, a command line and a function-key bar, Norton Commander style.

// musl's malloc lets one thread allocate at a time, and OpenBSD's makes threads wait on its locks,
// so the threaded readers (the games table, the position index) gained little or nothing from more
// threads there (#1090). C libraries keep the system's malloc: mimalloc does not override it.
#[cfg(any(target_env = "musl", target_os = "openbsd"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod attrs;
mod sync;
#[cfg(feature = "games")]

#[cfg(feature = "games")]
mod pieces;
mod ebook;
mod runs;
use runs::RunMsg;
mod pictures;
mod git_config;
mod replace;
mod guide;
mod settings;
#[cfg(feature = "plugins")]
#[cfg(feature = "plugins")]
mod settings_plugins;
mod setup;
mod space;
mod ui;
mod blame;
mod blocks;
mod viewer;
mod editor;
mod split_escape;
mod compare;
mod viruses;

use coxswain_core::{t, tn};
use coxswain_core::config::{self, Action, Config, Glyphs, Key, KeyCode};
use coxswain_core::fs::{self as bfs, resolve, Entry, SortKey};
use coxswain_core::git;
use coxswain_core::history::{self, Lasts};
use coxswain_core::helper::{self, Client};
use coxswain_core::find::{self, Found, Kind, Off, Row};
use coxswain_core::index::{self, State};
use coxswain_core::preview::{Files, Host, Offer, Session};

/// A plugin's session opened on its thread (`App::open_plugin`).
#[cfg(feature = "plugins")]
struct PluginOpened {
    file: PathBuf,
    name: String,
    host: Result<Host<Session>, String>,
}
use coxswain_core::tools::Line;
use coxswain_core::undo::Record;
use ratatui::crossterm::event::{self, Event, KeyCode as CK, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::crossterm::{cursor, execute, terminal};
use ratatui::layout::Rect;
use ratatui::DefaultTerminal;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub struct Panel {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub cursor: usize,
    pub offset: usize,
    /// Rows visible at the last draw, for paging.
    pub page: usize,
    pub marked: HashSet<PathBuf>,
    /// Bytes of the marked entries, for the info line: kept up to date, not summed over
    /// every entry at every frame.
    pub marked_bytes: u64,
    pub sort: SortKey,
    pub reverse: bool,
    pub git: Option<git::Status>,
    pub error: Option<String>,
    /// Folder sizes, measured in the background.
    pub sizes: HashMap<PathBuf, u64>,
    /// Since when sizes have arrived that a sort by size has not taken in yet: sorted again
    /// a moment later, not at every folder measured.
    resort_due: Option<Instant>,
    /// The last commit of each entry, when git has answered.
    pub last: Option<Arc<Lasts>>,
    /// The ZFS dataset the folder is on (or whose snapshots it lists), when `zfs` has answered.
    pub zfs: Option<coxswain_core::zfs::Facts>,
    /// The package whose files the folder lists.
    pub package: Option<String>,
    /// The git facts the info line shows (`facts_dir`), one line, as they were read for that
    /// folder: `None` while they are read or when it is no repository.
    pub facts: Option<(PathBuf, Option<String>)>,
    /// The folder `facts_dir` named at the last tick: its facts are read once the cursor has
    /// rested there a tick, so holding a key over many repositories runs no git for each.
    facts_seen: Option<PathBuf>,
    /// What the title's badge needs from the disk (`ui::Place`), read once for the folder it
    /// names, and where the symlink under the cursor points, read once for it: drawing looks
    /// at no disk, so a share that stops answering does not freeze the screen.
    pub place: Option<(PathBuf, ui::Place)>,
    pub link: Option<(PathBuf, Option<PathBuf>)>,
    /// The models a store's folder names its entries by (`local_models::names`), read once
    /// for the folder it names.
    pub models: Option<(PathBuf, Option<coxswain_core::local_models::Names>)>,
    /// Compare folders (Ctrl+F2): the compare, this panel's side in it, and whether only the
    /// differences are listed.
    pub cmp: Option<Cmp>,
    /// The kept list of the archive the folder is in (`archive::hold`): a large one goes once
    /// no panel shows a folder of it.
    _hold: Option<coxswain_core::archive::Hold>,
    /// Where Back and Forward go in this panel's tab (`panel_tabs::History`).
    pub history: coxswain_core::panel_tabs::History,
}

#[derive(Clone)]
pub struct Cmp {
    pub f: Arc<coxswain_core::compare::folders::Folders>,
    pub side: usize,
    pub diff_only: bool,
}

impl Panel {
    /// A panel listed at once, the cursor on the file `dir` names when it is one.
    #[cfg(test)]
    fn new(dir: PathBuf, show_hidden: bool) -> Panel {
        let (mut p, file) = Panel::unlisted(dir);
        p.load(show_hidden);
        if let Some(name) = file {
            p.select(&name);
        }
        p
    }

    /// A panel not listed yet (`App::load` lists it), and the file to put the cursor on: a
    /// file opens its folder with the cursor on it.
    fn unlisted(dir: PathBuf) -> (Panel, Option<PathBuf>) {
        let file = (dir.is_file() && dir.file_name().is_some()).then(|| dir.clone());
        let dir = if file.is_some() { dir.parent().map_or(dir.clone(), Path::to_path_buf) } else { dir };
        (Panel::blank(dir), file)
    }

    /// A panel of `dir`, not listed yet and nothing read from the disk: a tab not shown.
    fn blank(dir: PathBuf) -> Panel {
        Panel {
            dir,
            entries: vec![],
            cursor: 0,
            offset: 0,
            page: 20,
            marked: HashSet::new(),
            marked_bytes: 0,
            sort: SortKey::Name,
            reverse: false,
            git: None,
            error: None,
            sizes: HashMap::new(),
            resort_due: None,
            last: None,
            zfs: None,
            package: None,
            facts: None,
            facts_seen: None,
            place: None,
            link: None,
            models: None,
            cmp: None,
            _hold: None,
            history: Default::default(),
        }
    }

    /// Re-read the directory, keeping the cursor on the same name.
    fn load(&mut self, show_hidden: bool) {
        let keep = self.current_path();
        // Walk up until something is listable (the directory may have been deleted). Why the
        // folder asked for was not is kept: a locked 7z asks for its password by it.
        let mut why = None;
        loop {
            match bfs::list_lean(&self.dir, show_hidden).map(|(v, _)| v) {
                Ok(v) => {
                    (self.entries, self.link) = (v, None);
                    self.error = why;
                    break;
                }
                Err(e) => {
                    why.get_or_insert_with(|| e.to_string());
                    self.error = Some(e.to_string());
                    match self.dir.parent() {
                        Some(p) => self.dir = p.to_path_buf(),
                        None => {
                            self.entries.clear();
                            break;
                        }
                    }
                }
            }
        }
        self.fill(keep);
    }

    /// Sort what was just listed, keep the marks still there and put the cursor on `keep`.
    fn fill(&mut self, keep: Option<PathBuf>) {
        self._hold = coxswain_core::archive::hold(&self.dir);
        // Differences only: what is the same on both sides is left out.
        if let Some(c) = self.cmp.as_ref().filter(|c| c.diff_only) {
            use coxswain_core::compare::folders::State;
            let dir = &self.dir;
            self.entries.retain(|e| e.is_parent() || c.f.state(c.side, &e.path_in(dir)) != Some(State::Same));
        }
        bfs::sort_in(&self.dir, &mut self.entries, self.sort, self.reverse, &self.sizes);
        // Inside an archive a folder's size comes with the listing; there is nothing to measure.
        // A snapshot's is its own space.
        if coxswain_core::archive::split(&self.dir).is_some() || coxswain_core::zfs::split(&self.dir).is_some() {
            self.sizes.extend(self.entries.iter().filter(|e| e.is_dir && !e.is_parent()).map(|e| (e.path_in(&self.dir).into_owned(), e.size)));
        }
        if !self.marked.is_empty() {
            let names: HashSet<std::borrow::Cow<Path>> = self.entries.iter().map(|e| e.path_in(&self.dir)).collect();
            self.marked.retain(|p| names.contains(p.as_path()));
        }
        self.recount_marks();
        self.cursor = self.cursor.min(self.entries.len().saturating_sub(1));
        if let Some(n) = keep {
            self.select(&n);
        }
    }

    /// Sort the entries as they are, keeping the cursor on the same name: no reread, which
    /// on a big folder takes longer than the sort.
    fn resort(&mut self) {
        self.resort_due = None;
        let keep = self.current_path();
        bfs::sort_in(&self.dir, &mut self.entries, self.sort, self.reverse, &self.sizes);
        if let Some(n) = keep {
            self.select(&n);
        }
    }

    /// Mark the entry at `i`, or unmark it. `..` is never marked.
    fn toggle_mark(&mut self, i: usize) {
        let Some(e) = self.entries.get(i).filter(|e| !e.is_parent()) else { return };
        let bytes = self.bytes(e);
        let path = e.path_in(&self.dir).into_owned();
        if self.marked.remove(&path) {
            self.marked_bytes -= bytes;
        } else {
            self.marked.insert(path);
            self.marked_bytes += bytes;
        }
    }

    /// What an entry adds to the marked total: a folder its measured size (none until then),
    /// not its own entry's.
    fn bytes(&self, e: &Entry) -> u64 {
        if e.is_dir { self.sizes.get(&*e.path_in(&self.dir)).copied().unwrap_or(0) } else { e.size }
    }

    /// A folder measured: the marked total takes it in, and a sort by size soon after.
    fn sized(&mut self, folder: PathBuf, bytes: u64) {
        let old = self.sizes.insert(folder.clone(), bytes).unwrap_or(0);
        if self.marked.contains(&folder) {
            self.marked_bytes = self.marked_bytes - old + bytes;
        }
        if self.sort == SortKey::Size {
            self.resort_due.get_or_insert_with(Instant::now);
        }
    }

    /// Mark every entry but `..`, as a file explorer's select all does.
    fn mark_all(&mut self) {
        for i in 0..self.entries.len() {
            if !self.marked.contains(&*self.entries[i].path_in(&self.dir)) {
                self.toggle_mark(i);
            }
        }
    }

    fn clear_marks(&mut self) {
        self.marked.clear();
        self.marked_bytes = 0;
    }

    fn recount_marks(&mut self) {
        self.marked_bytes = self.entries.iter().filter(|e| self.is_marked(e)).map(|e| self.bytes(e)).sum();
    }

    /// Show `dir`, not listed yet: returns the entry to put the cursor on once it is.
    fn enter(&mut self, dir: PathBuf) -> Option<PathBuf> {
        let from = std::mem::replace(&mut self.dir, dir);
        self.clear_marks();
        self.sizes.clear();
        self.entries.clear();
        self.cursor = 0;
        self.offset = 0;
        self.git = None;
        self.last = None;
        self.zfs = None;
        self.package = None;
        self.facts = None;
        // Coming up out of a directory (or a history): the cursor on it, as NC does.
        from.strip_prefix(&self.dir).ok().and_then(|r| r.components().next()).map(|n| self.dir.join(n))
    }

    /// The cursor on the entry whose path is `path`, byte for byte: never on one that is only
    /// shown the same (`a\xffb` and `a\u{fffd}b`, #2000; two commits with one subject), which the
    /// next key would act on. Not there: the cursor stays where it is.
    fn select(&mut self, path: &Path) {
        // Most entries hold no path (`list_lean`): theirs is the folder's with their name.
        let here = path.strip_prefix(&self.dir).ok().map(Path::as_os_str);
        let by_name = |e: &Entry| here.is_some_and(|n| *n == *e.name);
        let branches = self.lists_branches();
        let at = self.entries.iter().position(|e| !e.is_parent() && if e.path.as_os_str().is_empty() { by_name(e) } else { e.path == path || (branches && by_name(e)) });
        self.cursor = at.unwrap_or(self.cursor);
    }

    /// What `select` finds the entry under the cursor by; none on `..`, which comes first.
    fn current_path(&self) -> Option<PathBuf> {
        let e = self.entries.get(self.cursor).filter(|e| !e.is_parent())?;
        Some(if self.lists_branches() { self.dir.join(&e.name) } else { e.path_in(&self.dir).into_owned() })
    }

    /// The panel lists branches. Those on one commit have paths that depend on their order
    /// (`branches::entries`), which a new branch changes: the cursor stays by the name.
    fn lists_branches(&self) -> bool {
        self.dir.parent().is_some_and(|p| history::path_of(p, history::View::Branches) == self.dir)
    }

    /// The entry under the cursor, with its path (the listing holds most without, `list_lean`).
    pub fn current(&self) -> Option<Entry> {
        self.entries.get(self.cursor).map(|e| self.full(e))
    }

    /// An entry of this panel's listing with its path, as everything outside the listing takes it.
    pub fn full(&self, e: &Entry) -> Entry {
        let mut e = e.clone();
        if let std::borrow::Cow::Owned(p) = e.path_in(&self.dir) {
            e.path = p;
        }
        e
    }

    pub fn is_marked(&self, e: &Entry) -> bool {
        !self.marked.is_empty() && self.marked.contains(&*e.path_in(&self.dir))
    }

    /// The marked entries, with their paths, in the listing's order.
    pub fn marked_entries(&self) -> Vec<Entry> {
        self.entries.iter().filter(|e| self.is_marked(e)).map(|e| self.full(e)).collect()
    }

    /// The repository whose git facts the info line shows for the entry under the cursor: on
    /// `..` the one the panel is in, on a folder the folder, when it is a repository's own.
    pub fn facts_dir(&self) -> Option<PathBuf> {
        let e = self.current()?;
        if e.is_parent() {
            self.git.as_ref().map(|g| g.root.clone())
        } else {
            (e.is_dir && !e.online && !virtual_list(&self.dir)).then(|| e.path.clone())
        }
    }

    /// What the action menu and the hints are about: the marked entries (or the one under the
    /// cursor), and where they are.
    fn subject(&self) -> coxswain_core::menu::Subject {
        use coxswain_core::menu::{Place, Subject};
        let cur = self.current().filter(|e| !e.is_parent());
        let owned: Vec<Entry> = if self.marked.is_empty() { cur.iter().cloned().collect() } else { self.marked_entries() };
        let list: Vec<&Entry> = owned.iter().collect();
        let cur = cur.as_ref();
        let one = cur.filter(|c| c.is_dir && list.len() == 1).map(|c| (c.path.clone(), self.sizes.get(&c.path).copied()));
        let dir = self.dir.clone();
        // On a disk that does not answer: the place as the title's badge has it.
        let (place, big) = coxswain_core::clouds::answered(coxswain_core::clouds::LookFor::Menu, vec![dir.clone()], move |_| {
            let place = menu_place(&dir);
            let (at, size) = one.unwrap_or((dir, None));
            (place, place == Place::Disk && coxswain_core::space::worth_it(&at, size))
        })
        .unwrap_or_else(|| (self.known_place(), false));
        Subject {
            one: list.len() == 1 && cur.is_some_and(|c| c.path == list[0].path),
            marked: self.marked.len(),
            place,
            git: self.git.is_some(),
            fetches: self.git.as_ref().is_some_and(|g| coxswain_core::remote::fetches(g.summary.system)),
            zfs: self.zfs.is_some(),
            packages: coxswain_core::bsd::packages_here(&self.dir),
            big,
            whisper: false,
            // Only one file's bytes are read: the action menu offers Open games on a single file.
            ..Subject::of(&list)
        }
    }

    /// The menu's place without asking the disk: what the title's badge knows of the folder
    /// (`ui::Place`), read when it was first shown.
    fn known_place(&self) -> coxswain_core::menu::Place {
        use coxswain_core::menu::Place;
        match self.place.as_ref().filter(|(d, _)| *d == self.dir).map(|(_, p)| p) {
            Some(ui::Place::Archive(nested, facts)) if *nested || facts.as_ref().is_some_and(|f| f.0) => Place::DiskImage,
            Some(ui::Place::Archive(..)) => Place::Archive,
            Some(ui::Place::History(at, _)) if at.view == history::View::Branches && at.commit.is_none() => Place::Branches,
            Some(ui::Place::History(..)) => Place::History,
            Some(ui::Place::Snapshots) => Place::Snapshot,
            Some(ui::Place::Bin(_)) => Place::Bin,
            Some(ui::Place::Storage) => Place::Storage,
            _ if coxswain_core::zfs::in_snapshot(&self.dir).is_some() => Place::Snapshot,
            _ if self.package.is_some() => Place::Package,
            _ => Place::Disk,
        }
    }

    /// Marked entries, or the one under the cursor.
    fn targets(&self) -> Vec<PathBuf> {
        if self.marked.is_empty() {
            self.current().filter(|e| !e.is_parent()).map(|e| vec![e.path.clone()]).unwrap_or_default()
        } else {
            self.marked_entries().into_iter().map(|e| e.path).collect()
        }
    }

    fn move_cursor(&mut self, delta: isize) {
        let max = self.entries.len().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + delta).clamp(0, max) as usize;
    }
}

pub enum Prompt {
    Copy(Vec<PathBuf>),
    Move(Vec<PathBuf>),
    /// A new name for this entry, in its folder.
    Rename(PathBuf),
    Extract(Vec<PathBuf>),
    Pack(Vec<PathBuf>),
    /// A password for a new zip or 7z (none: empty), shown as stars; then typed again.
    PackPassword(Vec<PathBuf>, PathBuf),
    PackConfirm(Vec<PathBuf>, PathBuf, String),
    /// A locked archive's password, to run the copy, move or extract again with; shown as
    /// stars and kept for that run only.
    Password(Transfer, Vec<PathBuf>, PathBuf),
    /// A locked archive's password, to look into it (in that panel) with.
    Unlock(usize, PathBuf),
    /// A locked archive's password, to view the file inside it with (F3).
    Peek(PathBuf),
    Mkdir,
    /// A new branch's name: in this folder (or list of branches), from this branch of the list.
    NewBranch(PathBuf, Option<String>),
    Goto(usize),
    Mark(bool),
    /// The user flags to set on a file; the others are cleared.
    Flags(PathBuf),
    /// A clip's start and length, for *Convert video or audio* on these files.
    Clip(Vec<PathBuf>),
    /// The longest side in pixels, for *Convert or edit pictures* on these files.
    Resize(Vec<PathBuf>),
    /// The size of the parts to split this file into (`split`).
    SplitSize(PathBuf),
    /// Pick mode with `--save`: the name to save under, in the active panel's folder.
    SaveAs,
}

impl Prompt {
    /// What Enter does, as its button would say: Copy, Create, Unlock …
    pub fn verb(&self) -> String {
        t!(match self {
            Prompt::Copy(_) => "verb.copy",
            Prompt::Move(_) => "verb.move",
            Prompt::Rename(_) => "verb.rename",
            Prompt::Extract(_) => "verb.extract",
            Prompt::Pack(_) | Prompt::PackPassword(..) | Prompt::PackConfirm(..) => "verb.pack",
            Prompt::Password(..) | Prompt::Unlock(..) | Prompt::Peek(_) => "verb.unlock",
            Prompt::Mkdir | Prompt::NewBranch(..) => "verb.create",
            Prompt::Flags(_) | Prompt::Clip(_) | Prompt::Resize(_) | Prompt::SplitSize(_) => "common.apply",
            Prompt::Goto(_) => "verb.go",
            Prompt::SaveAs => "verb.save",
            Prompt::Mark(true) => "verb.mark",
            Prompt::Mark(false) => "verb.unmark",
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Transfer {
    Copy,
    Move,
    /// A move in place, under a new name (Shift+F6).
    Rename,
    Extract,
    /// Delete, for good with `true` (inside an archive always: it is taken out).
    Delete(bool),
    /// A new folder, the one path given.
    Mkdir,
}

pub enum MenuRun {
    Action(Action),
    User(config::UserCommand),
    /// A file of the scripts folder, run on the marked files.
    Script(PathBuf),
    /// The scripts folder, made when missing, in the active panel.
    ScriptsFolder,
    /// Open config.toml at `[[user_menu]]`.
    AddUser,
    /// A panel to a folder (a boot environment, a jail); none: the line to type a path in.
    Goto(usize, Option<PathBuf>),
    /// The bin in this panel (`App::open_bin`).
    Bin(usize),
    /// Cannot be gone to: why, on the status line.
    Say(String),
    /// What *Convert video or audio* or *Convert or edit pictures* makes of these files.
    Media(coxswain_core::media::Op, Vec<PathBuf>),
    /// *Convert e-book*: these books into this format (`coxswain_core::ebook::TO`).
    Ebook(&'static str, Vec<PathBuf>),
    /// Make checksums of these with this algorithm (`checksum`).
    Sums(coxswain_core::checksum::Algo, Vec<PathBuf>),
    /// Files dropped on the terminal: copied (or with `true` moved) into the active panel.
    Drop(Vec<PathBuf>, bool),
    /// Split this file into parts of this size; with none, ask for the size.
    Split(PathBuf, Option<u64>),
    /// Join the parts from this first one; `true`: the joined file replaces the one there.
    Join(PathBuf, bool),
    /// What *Export draw.io diagram* makes of these diagrams.
    Export(coxswain_core::export::Op, Vec<PathBuf>),
    /// *Preview with…*: this choice for this kind (`[preview.tools]`; "" for the default).
    PreviewTool(&'static str, &'static str),
    /// A line copied to the clipboard, said on the status line.
    CopyLine(String),
    /// Settings written (*Long files* for a folder), the helper restarted for them.
    Save(serde_json::Map<String, serde_json::Value>, String),
    /// Background reading paused, or with `None` gone on with.
    PauseReading(Option<coxswain_core::gentle::pause::For>),
    /// Settings, open at a section.
    SettingsAt(&'static str),
    /// Compare folders' menu (Ctrl+F2 while one is on).
    Folders(FoldersRun),
    /// The guide page the menu was opened on (its `back`): translated, or English again.
    Translate,
    /// Something for the preview in blocks the menu was opened on (its `back`).
    Preview(PreviewRun),
}

/// What a menu over a preview in blocks does to it (`blocks`).
pub enum PreviewRun {
    /// Press the session's button with this id.
    Press(String),
    /// A key of the preview's own, as if typed in it, with the app's action it is (F1's "This
    /// preview", Shift+F10).
    Key(Key, Option<Action>),
    /// A key line of F1's "This preview": the key as the focused block has it, never a button
    /// that shares it (`blocks::Viewer::own_key`).
    Own(Key),
    /// Open again, after a cap stopped the session.
    OpenAgain,
    /// F1 → Features, at previews in blocks.
    Features,
}

#[derive(Clone, Copy)]
pub enum FoldersRun {
    Mark,
    DiffOnly,
    Again(coxswain_core::compare::folders::Mode),
    Stop,
    /// Make the side given (0 left, 1 right) like the other.
    Make(usize),
}

pub struct MenuItem {
    pub key: String,
    pub label: String,
    pub run: MenuRun,
    /// The heading it is listed under, if the menu has headings.
    pub group: Option<String>,
}

/// The menu's items whose label holds the filter, as indexes: the keys and the drawing agree.
/// The label that is the filter comes first, then those that start with it: "The bin" before
/// "Undo: move "a.txt" to the bin" (#1269).
pub(crate) fn menu_visible(items: &[MenuItem], filter: &str) -> Vec<usize> {
    let f = filter.to_lowercase();
    let mut shown: Vec<(u8, usize)> = (0..items.len())
        .filter_map(|i| {
            let l = items[i].label.to_lowercase();
            l.contains(&f).then(|| (if l == f { 0 } else if l.starts_with(&f) { 1 } else { 2 }, i))
        })
        .collect();
    shown.sort();
    shown.into_iter().map(|(_, i)| i).collect()
}

/// How long a link's question waits before Enter opens it: the Enter that asked, held, repeats.
pub(crate) const LINK_WAIT: Duration = Duration::from_millis(400);

pub enum Dialog {
    /// Show keys as they arrive: a line per key event, newest last; `esc`: the last was Esc,
    /// so another closes it.
    Keys { lines: Vec<String>, esc: bool },
    Input { title: String, label: String, value: String, prompt: Prompt },
    /// Delete `paths`; `forever` skips the trash.
    Confirm { title: String, text: String, paths: Vec<PathBuf>, forever: bool },
    /// F8 refused by folders on the way open to other users, all the user's own: close them
    /// (`fs::close_on_way`) and move `paths` to the bin (#1264).
    CloseOpen { title: String, text: String, paths: Vec<PathBuf> },
    /// Pick mode with `--save`: `path` is there; may the program that asked replace it?
    Overwrite { title: String, text: String, path: PathBuf },
    /// A game database too large to open inside its archive: unpack it beside the archive, and
    /// open it there (`archive::beside`).
    Beside { title: String, text: String, beside: Box<coxswain_core::archive::Beside> },
    /// Restore, delete for good or empty the bin: `paths` (none to empty it), asked first;
    /// `free_name`: a restore whose place is taken comes back beside it; `asked`: the bins the
    /// question counted, the only ones it acts on.
    Bin { title: String, text: String, op: coxswain_core::bin::Op, paths: Vec<PathBuf>, free_name: bool, asked: coxswain_core::bin::Asked },
    /// Switch to the branch `entry` of the list of branches `dir`.
    Switch { title: String, text: String, dir: PathBuf, entry: String },
    /// Run the F2 entry `line` in `dir`, which may give a file's name to a program that reads
    /// it as code? `text` shows the exact command (#1871); `fits`: all of it has been on screen.
    RunUser { title: String, text: String, line: Line, dir: PathBuf, wait: bool, fits: bool },
    /// Read the history at `to` from the Subversion or CVS server `server`? Asked once per server.
    Server { title: String, text: String, server: String, to: PathBuf, feature: &'static str },
    /// Find: the query, the kind chip, whether it is limited to the panel's folder (`here`),
    /// what was found, the cursor (on a row of `find::rows`, or on a source of the answer), the
    /// first row in sight, and what shows. Ask's questions and answers are in `App::chat`.
    Search { query: String, chip: Kind, here: bool, found: Found, cursor: usize, offset: usize, show: Show },
    /// Open a link of an answer in the browser? Its host and whole address; `fits`: all of it has
    /// been on screen; `at`: when it was asked (a held Enter must not open it, `LINK_WAIT`). `back`: Find, where it stands.
    Link { link: coxswain_core::preview::weblink::WebLink, fits: bool, at: Instant, back: Box<Dialog> },
    /// `direct`: a typed key runs the item with that key (F2); otherwise it filters (F9).
    /// `feature`: what F1 in it shows (`coxswain_core::features`). `back`: the dialog it was
    /// opened from (the guide's viewer), shown again on Esc.
    Menu { title: String, filter: String, items: Vec<MenuItem>, cursor: usize, direct: bool, feature: &'static str, back: Option<Box<Dialog>> },
    Help { scroll: u16 },
    /// F1 → Features (Tab in Help, F1 in a dialog): the filter, the features it keeps, the one
    /// under the cursor, what Enter (Read more) said, and the dialog Esc goes back to.
    Features { filter: String, list: Vec<coxswain_core::features::Entry>, cursor: usize, said: Option<String>, back: Option<Box<Dialog>> },
    /// The full guide built in (F9 → Full guide, D in Help): its pages, or with words typed the
    /// lines that hold them; Enter shows one in the viewer, Esc there comes back here.
    Manual { filter: String, rows: Vec<coxswain_core::manual::Hit>, cursor: usize, back: Option<Box<Dialog>> },
    Message { title: String, text: String },
    /// Mistakes in config.toml, shown at start (`coxswain_core::notices::refused`): Enter opens
    /// the file at `line`, the first one's.
    Refused { text: String, line: usize },
    /// Make `pdfs` searchable? `text` says what it writes, which program runs and what a first
    /// run pulls.
    Searchable { title: String, text: String, pdfs: Vec<PathBuf> },
    /// Make `op` of `files`? `text` says what it writes, which program runs and what a first
    /// run pulls.
    Media { title: String, text: String, op: coxswain_core::media::Op, files: Vec<PathBuf> },
    /// Transcribe `files`? `text` says how much sound, how long it takes here, and what it
    /// fetches first.
    Transcribe { title: String, text: String, files: Vec<PathBuf> },
    /// Make `op` of `files`? `text` says what it writes, which program runs and what a first
    /// run pulls.
    Export { title: String, text: String, op: coxswain_core::export::Op, files: Vec<PathBuf> },
    /// Scan `targets` for viruses? `text` says what it reads, the database and its update,
    /// and what a first run pulls.
    VirusScan { title: String, text: String, targets: Vec<PathBuf> },
    /// What a virus scan found: each file with what to do with it.
    Viruses(Box<viruses::Found>),
    /// The git config, full screen (Alt+C).
    GitConfig(Box<git_config::Viewer>),
    /// Convert `books` into `to`? `text` says what it writes, which calibre runs and what a first
    /// run pulls.
    Ebook { title: String, text: String, to: &'static str, books: Vec<PathBuf> },
    /// Find and replace across files (`replace`).
    Replace(Box<replace::Viewer>),
    /// Permissions and dates in bulk (`attrs`).
    Attrs(Box<attrs::Viewer>),
    /// Make one side like the other (`compare::sync`).
    Sync(Box<sync::Viewer>),
    /// A file in the built-in viewer, full screen (F3); `back`: the dialog it was opened from
    /// (a BOM's source), shown again when it closes.
    View { v: Box<viewer::Viewer>, back: Option<Box<Dialog>> },
    /// A file in the built-in editor, full screen (Shift+F4; F4 with no editor set); `back` as
    /// for `View`.
    Edit { e: Box<editor::Editor>, back: Option<Box<Dialog>> },
    /// Two files compared, full screen (Shift+F2).
    Compare(Box<compare::Viewer>),
    /// Where the space goes, full screen (Alt+U).
    Space(Box<space::Viewer>),
    /// A preview drawn in blocks (`blocks`, `coxswain_core::preview`), full screen (F3).
    Preview(Box<blocks::Viewer>),
    /// Settings, full screen (F12, F9 → Settings, `--settings`).
    Settings(Box<settings::Settings>),
    /// The first-run guide, full screen (the first start, F1 → G, Settings → Overview).
    Guide(Box<guide::Guide>),
}

/// Whether the file at `path` is a backgammon match (`.mat`, an SGF of backgammon games): by
/// its ending first, then its first bytes.
fn is_match(path: &Path) -> bool {
    #[cfg(feature = "games")]
    return coxswain_core::backgammon::sniff(path);
    #[cfg(not(feature = "games"))]
    {
        let _ = path;
        false
    }
}

/// The feature F1 shows for a preview in blocks: a games file's family (chess, draughts,
/// xiangqi, shogi, bridge), else the blocks' own page.
fn preview_feature(path: &Path) -> &'static str {
    if is_match(path) {
        return "backgammon";
    }
    #[cfg(feature = "games")]
    if coxswain_core::go::is_sgf(path) {
        return "go";
    }
    #[cfg(feature = "games")]
    if coxswain_core::chess::sniff(path).is_some() {
        use coxswain_core::chess::Format;
        return match coxswain_core::chess::games::kind(path) {
            Format::Pdn => "draughts",
            Format::Xiangqi => "xiangqi",
            Format::Kif | Format::Csa => "shogi",
            Format::Pbn => "bridge",
            _ => "chess",
        };
    }
    let _ = path;
    "blocks"
}

/// The feature a dialog is about (`coxswain_core::features`), for F1 in it.
fn feature_of(d: &Dialog) -> Option<&'static str> {
    Some(match d {
        Dialog::Input { prompt, .. } => match prompt {
            Prompt::Copy(_) => "copy",
            Prompt::Move(_) | Prompt::Rename(_) => "move_and_rename",
            Prompt::Extract(_) | Prompt::Pack(_) | Prompt::PackPassword(..) | Prompt::PackConfirm(..) => "pack_and_extract",
            Prompt::Password(..) | Prompt::Unlock(..) | Prompt::Peek(_) => "archive_passwords",
            Prompt::Mkdir => "new_folder",
            Prompt::NewBranch(..) => "git_branches",
            Prompt::Goto(_) => "moving",
            Prompt::Mark(_) => "marking",
            Prompt::Flags(_) => "properties",
            Prompt::Clip(_) => "convert_media",
            Prompt::Resize(_) => "edit_pictures",
            Prompt::SplitSize(_) => "split_and_join",
            Prompt::SaveAs => "pick",
        },
        Dialog::Confirm { .. } | Dialog::CloseOpen { .. } => "delete",
        Dialog::Overwrite { .. } => "pick",
        Dialog::Beside { .. } => "chess",
        Dialog::Bin { .. } => "bin",
        Dialog::Searchable { .. } => "searchable_pdf",
        Dialog::Media { op, .. } => media_feature(op.program()),
        Dialog::Ebook { .. } => "ebooks",
        Dialog::Transcribe { .. } => "transcripts",
        Dialog::Export { op, .. } => export_feature(*op),
        Dialog::VirusScan { .. } | Dialog::Viruses(_) => "virus_scan",
        Dialog::Switch { .. } => "git_branches",
        Dialog::RunUser { .. } => "user_menu",
        Dialog::Server { feature, .. } => feature,
        Dialog::Menu { feature, .. } => feature,
        Dialog::Search { .. } => "find_file",
        Dialog::Link { .. } => "ask",
        Dialog::GitConfig(_) => "git_config",
        Dialog::Replace(_) => "find_replace",
        Dialog::Attrs(_) => "permissions_and_dates",
        Dialog::Sync(_) => "compare_folders",
        Dialog::View { .. } => "view_and_edit",
        Dialog::Edit { .. } => "editor",
        Dialog::Compare(_) => "compare_files",
        Dialog::Space(_) => "space",
        Dialog::Preview(v) => v.path().map_or("blocks", |p| preview_feature(&p)),
        Dialog::Settings(_) => "settings_window",
        Dialog::Guide(_) => "first_run",
        Dialog::Refused { .. } => "configuration",
        Dialog::Keys { .. } => "change_keys",
        Dialog::Manual { .. } => "full_guide",
        Dialog::Help { .. } | Dialog::Features { .. } | Dialog::Message { .. } => return None,
    })
}

/// `editor`'s program when it is plainly not there: a bare name not on the PATH, or a path to
/// nothing. A command with `$` or `~` is the shell's to read, and left to it.
fn editor_missing(editor: &str) -> Option<String> {
    let prog = editor.split_whitespace().next()?.to_string();
    let gone = if prog.contains(['$', '~', '"', '\'']) {
        false
    } else if prog.contains(std::path::MAIN_SEPARATOR) || prog.contains('/') {
        !Path::new(&prog).exists()
    } else {
        coxswain_core::tools::which(&prog).is_none()
    };
    gone.then_some(prog)
}

/// The pager the built-in viewer hands a file to: `$PAGER`, else less (more on Windows).
fn pager() -> String {
    std::env::var("PAGER").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| if cfg!(windows) { "more".into() } else { "less".into() })
}

/// An error under `title` (what could not be done): its cause in one line, the raw text under
/// Details when it says more.
fn failure(title: String, raw: &str) -> Dialog {
    let cause = coxswain_core::fs::cause(raw);
    let text = if cause == raw.trim() { cause } else { format!("{cause}\n\n{}:\n{}", t!("dialog.details"), raw.trim()) };
    Dialog::Message { title, text }
}

/// No key or mouse for this long: a feature tip may come.
const TIP_IDLE: Duration = Duration::from_secs(20);

/// What Find shows under its field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    List,
    /// The questions asked and their answers.
    Answer,
    /// The name syntax and the prefixes (F1).
    Syntax,
}

/// A question asked in Find file, the sources it was answered from, and the answer so far.
#[derive(Default)]
pub struct Turn {
    pub question: String,
    pub sources: Vec<PathBuf>,
    /// For each source, how many near copies of it were left out ("and 3 similar files").
    pub similar: Vec<usize>,
    /// How much was read: "12 excerpts from 7 files, about 6000 words".
    pub read: String,
    /// For each source, its disk when that is not plugged in.
    pub away: Vec<Option<coxswain_core::store::Away>>,
    pub answer: String,
    /// The answer as it is drawn, read as it comes.
    reading: coxswain_core::answer::Answer,
    pub blocks: Vec<coxswain_core::answer::Block>,
    pub error: Option<String>,
}

impl Turn {
    fn piece(&mut self, text: &str) {
        self.answer.push_str(text);
        if let Some(new) = self.reading.push(text) {
            coxswain_core::answer::apply(&mut self.blocks, new);
        }
    }

    /// The link under the cursor, which goes on from the sources to the answer's links.
    fn link(&self, cursor: usize) -> Option<&str> {
        coxswain_core::answer::links(&self.blocks).get(cursor.checked_sub(self.sources.len())?).copied()
    }

    fn has_links(&self) -> bool {
        self.link(self.sources.len()).is_some()
    }

    /// No more comes: what was held back shows.
    fn end(&mut self) {
        let new = self.reading.finish();
        coxswain_core::answer::apply(&mut self.blocks, new);
    }
}

/// What a guide page's translation thread sends: a section's number and its text so far, then
/// every section (none: stopped) or why it failed.
enum Translated {
    SoFar(usize, String),
    Done(Result<Option<Vec<String>>, String>),
}

/// What an Ask sends back while it runs.
enum AskMsg {
    Sources(Vec<PathBuf>, Vec<usize>, String, Vec<Option<coxswain_core::store::Away>>),
    Piece(String),
    Done(Result<(), String>),
}

/// What git tells of a panel's folder, as it comes: the status, then each entry's last commit.
/// Also its ZFS dataset, and the package whose files it lists.
enum Git {
    Status(Option<Box<git::Status>>),
    Last(Option<Arc<Lasts>>),
    Zfs(Option<Box<coxswain_core::zfs::Facts>>),
    Package(Option<String>),
    /// The git facts of a repository's folder (`Panel::facts_dir`), one line.
    Facts(PathBuf, Option<String>),
}

/// Work done by the main loop after a frame: what needs the real terminal, and what takes a
/// while, so the status line says so first.
enum Run {
    /// A line Coxswain built, by sh; `typed`: the command line's own, by the user's `$SHELL`.
    Shell { line: Line, typed: bool, dir: PathBuf, wait: bool },
    ShowOutput,
}

/// A tab line as drawn: its row, and each tab's columns and number among the side's tabs.
pub type TabHits = Option<(Rect, Vec<(u16, u16, usize)>)>;

pub struct App {
    pub cfg: Config,
    keymap: HashMap<Key, Action>,
    pub theme: config::Theme,
    pub glyphs: Glyphs,
    pub panels: [Panel; 2],
    /// Each side's tabs (`panel_tabs`): the one shown is `panels[side]`, its place here empty.
    pub tabs: [coxswain_core::panel_tabs::Strip<Option<Panel>>; 2],
    /// Whether this window had a second tab, or started from the saved ones (`save_tabs`).
    tabs_ours: bool,
    /// The tab lines drawn last (a side with more than one tab): the row, and each tab's
    /// columns, for mouse hits.
    pub tab_hits: [TabHits; 2],
    pub active: usize,
    pub cmdline: String,
    pub dialog: Option<Dialog>,
    pub status: Option<String>,
    /// The hint the command line shows while it is empty (`menu::hint`), and what it was
    /// worked out for.
    pub hint: Option<(&'static str, String)>,
    hint_for: Option<coxswain_core::menu::Subject>,
    /// What Enter does on the entry under the cursor (`enter::label`), for the entry it was
    /// worked out for: the command line says it while it is empty.
    pub enter_on: Option<(PathBuf, Option<String>)>,
    /// What is under the cursor may have changed (a key, a click, a listing, git): the hint
    /// is worked out again only then.
    hint_stale: bool,
    /// Find shows how to limit it to the panel's folder: the first few times it opens.
    pub find_hint: bool,
    pub quick: Option<String>,
    /// The command line was opened on its key (typing jumps to names): letters go to it.
    pub cmd_open: bool,
    pub show_hidden: bool,
    pub index: Arc<Client>,
    /// Panel rectangles from the last draw, for mouse hits.
    pub areas: [Rect; 2],
    git_tx: mpsc::Sender<(PathBuf, Git)>,
    git_rx: mpsc::Receiver<(PathBuf, Git)>,
    /// Folders with a git status read on its way; `true` when it must be read once more as
    /// it ends, because something changed while it ran.
    git_busy: Arc<std::sync::Mutex<HashMap<PathBuf, bool>>>,
    update_rx: mpsc::Receiver<(String, Option<coxswain_core::update::Upgrade>)>,
    sizer: Arc<coxswain_core::sizes::Sizer>,
    /// Folder sizes arrive here: the panel's folder, the folder measured, its bytes.
    sizes_tx: mpsc::Sender<(PathBuf, PathBuf, u64)>,
    sizes_rx: mpsc::Receiver<(PathBuf, PathBuf, u64)>,
    /// Searches to run, and their answers by generation.
    search_tx: mpsc::Sender<FindJob>,
    search_rx: mpsc::Receiver<(u64, Found)>,
    search_gen: u64,
    /// The last search whose answer came: behind `search_gen` while one is out.
    search_got: u64,
    /// The search Enter on Find's not-plugged-in line started: its answer keeps the cursor there.
    find_away_gen: Option<u64>,
    /// Ask in Find file: the turns so far, the answer on its way, and its stop flag. Closing
    /// Find file forgets them.
    pub chat: Vec<Turn>,
    ask_rx: Option<mpsc::Receiver<AskMsg>>,
    /// A guide page being translated (**t** in its viewer): the page, what comes, and Stop.
    translating: Option<(String, mpsc::Receiver<Translated>, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// The server elsewhere the user was told a page goes to: the next **t** sends it.
    translate_sure: Option<(String, String)>,
    ask_stop: Arc<std::sync::atomic::AtomicBool>,
    /// The chat model Ask last checked, the answer on its way, and why it cannot answer.
    ask_checked: Option<String>,
    ask_check_rx: Option<mpsc::Receiver<Option<String>>>,
    pub ask_problem: Option<String>,
    /// The Find tips sent away for good (Delete), read when Find opens.
    pub find_dismissed: Vec<String>,
    /// Find's rows on a slow model and its tips (`setup::poor`), and when they were worked out:
    /// again a second later while Find is open (the machine probe ends in the background), and at once after
    /// a change to the settings.
    slow: (Option<Instant>, Vec<coxswain_core::setup::Poor>),
    /// When `tell` last looked.
    told: Instant,
    /// The last key or mouse event: a feature tip waits for the user to be idle.
    idle: Instant,
    /// The notice `tell` put on the status line, until it is drawn (`draw`): its id.
    notice: Option<String>,
    /// The stop flag of each panel's measuring.
    measuring: [Arc<std::sync::atomic::AtomicBool>; 2],
    run: Option<Run>,
    /// The copy, move, delete, extract or pack running on its thread; one at a time.
    job: Option<Job>,
    /// A preview's proposed change being saved, on a thread (`blocks::Saving`).
    saving: Option<blocks::Saving>,
    /// The keys typed meanwhile, done in order afterwards (`hold`).
    held: std::collections::VecDeque<Key>,
    /// *Make PDF searchable* running on its thread; one at a time.
    searchable: Option<runs::Run>,
    /// Its question being worked out on a thread (podman is asked whether it has the image):
    /// the PDFs, and the dialog's text or why it cannot run.
    searchable_plan: Option<mpsc::Receiver<SearchablePlan>>,
    /// *Convert video or audio* or *Convert or edit pictures* running on its thread, one at a
    /// time; the question being worked out.
    media: Option<runs::Run>,
    media_plan: Option<mpsc::Receiver<MediaPlan>>,
    /// *Long files*' choices for a folder being worked out (the store's cost of each): the
    /// folder's name and the choices.
    long_files_plan: Option<mpsc::Receiver<(String, Vec<coxswain_core::long_files::Choice>)>>,
    /// calibre on its thread (`ebook`), one run at a time, converting books into a format; and its
    /// question being worked out.
    ebook: Option<runs::Run>,
    ebook_plan: Option<mpsc::Receiver<ebook::EbookPlan>>,
    /// A plugin installed, removed or chosen in Settings: the search helper starts again once
    /// Settings is left, by any way (`settle_plugins`), so Find and Ask read with what shows
    /// each type now.
    #[cfg(feature = "plugins")]
    pub(crate) plugins_changed: bool,
    /// A plugin being installed or removed on a thread. Here, not in Settings: another job's
    /// message may take Settings' place meanwhile.
    #[cfg(feature = "plugins")]
    pub(crate) plugin_rx: Option<mpsc::Receiver<settings_plugins::Worked>>,
    /// F3 on a file a plugin shows: its session opened on a thread (`open_plugin`), the UI
    /// drawing on meanwhile; the file and the plugin's name come back with it.
    #[cfg(feature = "plugins")]
    plugin_opening: Option<mpsc::Receiver<PluginOpened>>,
    /// Checksums being made or checked, on their thread.
    work: Option<Work>,
    /// What opens once the copy under way is whole: a game database unpacked beside its
    /// archive (`unpack_beside`).
    open_after: Option<PathBuf>,
    /// Fetch or Pull under way (`coxswain_core::remote`).
    remote: Option<RemoteRun>,
    /// *Transcribe speech*'s question being worked out on a thread (the lengths of the
    /// recordings are read): the files and the dialog's text.
    transcribe_plan: Option<mpsc::Receiver<(Vec<PathBuf>, String)>>,
    /// *Build PDF of AsciiDoc* or *Export draw.io diagram* running on its thread, one at a
    /// time; the question being worked out.
    export: Option<runs::Run>,
    export_plan: Option<mpsc::Receiver<ExportPlan>>,
    /// *Scan for viruses* running on its thread, one at a time; and its question being worked
    /// out (the files are counted, podman is asked for the image).
    viruses: Option<viruses::Run>,
    viruses_plan: Option<mpsc::Receiver<viruses::Plan>>,
    /// What Ctrl+Z undoes, the newest last.
    undo: coxswain_core::undo::History,
    /// Folders listed on a thread: a history's commits (git can take seconds), and a folder
    /// not read within `list_wait` (a million files take seconds too). The folder, the entry
    /// to put the cursor on, the listing.
    list_tx: mpsc::Sender<(PathBuf, Option<PathBuf>, std::io::Result<Vec<Entry>>)>,
    list_rx: mpsc::Receiver<(PathBuf, Option<PathBuf>, std::io::Result<Vec<Entry>>)>,
    /// How long a key waits for a folder to be listed before the panel shows it as being read
    /// and the keys go on.
    list_wait: Duration,
    /// Tests hold the listing threads with it (a write lock) until they have looked at the
    /// panel meanwhile, so a small folder cannot be listed before they look.
    #[cfg(test)]
    list_hold: Option<Arc<std::sync::RwLock<()>>>,
    last_click: Option<(Instant, u16, u16)>,
    /// Properties being read on a thread.
    props_rx: Option<mpsc::Receiver<Result<bfs::Props, String>>>,
    /// An object being fetched from a cloud store on a thread, to view (`storage_view`).
    storage_rx: Option<mpsc::Receiver<std::io::Result<PathBuf>>>,
    /// The panels' folders and their repositories' `.git`, watched: what changes on disk is
    /// read again.
    watch: coxswain_core::fs::Watch,
    /// The panels' folders and repositories `watch` was given folders for: they are worked out
    /// again (the bin read, `.git` looked for) only when these change, not at every tick.
    /// Last, the bin's own folders, when a panel shows the bin.
    watch_for: (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>),
    /// What a panel's title says of its folder that git or the disk must be asked
    /// (`ui::Place::read`), read on a thread: the folder and what it is.
    place_tx: mpsc::Sender<(PathBuf, ui::Place)>,
    place_rx: mpsc::Receiver<(PathBuf, ui::Place)>,
    /// What Enter does on an entry, as its look ended (`follow_enter`).
    enter_tx: mpsc::Sender<(PathBuf, Option<String>)>,
    enter_rx: mpsc::Receiver<(PathBuf, Option<String>)>,
    /// Tests hold the threads that read a title's facts with it (a write lock).
    #[cfg(test)]
    place_hold: Option<Arc<std::sync::RwLock<()>>>,
    /// git or the disk asked on a key (a switch of branches, a snapshot's diff, a file's
    /// package), on a thread, one at a time: what the status line says meanwhile, and what
    /// comes of it.
    later: Option<(String, mpsc::Receiver<Later>)>,
    /// Space, put aside while View, Edit or Delete has a file of it: back when that is done,
    /// without the file if it went.
    space_back: Option<(Box<space::Viewer>, PathBuf)>,
    /// What a background job wanted to show while the editor was open: shown once it closes,
    /// so the editor and its unsaved text are never put away by it.
    waiting: Vec<Dialog>,
    /// Compare folders' summary was put on the status line once it was done.
    folders_said: bool,
    /// What a run that made one side like the other did: kept in front of the compare's
    /// summary when it is compared again after it.
    folders_lead: Option<String>,
    quit: bool,
    /// Pick mode (`--pick`): what is asked for, and what was chosen (none: cancelled).
    pub pick: Option<coxswain_core::pick::Request>,
    picked: Option<Vec<PathBuf>>,
    /// Under the pack, copy or move dialog's field: that the disk may be short of room to write
    /// into an archive (`archive::short_of_room`). Cleared by each new input dialog.
    input_note: Option<String>,
}

/// What came of work started on a key and done on a thread (`App::later`).
enum Later {
    /// What git said, and what could not be done if it refused (`App::git_said`).
    Said(String, std::io::Result<String>),
    /// A snapshot's file against now: the diff to view, none when it is the same.
    Diff(std::io::Result<Option<PathBuf>>),
    /// The panel, the file asked about, its name, and whether a package has it.
    Package(usize, PathBuf, String, bool),
}

/// A file operation on its thread. It says how far it is (the item it is on), then what failed.
struct Job {
    op: Option<Transfer>,
    src: Vec<PathBuf>,
    dst: PathBuf,
    password: Option<String>,
    /// The panel and the entry to put its cursor on when done.
    select: Option<(usize, PathBuf)>,
    /// What the status line says meanwhile.
    line: String,
    rx: mpsc::Receiver<JobMsg>,
    /// Esc on the progress line sets it (`undo::run`); an undo has none.
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// How far inside the item it is on, where that is known (an extract).
    bytes: Arc<coxswain_core::undo::Bytes>,
    /// Why a put in the bin was refused by folders on the way, and the fix (`JobMsg::Way`).
    way: Option<OpenWay>,
}

impl Job {
    /// The progress line: `line`, how far in bytes where known, then that Esc stops it, or
    /// that it is stopping.
    fn shown(&self) -> String {
        let line = match self.bytes.line() {
            Some(b) => format!("{} · {b}", self.line),
            None => self.line.clone(),
        };
        match &self.stop {
            Some(s) if s.load(std::sync::atomic::Ordering::Relaxed) => format!("{line} · {}", t!("searchable.stopping")),
            Some(_) => format!("{line} · {}", t!("searchable.stop_key", "key" => "Esc")),
            None => line,
        }
    }
}

/// `fs::open_way`: why, the fix's label, the paths kept out.
type OpenWay = (String, Option<String>, Vec<PathBuf>);

enum JobMsg {
    At(usize),
    /// What failed, what can be undone of what did not, and when stopped, how far it got.
    Done(Vec<(PathBuf, std::io::Error)>, Record, Option<String>),
    /// Before `Done` of a put in the bin that failed: why folders on the way kept items out,
    /// and the fix (`fs::open_way`), looked at on the job's thread.
    Way(Option<OpenWay>),
    /// An undo has ended: what came of it.
    Undone(coxswain_core::undo::Undone),
}

/// The PDFs, and the question's text or why it cannot run.
type SearchablePlan = (Vec<PathBuf>, Result<String, String>);

/// Checksums being made or checked on their thread (`checksum`): what it is (its action), how
/// far, and the flag that stops it.
struct Work {
    action: Action,
    progress: coxswain_core::checksum::Progress,
    /// The status line it showed last: another message is not written over.
    shown: String,
    stop: Arc<std::sync::atomic::AtomicBool>,
    rx: mpsc::Receiver<WorkMsg>,
}

/// Fetch or Pull on its thread: the tool's last progress line, and the flag Esc sets.
struct RemoteRun {
    action: Action,
    line: String,
    /// The status line it showed last: another message is not written over.
    shown: String,
    stop: Arc<std::sync::atomic::AtomicBool>,
    rx: mpsc::Receiver<RemoteMsg>,
}

enum RemoteMsg {
    At(String),
    Done(std::io::Result<String>),
}

enum WorkMsg {
    At(coxswain_core::checksum::Progress),
    Made(std::io::Result<coxswain_core::checksum::Made>),
    /// The list checked, and what came of it (and whether it was stopped).
    Checked(PathBuf, std::io::Result<(Vec<coxswain_core::checksum::Checked>, bool)>),
    Split(std::io::Result<coxswain_core::split::Split>),
    Joined(std::io::Result<coxswain_core::split::Joined>),
}

/// What to make of which files, and the question's text or why it cannot run.
type MediaPlan = (coxswain_core::media::Op, Vec<PathBuf>, Result<String, String>);

/// The feature (F1) and the action of ffmpeg's and ImageMagick's work.
fn media_feature(p: coxswain_core::media::Program) -> &'static str {
    p.feature()
}
fn media_action(p: coxswain_core::media::Program) -> Action {
    p.action()
}

/// What to make of which files, and the question's text or why it cannot run.
type ExportPlan = (coxswain_core::export::Op, Vec<PathBuf>, Result<String, String>);

/// The feature (F1) and the action of an export.
fn export_feature(op: coxswain_core::export::Op) -> &'static str {
    if op == coxswain_core::export::Op::AdocPdf { "adoc_pdf" } else { "drawio_export" }
}
fn export_action(op: coxswain_core::export::Op) -> Action {
    if op == coxswain_core::export::Op::AdocPdf { Action::AdocPdf } else { Action::DrawioExport }
}

/// A search for Find: its generation, the query, the kind chip, the folder it is limited to,
/// and how many hits a group shows.
/// With whether the hits on disks that are not plugged in are shown.
type FindJob = (u64, String, Kind, Option<PathBuf>, usize, bool);

/// The searching thread: it runs the newest search asked for, after a pause for more typing,
/// and skips the ones typed over meanwhile.
fn searcher(index: Arc<Client>) -> (mpsc::Sender<FindJob>, mpsc::Receiver<(u64, Found)>) {
    let (ask, asked) = mpsc::channel::<FindJob>();
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(mut job) = asked.recv() {
            // Typing goes on: wait for it to pause, and take the last word of it.
            loop {
                while let Ok(newer) = asked.try_recv() {
                    job = newer;
                }
                std::thread::sleep(Duration::from_millis(80));
                match asked.try_recv() {
                    Ok(newer) => job = newer,
                    Err(_) => break,
                }
            }
            let (generation, query, kind, scope, rows, away) = job;
            let found = index.find(&query, scope.as_deref(), kind, rows, away);
            if tell.send((generation, found)).is_err() {
                return;
            }
        }
    });
    (ask, told)
}

/// What a key does to a command line that has text.
#[derive(Debug, PartialEq)]
enum LineKey {
    Run,
    Erase,
    /// Ctrl+W: the last word, as in a shell (never Close tab while a command is typed).
    EraseWord,
    Clear,
    Type(char),
    /// An editing key the line cannot use (it edits at its end only): swallowed, so Delete
    /// never deletes the entry under the cursor while typing a command.
    Keep,
}

/// `None`: the key is the panel's after all (a chord such as Ctrl+Enter, or an action key).
fn line_key(key: Key, plain: Option<char>) -> Option<LineKey> {
    let bare = !key.ctrl && !key.alt;
    Some(match (key.code, plain) {
        (KeyCode::Enter, _) if bare => LineKey::Run,
        (KeyCode::Backspace, _) if bare => LineKey::Erase,
        (KeyCode::Char('w'), _) if key.ctrl && !key.alt && !key.shift => LineKey::EraseWord,
        (KeyCode::Esc, _) => LineKey::Clear,
        (KeyCode::Delete | KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End, _) if bare => LineKey::Keep,
        (_, Some(c)) => LineKey::Type(c),
        _ => return None,
    })
}

/// The operation a job runs (`None`: packing into `dst`; a 7z's names are hidden too, what
/// the desktop app does by default).
fn job_op(op: Option<Transfer>) -> coxswain_core::undo::Op {
    use coxswain_core::undo::Op;
    match op {
        None => Op::Pack { hide_names: true },
        Some(Transfer::Copy) => Op::Copy,
        Some(Transfer::Move | Transfer::Rename) => Op::Move,
        Some(Transfer::Extract) => Op::Extract,
        Some(Transfer::Delete(false)) => Op::Trash,
        Some(Transfer::Delete(true)) => Op::Forever,
        Some(Transfer::Mkdir) => Op::Mkdir,
    }
}

/// A folder listed by a program (git, zfs, pkg), which can take a while: read on a thread.
/// The folder all of `files` are in, for showing their paths short.
fn common_dir(files: &[PathBuf]) -> Option<PathBuf> {
    let mut dir = files.first()?.parent()?.to_path_buf();
    while !files.iter().all(|f| f.starts_with(&dir)) {
        dir = dir.parent()?.to_path_buf();
    }
    Some(dir)
}

/// What kind of place `dir` is, for the action menu and the hints; asks the disk.
fn menu_place(dir: &Path) -> coxswain_core::menu::Place {
    use coxswain_core::menu::Place;
    let at = history::split(dir);
    let inside = coxswain_core::archive::split(dir);
    if inside.as_ref().is_some_and(|(a, i)| coxswain_core::archive::read_only(a) || coxswain_core::archive::nested(a, i, true)) {
        Place::DiskImage
    } else if inside.is_some() {
        Place::Archive
    } else if at.as_ref().is_some_and(|at| at.view == history::View::Branches && at.commit.is_none()) {
        Place::Branches
    } else if at.is_some() || history::is_history(dir) {
        Place::History
    } else if coxswain_core::zfs::is_read_only(dir) {
        Place::Snapshot
    } else if coxswain_core::bsd::split(dir).is_some() {
        Place::Package
    } else if coxswain_core::bin::is_bin(dir) {
        Place::Bin
    } else if coxswain_core::storage::inside(dir) {
        Place::Storage
    } else {
        Place::Disk
    }
}

fn virtual_list(dir: &Path) -> bool {
    history::is_history(dir) || coxswain_core::zfs::split(dir).is_some() || coxswain_core::bsd::split(dir).is_some() || coxswain_core::storage::inside(dir)
}

impl App {
    fn new(cfg: Config, left: PathBuf, right: PathBuf) -> Result<App, String> {
        // The servers a Subversion or CVS history may be read from.
        coxswain_core::wc::allow(&coxswain_core::state::AppState::load().history_servers);
        let index = Client::start(&cfg.search);
        App::with_index(cfg, left, right, index)
    }

    fn with_index(cfg: Config, left: PathBuf, right: PathBuf, index: Arc<Client>) -> Result<App, String> {
        let keymap = cfg.keymap()?;
        let (git_tx, git_rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        let (sizes_tx, sizes_rx) = mpsc::channel();
        let (list_tx, list_rx) = mpsc::channel();
        let (place_tx, place_rx) = mpsc::channel();
        let (enter_tx, enter_rx) = mpsc::channel();
        let (search_tx, search_rx) = searcher(index.clone());
        if cfg.check_updates {
            // When it starts, then every hour (a request only once a day): each new version once.
            std::thread::spawn(move || {
                let mut told = String::new();
                loop {
                    if let Some((v, how)) = coxswain_core::update::check().filter(|(v, _)| *v != told) {
                        if update_tx.send((v.clone(), how)).is_err() {
                            return;
                        }
                        told = v;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(3600));
                }
            });
        }
        let show_hidden = cfg.show_hidden;
        // Listed by `load` below, on a thread when that takes long, so the first frame is
        // drawn at once even for a folder of a million files.
        let ((left, left_file), (right, right_file)) = (Panel::unlisted(left), Panel::unlisted(right));
        let app = App {
            keymap,
            theme: cfg.theme(),
            glyphs: cfg.glyphs(),
            panels: [left, right],
            tabs: [coxswain_core::panel_tabs::Strip::new(None), coxswain_core::panel_tabs::Strip::new(None)],
            tabs_ours: false,
            tab_hits: [None, None],
            active: 0,
            cmdline: String::new(),
            dialog: None,
            status: None,
            hint: None,
            hint_for: None,
            enter_on: None,
            hint_stale: true,
            find_hint: false,
            quick: None,
            cmd_open: false,
            show_hidden,
            index: index.clone(),
            areas: [Rect::default(); 2],
            git_tx,
            git_rx,
            git_busy: Default::default(),
            update_rx,
            sizer: Arc::new(coxswain_core::sizes::Sizer::new(Some(index.clone()))),
            sizes_tx,
            sizes_rx,
            search_tx,
            search_rx,
            search_gen: 0,
            search_got: 0,
            find_away_gen: None,
            chat: vec![],
            ask_rx: None,
            translating: None,
            translate_sure: None,
            ask_stop: Arc::default(),
            ask_checked: None,
            ask_check_rx: None,
            ask_problem: None,
            find_dismissed: vec![],
            slow: (None, vec![]),
            told: Instant::now(),
            idle: Instant::now(),
            notice: None,
            measuring: Default::default(),
            run: None,
            job: None,
            saving: None,
            held: Default::default(),
            searchable: None,
            searchable_plan: None,
            media: None,
            media_plan: None,
            long_files_plan: None,
            ebook: None,
            ebook_plan: None,
            #[cfg(feature = "plugins")]
            plugins_changed: false,
            #[cfg(feature = "plugins")]
            plugin_rx: None,
            #[cfg(feature = "plugins")]
            plugin_opening: None,
            work: None,
            open_after: None,
            remote: None,
            transcribe_plan: None,
            export: None,
            export_plan: None,
            viruses: None,
            viruses_plan: None,
            undo: Default::default(),
            list_tx,
            list_rx,
            #[cfg(test)]
            list_wait: tests::LIST_WAIT.get(),
            #[cfg(not(test))]
            list_wait: Duration::from_millis(150),
            #[cfg(test)]
            list_hold: tests::LIST_HOLD.with_borrow(Clone::clone),
            last_click: None,
            props_rx: None,
            storage_rx: None,
            watch: Default::default(),
            watch_for: Default::default(),
            place_tx,
            place_rx,
            enter_tx,
            enter_rx,
            #[cfg(test)]
            place_hold: None,
            later: None,
            space_back: None,
            waiting: Vec::new(),
            folders_said: false,
            folders_lead: None,
            quit: false,
            pick: None,
            picked: None,
            input_note: None,
            cfg,
        };
        let mut app = app;
        app.load(0, left_file);
        if app.panels[1].dir == app.panels[0].dir && right_file.is_none() {
            // One listing for both: a listing still under way fills both panels when it comes.
            app.panels[1].entries = app.panels[0].entries.clone();
            app.panels[1].error = app.panels[0].error.clone();
            app.panels[1].fill(right_file);
        } else {
            app.load(1, right_file);
        }
        app.refresh_git(&[0, 1]);
        app.measure(0);
        app.measure(1);
        Ok(app)
    }

    pub fn panel(&self) -> &Panel {
        &self.panels[self.active]
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panels[self.active]
    }

    /// The key shown for `a`: one the terminal delivers (Settings' F12, not Ctrl+,).
    pub fn key_label(&self, a: Action) -> &str {
        self.cfg.tty_key(a).unwrap_or("")
    }

    /// The action's name in F1 and F9: Undo says what it would undo.
    pub fn action_label(&self, a: Action) -> String {
        match (a == Action::Undo).then(|| self.undo.next()).flatten() {
            Some(what) => t!("undo.menu", "what" => what),
            None => a.label(),
        }
    }

    /// What `dir`'s title says that git or the disk must be asked (`ui::Place::read`), read on
    /// a thread: the title goes without it until it comes (`tick`).
    pub(crate) fn read_place(&self, dir: PathBuf) {
        let tx = self.place_tx.clone();
        #[cfg(test)]
        let hold = self.place_hold.clone();
        std::thread::spawn(move || {
            #[cfg(test)]
            drop(hold.as_ref().map(|h| h.read()));
            let place = ui::Place::read(&dir);
            let _ = tx.send((dir, place));
        });
    }

    /// `work` on a thread, the status line saying `what` is worked on meanwhile; what comes of
    /// it is taken up by `poll_later`. One at a time: another is refused, the status line
    /// saying what it waits for.
    fn later(&mut self, what: String, work: impl FnOnce() -> Later + Send + 'static) {
        if let Some((busy, _)) = &self.later {
            return self.status = Some(t!("undo.waits", "what" => busy));
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(work()));
        self.status = Some(t!("status.busy", "what" => what));
        self.later = Some((what, rx));
    }

    /// What came of `later`'s work, once it has and no dialog is open: what it shows never
    /// takes the place of one (the editor and its unsaved text above all).
    fn poll_later(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        let Some(done) = self.later.as_ref().and_then(|(_, rx)| match rx.try_recv() {
            Ok(done) => Some(Some(done)),
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
            Err(mpsc::TryRecvError::Empty) => None,
        }) else {
            return;
        };
        let Some((what, _)) = self.later.take() else { return };
        if self.status.as_deref() == Some(t!("status.busy", "what" => &what).as_str()) {
            self.status = None;
        }
        match done {
            Some(Later::Said(title, r)) => self.git_said(title, r),
            Some(Later::Diff(Ok(Some(diff)))) => self.view_or_edit(Action::View, &diff),
            Some(Later::Diff(Ok(None))) => self.status = Some(t!("zfs.same")),
            Some(Later::Diff(Err(err))) => self.status = Some(err.to_string()),
            Some(Later::Package(side, file, _, true)) => self.cd(side, coxswain_core::bsd::path(&file)),
            Some(Later::Package(_, _, name, false)) => self.status = Some(t!("pkg.none", "name" => name)),
            None => {}
        }
    }

    /// git status, and the last commit of each entry, of the panels `sides`, run on a thread; results arrive
    /// through `git_rx`.
    fn refresh_git(&self, sides: &[usize]) {
        let dirs: HashSet<PathBuf> = sides.iter().map(|&s| self.panels[s].dir.clone()).collect();
        let last = self.cfg.git.last_commit;
        for dir in dirs {
            // One read per folder at a time: a build that keeps writing asks again once,
            // when the read under way ends, instead of starting a pile of them.
            if let Some(again) = self.git_busy.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&dir) {
                *again = true;
            } else {
                self.git_busy.lock().unwrap_or_else(|e| e.into_inner()).insert(dir.clone(), false);
                let (tx, busy, d) = (self.git_tx.clone(), self.git_busy.clone(), dir.clone());
                std::thread::spawn(move || {
                    let dir = d;
                    loop {
                        let st = git::Status::read(&dir);
                        let repo = st.is_some() || history::is_history(&dir);
                        if tx.send((dir.clone(), Git::Status(st.map(Box::new)))).is_ok() && last && repo {
                            let _ = tx.send((dir.clone(), Git::Last(history::last_changes(&dir))));
                        }
                        let mut busy = busy.lock().unwrap_or_else(|e| e.into_inner());
                        if !busy.get(&dir).copied().unwrap_or(false) {
                            busy.remove(&dir);
                            return;
                        }
                        busy.insert(dir.clone(), false);
                    }
                });
            }
            // `zfs get` and `pkg which` on a thread of their own, so git does not wait for them.
            let tx = self.git_tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send((dir.clone(), Git::Zfs(coxswain_core::zfs::facts(&dir).map(Box::new))));
                if let Some(file) = coxswain_core::bsd::split(&dir) {
                    let _ = tx.send((dir.clone(), Git::Package(coxswain_core::bsd::package_of(&file))));
                }
            });
        }
    }

    /// These were added, removed or written: the folders they are in are measured again.
    fn changed(&mut self, paths: &[PathBuf]) {
        let stale = self.forget(paths);
        // A panel showing a folder the change is in, not the folder it is in itself.
        for side in (0..2).filter(|&s| stale[s]) {
            self.measure(side);
        }
    }

    /// The sizes of the folders these are in, forgotten: by each panel that dropped one.
    fn forget(&mut self, paths: &[PathBuf]) -> [bool; 2] {
        let mut stale = [false; 2];
        for p in paths {
            self.sizer.forget(p);
            for (side, panel) in self.panels.iter_mut().enumerate() {
                let had = panel.sizes.len();
                panel.sizes.retain(|folder, _| !p.starts_with(folder));
                stale[side] |= panel.sizes.len() < had;
            }
            // The tabs not shown too: measured again as they are shown.
            for hidden in self.tabs.iter_mut().flat_map(|t| t.tabs.iter_mut().flatten()) {
                hidden.sizes.retain(|folder, _| !p.starts_with(folder));
            }
        }
        stale
    }

    /// Measure the folders in a panel on a thread, the first ones first; results arrive
    /// through `sizes_rx`. The run before it in that panel stops.
    fn measure(&mut self, side: usize) {
        use std::sync::atomic::{AtomicBool, Ordering};
        // A history's folders are not on disk; a list of snapshots has their sizes, and a
        // package's files are files.
        if !self.cfg.folder_sizes || virtual_list(&self.panels[side].dir) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        std::mem::replace(&mut self.measuring[side], stop.clone()).store(true, Ordering::Relaxed);
        let p = &self.panels[side];
        let (dir, tx, sizer) = (p.dir.clone(), self.sizes_tx.clone(), self.sizer.clone());
        let folders: Vec<PathBuf> = p.entries.iter().filter(|e| e.is_dir && !e.is_parent()).map(|e| e.path_in(&p.dir).into_owned()).filter(|f| !p.sizes.contains_key(f)).collect();
        // The folder above, only when its size is already known: never walked from here.
        let up = p.entries.iter().find(|e| e.is_parent()).map(|e| e.path_in(&p.dir).into_owned()).filter(|u| !p.sizes.contains_key(u));
        std::thread::spawn(move || {
            if let Some(up) = up
                && let Some((bytes, _)) = sizer.known_only(&up)
                && tx.send((dir.clone(), up, bytes)).is_err()
            {
                return;
            }
            for f in folders {
                let Some((bytes, _)) = sizer.measure(&f, &stop) else { continue };
                if stop.load(Ordering::Relaxed) || tx.send((dir.clone(), f, bytes)).is_err() {
                    return;
                }
            }
        });
    }

    fn reload(&mut self) {
        self.load(0, None);
        self.load(1, None);
        self.refresh_git(&[0, 1]);
        self.measure(0);
        self.measure(1);
    }

    fn cd(&mut self, side: usize, dir: PathBuf) {
        if dir != self.panels[side].dir {
            let from = self.panels[side].dir.clone();
            self.panels[side].history.went(&from);
        }
        self.go(side, dir);
    }

    /// `cd` without a step in the tab's history: Back and Forward themselves.
    fn go(&mut self, side: usize, dir: PathBuf) {
        let came = self.panels[side].enter(dir.clone());
        self.load(side, came);
        self.refresh_git(&[side]);
        self.measure(side);
        // A locked archive, looked into: its password, kept for this run, then again.
        if self.panels[side].error.as_deref().is_some_and(|e| e.contains(coxswain_core::archive::LOCKED)) {
            self.input(&t!("archive.locked_title"), t!("archive.locked_label"), String::new(), Prompt::Unlock(side, dir));
        }
    }

    /// List a panel's folder again, the cursor on `select` (or where it is). A history's
    /// commits come from git, which can take seconds on a big repository: on a thread, the
    /// status line saying so meanwhile.
    fn load(&mut self, side: usize, select: Option<PathBuf>) {
        self.hint_stale = true;
        let h = self.show_hidden;
        let p = &mut self.panels[side];
        // The bin's title says what it holds: worked out again with the listing.
        if coxswain_core::bin::is_bin(&p.dir) {
            p.place = None;
        }
        let keep = select.or_else(|| p.current_path());
        let (dir, tx) = (p.dir.clone(), self.list_tx.clone());
        // The keys wait no longer than `list_wait` for a folder on disk: one of a million files
        // is said to be read meanwhile, and measured once it is listed.
        let virtual_dir = virtual_list(&dir);
        let d = dir.clone();
        let k = keep.clone();
        #[cfg(test)]
        let hold = self.list_hold.clone();
        std::thread::spawn(move || {
            #[cfg(test)]
            drop(hold.as_ref().map(|h| h.read()));
            let r = bfs::list_lean(&d, h).map(|(v, _)| v);
            let _ = tx.send((d, k, r));
        });
        if !virtual_dir {
            let until = Instant::now() + self.list_wait;
            while let Ok((d, k, r)) = self.list_rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                if d != dir {
                    self.listed(d, k, r);
                } else if r.is_err() {
                    // Walking up keeps the reason, as a locked archive's password asks by it.
                    let p = &mut self.panels[side];
                    p.load(h);
                    if let Some(n) = keep {
                        p.select(&n);
                    }
                    // Whole on the status line, as a listing from the thread says it: the
                    // panel's info line cuts it to the panel's width.
                    self.status = p.error.clone();
                    return;
                } else {
                    return self.listed(d, k, r);
                }
            }
        }
        // Meanwhile `..` leads out of a folder entered.
        let p = &mut self.panels[side];
        if !virtual_dir
            && p.entries.is_empty()
            && let Some(up) = dir.parent()
        {
            p.entries.push(Entry { name: "..".into(), path: up.to_path_buf(), is_dir: true, ..Entry::default() });
        }
        self.status = Some(t!("status.busy", "what" => Self::describe(std::slice::from_ref(&dir))));
    }

    /// A listing from the thread, for the panels still showing its folder. One that failed
    /// walks up, as `Panel::load` does, and the status line says why.
    fn listed(&mut self, dir: PathBuf, keep: Option<PathBuf>, mut r: std::io::Result<Vec<Entry>>) {
        self.hint_stale = true;
        // The last panel showing the folder takes the listing itself: a copy of a folder of
        // millions is as large again.
        let last = (0..2).rev().find(|&s| self.panels[s].dir == dir);
        let busy = t!("status.busy", "what" => Self::describe(std::slice::from_ref(&dir)));
        if self.status.as_deref() == Some(busy.as_str()) {
            self.status = None;
        }
        for side in 0..2 {
            let p = &mut self.panels[side];
            if p.dir != dir {
                continue;
            }
            match &mut r {
                Ok(v) => {
                    let v = if Some(side) == last { std::mem::take(v) } else { v.clone() };
                    (p.entries, p.link) = (v, None);
                    p.error = None;
                    p.fill(keep.clone());
                    // A store's folder too large to list whole: the status line says where it stops.
                    if let Some(cut) = coxswain_core::storage::cut(&dir) {
                        self.status = Some(cut);
                    }
                    // Listed after its key had gone on: its folders measured now.
                    if !virtual_list(&dir) && self.panels[side].sizes.is_empty() {
                        self.measure(side);
                    }
                }
                Err(e) => {
                    p.error = Some(e.to_string());
                    let why = p.error.clone();
                    if let Some(up) = p.dir.parent() {
                        // A row names its file by the panel's folder: old rows must not meet the new one.
                        p.entries.clear();
                        p.dir = up.to_path_buf();
                        self.load(side, None);
                    }
                    // After the walk up: a parent read on a thread too says it is busy, and
                    // its listing clears only that.
                    self.status = why;
                }
            }
        }
    }

    /// The panel shown on `side` put in its place among the side's tabs, for a change to them;
    /// `unpark` shows the tab that is current after it.
    fn park(&mut self, side: usize) {
        let shown = std::mem::replace(&mut self.panels[side], Panel::blank(PathBuf::new()));
        let strip = &mut self.tabs[side];
        strip.tabs[strip.active] = Some(shown);
    }

    fn unpark(&mut self, side: usize) {
        let strip = &mut self.tabs[side];
        self.panels[side] = strip.tabs[strip.active].take().expect("every tab not shown is kept");
    }

    /// Another tab shown on `side`: listed again (the cursor where it was in it), its git and
    /// sizes read afresh (what changed while it was hidden is not in its own), and, when `save`,
    /// the tabs saved: a change to which tabs there are or their order. Only showing another
    /// writes nothing until the app quits, so stepping through tabs never waits for state.json.
    fn tab_shown(&mut self, side: usize, select: Option<PathBuf>, save: bool) {
        self.panels[side].sizes.clear();
        self.load(side, select);
        self.refresh_git(&[side]);
        self.measure(side);
        if save {
            self.save_tabs();
        }
    }

    /// New, close, next, previous, move: on the active panel's tabs (`panel_tabs::Strip`).
    fn tab_action(&mut self, a: Action) {
        let side = self.active;
        let many = self.tabs[side].len() > 1;
        if !many && matches!(a, Action::CloseTab | Action::MoveTabOther) {
            return self.status = Some(t!("tabs.last"));
        }
        if matches!(a, Action::MoveTabLeft | Action::MoveTabRight) {
            self.park(side);
            let moved = self.tabs[side].shift(if a == Action::MoveTabLeft { -1 } else { 1 });
            self.unpark(side);
            if moved {
                self.save_tabs();
            }
            return;
        }
        // Compare folders compares the panels shown: another tab ends it.
        if !matches!(a, Action::NextTab | Action::PrevTab) || many {
            self.stop_comparing();
        }
        match a {
            Action::NewTab => {
                let (dir, name) = (self.panels[side].dir.clone(), self.panels[side].current_path());
                self.park(side);
                self.tabs[side].open(Some(Panel::blank(dir)));
                self.unpark(side);
                self.tab_shown(side, name, true);
            }
            Action::CloseTab => {
                self.park(side);
                let active = self.tabs[side].active;
                drop(self.tabs[side].close(active));
                self.unpark(side);
                self.tab_shown(side, None, true);
            }
            Action::NextTab | Action::PrevTab => {
                self.park(side);
                let moved = self.tabs[side].step(if a == Action::NextTab { 1 } else { -1 });
                self.unpark(side);
                if moved {
                    self.tab_shown(side, None, false);
                }
            }
            Action::MoveTabOther => {
                let other = side ^ 1;
                self.park(side);
                let tab = self.tabs[side].take_active().flatten();
                self.unpark(side);
                self.tab_shown(side, None, false);
                if let Some(tab) = tab {
                    self.park(other);
                    self.tabs[other].open(Some(tab));
                    self.unpark(other);
                    self.active = other;
                    self.tab_shown(other, None, true);
                }
            }
            _ => {}
        }
    }

    /// Tab `i` of `side` shown, as a click on the tab line does.
    fn show_tab(&mut self, side: usize, i: usize) {
        self.active = side;
        if i == self.tabs[side].active || i >= self.tabs[side].len() {
            return;
        }
        self.stop_comparing();
        self.park(side);
        self.tabs[side].select(i);
        self.unpark(side);
        self.tab_shown(side, None, false);
    }

    /// Compare folders ended, when it runs: the panels it compares are no longer both shown.
    fn stop_comparing(&mut self) {
        if self.panels[0].cmp.is_some() {
            self.folders_run(FoldersRun::Stop);
        }
    }

    /// The folders of `side`'s tabs, in their order, and which one is shown.
    pub fn tab_dirs(&self, side: usize) -> (Vec<&Path>, usize) {
        let strip = &self.tabs[side];
        let dirs = strip.tabs.iter().enumerate().map(|(i, t)| if i == strip.active { self.panels[side].dir.as_path() } else { t.as_ref().map_or(Path::new(""), |p| p.dir.as_path()) }).collect();
        (dirs, strip.active)
    }

    /// The tabs in `state.json` (`panel_tabs::Saved`), for the next start; only while a side
    /// has more than one, and never by a picker. A window that never had a second tab leaves
    /// what is there: the tabs of another window.
    fn save_tabs(&mut self) {
        use coxswain_core::panel_tabs::{Saved, SavedSide, SavedTab};
        if self.pick.is_some() {
            return;
        }
        let side = |s: usize| {
            let strip = &self.tabs[s];
            let tabs = strip.tabs.iter().enumerate().map(|(i, t)| {
                let p = if i == strip.active { &self.panels[s] } else { t.as_ref().expect("every tab not shown is kept") };
                SavedTab { dir: p.dir.clone(), sort: p.sort, reverse: p.reverse }
            });
            SavedSide { tabs: tabs.collect(), active: strip.active }
        };
        let kept = Saved::of([side(0), side(1)]);
        self.tabs_ours |= kept.is_some();
        if !self.tabs_ours {
            return;
        }
        let _ = coxswain_core::state::AppState::edit_if(|st| {
            let changed = st.terminal_tabs != kept;
            st.terminal_tabs = kept;
            ((), changed)
        });
    }

    /// The tabs kept from the last run, around the folders this one starts in
    /// (`panel_tabs::Saved::side`): those not shown are listed once they are.
    fn restore_tabs(&mut self) {
        let Some(saved) = coxswain_core::state::AppState::load().terminal_tabs else { return };
        for side in 0..2 {
            let kept = saved.side(side, &self.panels[side].dir);
            if kept.tabs.len() < 2 {
                continue;
            }
            let Some(shown) = kept.tabs.get(kept.active) else { continue };
            let p = &mut self.panels[side];
            if (p.sort, p.reverse) != (shown.sort, shown.reverse) {
                (p.sort, p.reverse) = (shown.sort, shown.reverse);
                p.resort();
            }
            let tabs = kept.tabs.iter().enumerate().map(|(i, t)| {
                (i != kept.active).then(|| {
                    let mut p = Panel::blank(t.dir.clone());
                    (p.sort, p.reverse) = (t.sort, t.reverse);
                    p
                })
            });
            self.tabs_ours = true;
            self.tabs[side] = coxswain_core::panel_tabs::Strip { tabs: tabs.collect(), active: kept.active };
        }
    }

    fn input(&mut self, title: &str, label: String, value: String, prompt: Prompt) {
        self.status = None;
        self.input_note = None;
        self.dialog = Some(Dialog::Input { title: title.into(), label, value, prompt });
    }

    fn describe(paths: &[PathBuf]) -> String {
        match paths {
            [one] => format!("\"{}\"", ui::printable(&one.file_name().unwrap_or_default().to_string_lossy())),
            _ => tn!("items", paths.len()),
        }
    }

    // ------------------------------------------------------------ input

    fn on_key(&mut self, ev: KeyEvent) {
        self.idle = Instant::now();
        if matches!(self.dialog, Some(Dialog::Keys { .. })) {
            return self.key_seen(ev);
        }
        // A key held down does not answer a question it opened.
        #[cfg(feature = "plugins")]
        if ev.kind == KeyEventKind::Repeat && matches!(&self.dialog, Some(Dialog::Settings(s)) if settings_plugins::confirming(s)) {
            return;
        }
        if let Some(key) = to_key(ev) {
            self.key_typed(key);
        }
    }

    /// Show keys as they arrive: `ev` as crossterm reports it, the key Coxswain reads in it and
    /// the action that key runs; nothing runs. Esc twice closes.
    fn key_seen(&mut self, ev: KeyEvent) {
        let key = to_key(ev);
        let mods: String = ev.modifiers.iter_names().map(|(n, _)| format!(" {n}")).collect();
        let read = match key {
            Some(k) => format!("{} → {}", config::written(&k.to_string()), self.keymap.get(&k).map_or_else(|| t!("keytest.unbound"), |&a| self.action_label(a))),
            None => t!("keytest.unread"),
        };
        let line = format!("{:?}{mods} {:?} → {read}", ev.code, ev.kind);
        let plain_esc = key.is_some_and(|k| k == Key::new(KeyCode::Esc, false, false, false));
        let Some(Dialog::Keys { lines, esc }) = &mut self.dialog else { return };
        if plain_esc && *esc {
            self.dialog = None;
            return;
        }
        *esc = plain_esc;
        lines.push(line);
        // As many as the dialog shows.
        if lines.len() > 12 {
            lines.remove(0);
        }
    }

    fn key_typed(&mut self, key: Key) {
        if self.holding() { self.hold(key) } else { self.key_now(key) }
    }

    fn key_now(&mut self, key: Key) {
        self.hint_stale = true;
        self.status = None;
        if self.dialog.is_some() {
            return self.dialog_key(key);
        }
        let plain_char = typed(&key);
        // Quick search: Alt+letter starts it; further letters extend it.
        if let Some(q) = &mut self.quick {
            match (key.code, plain_char) {
                (_, Some(c)) => {
                    q.push(c);
                    return self.quick_jump();
                }
                (KeyCode::Char(c), None) if key.alt && !key.ctrl => {
                    q.push(c);
                    return self.quick_jump();
                }
                (KeyCode::Backspace, _) => {
                    q.pop();
                    return;
                }
                (KeyCode::Esc | KeyCode::Enter, _) => {
                    self.quick = None;
                    if key.code == KeyCode::Esc {
                        return;
                    }
                }
                _ => self.quick = None,
            }
        }
        let action = self.keymap.get(&key).copied();
        // Pick mode with a filter: Alt+E is Show all (`pick::SHOW_ALL_KEY`; it would start a
        // quick search otherwise).
        if let Some(r) = self.pick.as_mut().filter(|r| !r.filter.is_empty() && key.alt && !key.ctrl && matches!(key.code, KeyCode::Char('e' | 'E')) && action.is_none()) {
            r.show_all = !r.show_all;
            return self.status = Some(t!(if r.show_all { "pick.showing_all" } else { "pick.showing_filtered" }));
        }
        if let (KeyCode::Char(c), true, false, None) = (key.code, key.alt, key.ctrl, action) {
            self.quick = Some(c.to_string());
            return self.quick_jump();
        }
        // Esc on an empty command line that was opened on its key closes it.
        if self.cmd_open && key.code == KeyCode::Esc && self.cmdline.is_empty() {
            return self.cmd_open = false;
        }
        if let Some(what) = (self.cmd_open || !self.cmdline.is_empty()).then(|| line_key(key, plain_char)).flatten() {
            return match what {
                LineKey::Run => {
                    self.cmd_open = false;
                    self.run_cmdline()
                }
                LineKey::Erase => drop(self.cmdline.pop()),
                LineKey::EraseWord => {
                    let kept = self.cmdline.trim_end().rfind(char::is_whitespace).map_or(0, |i| i + 1);
                    self.cmdline.truncate(kept);
                }
                LineKey::Clear => self.cmdline.clear(),
                LineKey::Type(c) => self.cmdline.push(c),
                LineKey::Keep => {}
            };
        }
        // Esc on the progress line: the file operation under way stops (`undo::run`).
        if key.code == KeyCode::Esc
            && !(key.ctrl || key.alt || key.shift)
            && let Some(stop) = self.job.as_ref().and_then(|j| j.stop.clone())
        {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            return self.status = self.job.as_ref().map(Job::shown);
        }
        // Esc while a fetch or pull contacts the remote: its tool is ended.
        if key.code == KeyCode::Esc
            && !(key.ctrl || key.alt || key.shift)
            && let Some(r) = &self.remote
        {
            r.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            return self.status = Some(t!("media.stopping"));
        }
        if self.pick.is_some() && self.pick_key(&key) {
            return;
        }
        match (action, plain_char) {
            (Some(a), _) => {
                self.cmd_open &= a == Action::CommandLine;
                coxswain_core::menu::ran(a, false, false, &self.cfg);
                self.act(a)
            }
            // Typing jumps to a name: the first letter starts a quick search.
            (None, Some(c)) if self.cfg.type_to_jump(false) => {
                self.quick = Some(c.to_string());
                self.quick_jump()
            }
            (None, Some(c)) => self.cmdline.push(c),
            _ => {}
        }
    }

    /// Pick mode: Enter chooses (or opens a folder), Esc cancels, Ctrl+PageDown opens the folder
    /// under the cursor. True when the key was one of them.
    fn pick_key(&mut self, key: &Key) -> bool {
        if self.pick.is_none() || self.cmd_open || !self.cmdline.is_empty() || key.alt || key.shift {
            return false;
        }
        if key.code == KeyCode::Esc && !key.ctrl {
            self.quit = true;
            return true;
        }
        let Some(e) = self.panel().current() else { return false };
        use coxswain_core::enter::{self, Enter, Place};
        let place = if coxswain_core::archive::split(&self.panel().dir).is_some() { Place::Archive } else { Place::Disk };
        let goes_in = e.is_parent() || matches!(enter::enter(&e.path, e.is_dir, place), Enter::Folder | Enter::Archive | Enter::DiskImage | Enter::Image | Enter::Mailbox);
        match (key.code, key.ctrl) {
            (KeyCode::PageDown, true) if goes_in => self.open(),
            (KeyCode::Enter, false) if self.pick.as_ref().is_some_and(|r| r.save.is_some()) => self.pick_save_name(),
            (KeyCode::Enter, false) => self.pick_choose(true),
            _ => return false,
        }
        true
    }

    /// Pick mode: what Enter or a double-click does on the entry under the cursor.
    fn pick_choose(&mut self, use_marks: bool) {
        let Some(req) = self.pick.clone() else { return };
        let Some(e) = self.panel().current() else { return };
        use coxswain_core::enter::{self, Enter, Place};
        let place = if coxswain_core::archive::split(&self.panel().dir).is_some() { Place::Archive } else { Place::Disk };
        let goes_in = e.is_parent() || matches!(enter::enter(&e.path, e.is_dir, place), Enter::Folder | Enter::Archive | Enter::DiskImage | Enter::Image | Enter::Mailbox);
        // A double-click means the row clicked, not the marks.
        let marked: Vec<(PathBuf, bool)> = if use_marks { self.panel().marked_entries().into_iter().map(|e| (e.path, e.is_dir)).collect() } else { Vec::new() };
        if e.is_parent() && marked.is_empty() {
            return self.open();
        }
        // Saving: a double-click opens a folder, and on a file asks for the name, that one's.
        if req.save.is_some() {
            return if goes_in { self.open() } else { self.pick_save_name() };
        }
        let cursor = (!e.is_parent()).then(|| (e.path.clone(), e.is_dir));
        match req.judge(&marked, cursor, goes_in) {
            coxswain_core::pick::Verdict::Enter => self.open(),
            coxswain_core::pick::Verdict::Refuse(why) => self.status = Some(t!(why)),
            coxswain_core::pick::Verdict::Choose(paths) => match paths.iter().map(|p| coxswain_core::pick::on_disk(p)).collect() {
                Ok(paths) => {
                    self.picked = Some(paths);
                    self.quit = true;
                }
                Err(err) => self.status = Some(err.to_string()),
            },
        }
    }

    /// Pick mode with `--save`: the name to save under, in the folder shown; the file under the
    /// cursor's name to start from, or the one the program gave.
    fn pick_save_name(&mut self) {
        let Some(req) = &self.pick else { return };
        // (Not from a name that is no text: the one it is shown as is another file's.)
        let on_file = self.panel().current().filter(|e| !e.is_dir && !e.is_parent()).filter(|e| e.path.file_name().is_none_or(|n| n.to_str().is_some())).map(|e| e.name);
        let name = on_file.or_else(|| req.save.clone()).unwrap_or_default();
        let folder = self.panel().dir.to_string_lossy().into_owned();
        self.input(&t!("pick.save_title"), t!("pick.save_label", "folder" => folder), name, Prompt::SaveAs);
    }

    /// Pick mode with `--save`: `name` in the folder shown is chosen, after asking whether an
    /// existing file may be replaced (`replace`: that was said yes to).
    fn pick_save(&mut self, dir: &Path, name: &str, replace: bool) {
        let Some(req) = &self.pick else { return };
        match req.save_to(dir, name, replace) {
            coxswain_core::pick::Save::Choose(path) => {
                self.picked = Some(vec![path]);
                self.quit = true;
            }
            coxswain_core::pick::Save::Ask(path) => {
                let text = t!("pick.overwrite_text", "name" => ui::printable(&path.file_name().unwrap_or_default().to_string_lossy()));
                self.dialog = Some(Dialog::Overwrite { title: t!("pick.overwrite_title"), text, path });
            }
            coxswain_core::pick::Save::Refuse(why) => self.status = Some(t!(why)),
        }
    }

    fn quick_jump(&mut self) {
        let q = self.quick.clone().unwrap_or_default();
        let p = self.panel_mut();
        if let Some(i) = coxswain_core::fs::quick_match(&p.entries, &q) {
            p.cursor = i;
        }
    }

    fn act(&mut self, a: Action) {
        // A picker only chooses: nothing that changes files, runs a command or writes settings.
        if self.pick.is_some() && coxswain_core::pick::changes_files(a) {
            return self.status = Some(t!("pick.refused"));
        }
        // Inside a disk image (a CHM, a CBR) nothing changes: said before any question is asked.
        if matches!(a, Action::Move | Action::Rename | Action::Delete | Action::DeleteForever | Action::NewFolder)
            && coxswain_core::archive::split(&self.panel().dir).is_some_and(|(i, _)| coxswain_core::archive::read_only(&i))
        {
            return self.status = Some(t!("disk_image.read_only"));
        }
        if matches!(a, Action::Move | Action::Rename | Action::Delete | Action::DeleteForever | Action::NewFolder) && coxswain_core::archive::nested_dir(&self.panel().dir) {
            return self.status = Some(t!("archive.nested_read_only"));
        }
        match a {
            // A second Quit while a job runs leaves anyway: a dead network mount must not
            // hold the app. The job's thread ends with the process, its file half done.
            Action::Quit if self.quit && (self.job.is_some() || self.searchable.is_some() || self.media.is_some() || self.ebook.is_some() || self.work.is_some() || self.export.is_some() || self.viruses.is_some() || self.remote.is_some()) => {
                (self.job, self.searchable, self.media, self.ebook, self.work, self.export, self.viruses, self.remote) = (None, None, None, None, None, None, None, None)
            }
            Action::Quit => {
                self.quit = true;
                // Make PDF searchable, a conversion, calibre and an export are stopped, and waited
                // for: the container is killed, the scratch folder removed, and nothing half made
                // is left beside the file.
                for r in [&self.searchable, &self.media, &self.ebook, &self.export].into_iter().flatten() {
                    r.halt();
                }
                // Checksums, a split or a join: stopped, and waited for, so a split's parts and a
                // join's file are not left half made.
                if let Some(w) = &self.work {
                    w.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                // And a file operation, between files: none is left half copied.
                if let Some(s) = self.job.as_ref().and_then(|j| j.stop.as_ref()) {
                    s.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                // So is a virus scan: its container is killed.
                if let Some(x) = &self.viruses {
                    x.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                // And a fetch or pull: its tool is ended.
                if let Some(x) = &self.remote {
                    x.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if self.job.is_some() || self.searchable.is_some() || self.media.is_some() || self.ebook.is_some() || self.work.is_some() || self.export.is_some() || self.viruses.is_some() || self.remote.is_some() {
                    self.status = Some(t!("status.quit_job", "key" => self.key_label(Action::Quit)));
                }
            }
            Action::Up => self.panel_mut().move_cursor(-1),
            Action::Down => self.panel_mut().move_cursor(1),
            Action::PageUp => {
                let n = self.panel().page as isize - 1;
                self.panel_mut().move_cursor(-n.max(1))
            }
            Action::PageDown => {
                let n = self.panel().page as isize - 1;
                self.panel_mut().move_cursor(n.max(1))
            }
            Action::Home => self.panel_mut().cursor = 0,
            Action::End => self.panel_mut().move_cursor(isize::MAX / 2),
            Action::SwitchPanel => self.active ^= 1,
            Action::Open if self.pick.is_some() => self.pick_choose(true),
            Action::Open => self.open(),
            // Where `..` leads: out of a history's commits, back to the folder on disk.
            Action::Parent => {
                let up = self.panel().entries.first().filter(|e| e.is_parent()).map(|e| e.path_in(&self.panel().dir).into_owned());
                if let Some(p) = up.or_else(|| self.panel().dir.parent().map(Path::to_path_buf)) {
                    self.cd(self.active, p);
                }
            }
            Action::History => self.history(history::Scope::Branch),
            Action::HistoryAll => self.history(history::Scope::All),
            Action::HistoryUpstream => self.history(history::Scope::Upstream),
            Action::Snapshots => self.snapshots(),
            Action::Bin => self.open_bin(self.active),
            Action::CloudStorage => self.open_storage(self.active),
            Action::BinRestore => self.ask_bin(coxswain_core::bin::Op::Restore),
            Action::BinDelete => self.ask_bin(coxswain_core::bin::Op::Delete),
            Action::BinEmpty => self.ask_bin(coxswain_core::bin::Op::Empty),
            Action::Package => self.package(),
            Action::Flags => self.flags(),
            Action::Properties => self.properties(),
            Action::Branches => self.git_view(history::View::Branches),
            Action::Worktrees => self.git_view(history::View::Worktrees),
            Action::SwitchBranch => self.switch_branch(),
            Action::NewBranch => self.new_branch(),
            Action::Fetch => self.remote_start(Action::Fetch),
            Action::Pull => self.remote_start(Action::Pull),
            Action::GitTool => self.git_tool(),
            Action::GitConfig => self.git_config(),
            // A file in the viewer with who changed each line; a function's history is asked there.
            Action::Blame | Action::LineHistory => match self.panel().current().filter(|e| !e.is_dir && !e.is_parent()).map(|e| e.path.clone()) {
                Some(file) if a == Action::Blame => {
                    self.view_in(&file, None);
                    if let Some(Dialog::View { v, .. }) = &mut self.dialog {
                        v.blame();
                    }
                }
                _ => self.status = Some(t!("blame.history_where", "view" => self.key_label(Action::View), "edit" => self.key_label(Action::EditHere), "key" => self.key_label(Action::LineHistory))),
            },
            Action::Replace => self.replace(None),
            Action::Attrs => self.attrs(),
            Action::SearchablePdf => self.searchable_pdf(),
            Action::ConvertMedia => self.media_menu(coxswain_core::media::Program::Ffmpeg),
            Action::EditPictures => self.media_menu(coxswain_core::media::Program::Magick),
            Action::ConvertGeodata => self.media_menu(coxswain_core::media::Program::Gdal),
            Action::ExportModel => self.media_menu(coxswain_core::media::Program::Openscad),
            Action::ConvertEbook => self.ebook_menu(),
            Action::ExportKicad => self.media_menu(coxswain_core::media::Program::Kicad),
            Action::MakeChecksums => self.sums_menu(),
            Action::SplitFile => self.split_menu(),
            Action::JoinParts => match self.panel().current().filter(|e| !e.is_dir && coxswain_core::split::joins_into(&e.path).is_some()) {
                Some(e) => self.join_menu(e.path.clone()),
                None => self.status = Some(t!("split.not_first")),
            },
            Action::VerifyChecksums => match self.panel().current().filter(|e| !e.is_dir && coxswain_core::checksum::is_list(&e.path)) {
                Some(e) => self.sums_verify(e.path.clone()),
                None => self.status = Some(t!("sums.no_list")),
            },
            Action::Transcribe => self.transcribe(),
            Action::PauseReading => self.pause_menu(None),
            Action::AdocPdf => self.export_menu(true),
            Action::DrawioExport => self.export_menu(false),
            // A terminal has no web engine to run a page in: said plainly (#1565).
            Action::PageScripts => self.status = Some(t!("page_scripts.terminal")),
            Action::ScanViruses => self.scan_viruses(),
            Action::PreviewWith => self.preview_with(),
            Action::FollowLog => {
                if let Some(file) = self.panel().current().filter(|e| !e.is_dir).map(|e| e.path.clone()) {
                    self.view_in(&file, None);
                    if let Some(Dialog::View { v, back }) = self.dialog.take() {
                        self.dialog = Some(Dialog::View { v: Box::new(v.following()), back });
                    }
                }
            }
            Action::LongFiles => self.long_files(),
            Action::Chess => {
                if let Some(m) = coxswain_core::modules::off_for("chess") {
                    return self.status = Some(coxswain_core::modules::off_text(m, self.key_label(Action::Settings)));
                }
                if let Some(e) = self.panel().current().filter(|e| !e.is_dir && coxswain_core::chess::sniff(&e.path).is_some()).map(|e| e.path.clone()) {
                    self.chess(&e, None);
                } else {
                    self.status = Some(t!("chess.not_chess"));
                }
            }
            Action::SpaceView => self.space_view(),
            Action::CompareFiles => self.compare_files(),
            Action::CompareFolders => self.compare_folders(),
            Action::Mark => {
                let p = self.panel_mut();
                p.toggle_mark(p.cursor);
                p.move_cursor(1);
            }
            Action::MarkGroup | Action::UnmarkGroup => {
                let sel = a == Action::MarkGroup;
                let title = if sel { t!("app.mark_files") } else { t!("app.unmark_files") };
                self.input(&title, t!("tui.files_matching"), "*".into(), Prompt::Mark(sel));
            }
            // As in a file explorer: everything in the folder, files and folders, but `..`.
            Action::MarkAll => self.panel_mut().mark_all(),
            Action::InvertMarks => {
                let p = self.panel_mut();
                let files: Vec<usize> = (0..p.entries.len()).filter(|&i| !p.entries[i].is_dir).collect();
                files.into_iter().for_each(|i| p.toggle_mark(i));
            }
            Action::Refresh => {
                self.reload();
                self.status = Some(t!("status.refreshed"));
            }
            Action::SwapPanels => {
                self.panels.swap(0, 1);
                self.tabs.swap(0, 1);
                self.measuring.swap(0, 1);
                self.active ^= 1;
                self.save_tabs();
            }
            Action::NewTab | Action::CloseTab | Action::NextTab | Action::PrevTab | Action::MoveTabLeft | Action::MoveTabRight | Action::MoveTabOther => self.tab_action(a),
            Action::Back | Action::Forward => {
                let side = self.active;
                let now = self.panels[side].dir.clone();
                let h = &mut self.panels[side].history;
                if let Some(to) = if a == Action::Back { h.back(&now) } else { h.forward(&now) } {
                    self.go(side, to);
                }
            }
            Action::TogglePanels => self.run = Some(Run::ShowOutput),
            Action::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                self.reload();
            }
            Action::GotoLeft | Action::GotoRight => {
                let side = (a == Action::GotoRight) as usize;
                let title = if side == 0 { t!("tui.left_panel") } else { t!("tui.right_panel") };
                // The drives, the cloud accounts, on FreeBSD the boot environments and jails, in
                // Termux the phone's folders: those to pick, as NC's drive list, under the line
                // that types a path.
                let places = coxswain_core::bsd::places();
                let phone = coxswain_core::termux::storage();
                // A hung cloud mount must not hang the app: the list comes without them.
                let clouds = coxswain_core::clouds::places_within(Duration::from_millis(300)).unwrap_or_else(|| {
                    self.status = Some(t!("clouds.slow"));
                    vec![]
                });
                // The drives, as the desktop app's sidebar lists them: `C: Windows · 8.6 GB free`.
                // A second at most: sysinfo's first look on Windows is slow, and a dead network
                // drive must not hang the app.
                let drives = coxswain_core::machine::drives_within(Duration::from_secs(1)).unwrap_or_else(|| {
                    self.status = Some(t!("drives.slow"));
                    vec![]
                });
                let mut items = vec![MenuItem { key: String::new(), label: t!("bsd.type_path"), run: MenuRun::Goto(side, None), group: None }];
                items.extend(drives.into_iter().map(|d| MenuItem { key: String::new(), label: format!("{} · {}", d.label, t!("sidebar.free", "size" => coxswain_core::settings::human(d.free))), run: MenuRun::Goto(side, Some(d.mount)), group: None }));
                items.extend(phone.into_iter().map(|(name, path)| MenuItem { key: String::new(), label: t!("termux.storage", "name" => name), run: MenuRun::Goto(side, Some(path)), group: None }));
                items.extend(clouds.into_iter().map(|c| MenuItem { key: String::new(), label: t!("clouds.goto", "name" => c.name), run: MenuRun::Goto(side, c.path), group: None }));
                // The system's bin, with what it holds; on a Mac without Full Disk Access, Finder.
                let bin = coxswain_core::bin::summary();
                let what = if bin.open { coxswain_core::bin::summary_text(&bin) } else { t!("bin.finder_row") };
                items.push(MenuItem { key: self.key_label(Action::Bin).to_string(), label: format!("{}: {what}", t!("sidebar.bin")), run: MenuRun::Bin(side), group: None });
                // The cloud stores named in config.toml, each a folder of that place.
                if let Some(p) = coxswain_core::storage::path().filter(|_| !self.cfg.storage.stores.is_empty()) {
                    items.push(MenuItem { key: self.key_label(Action::CloudStorage).to_string(), label: t!("storage.goto_row", "n" => self.cfg.storage.stores.len()), run: MenuRun::Goto(side, Some(p)), group: None });
                }
                items.extend(places.into_iter().map(|p| {
                    let what = t!(if p.kind == "boot" { "bsd.boot_env" } else { "bsd.jail" });
                    let label = if p.note.is_empty() { format!("{what}: {}", p.name) } else { format!("{what}: {} ({})", p.name, p.note) };
                    let run = match p.path {
                        Some(path) => MenuRun::Goto(side, Some(path)),
                        None => MenuRun::Say(t!(if p.kind == "boot" { "bsd.not_mounted" } else { "bsd.not_readable" }, "name" => p.name)),
                    };
                    MenuItem { key: String::new(), label, run, group: None }
                }));
                self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: false, feature: "moving", back: None });
            }
            Action::SameDir => {
                let d = self.panel().dir.clone();
                self.cd(self.active ^ 1, d);
            }
            Action::SortName | Action::SortExt | Action::SortTime | Action::SortSize => {
                let key = match a {
                    Action::SortName => SortKey::Name,
                    Action::SortExt => SortKey::Ext,
                    Action::SortTime => SortKey::Time,
                    _ => SortKey::Size,
                };
                self.panel_mut().sort_by(key);
            }
            Action::CommandLine => self.cmd_open = true,
            Action::CopyPath => {
                if let Some(e) = self.panel().current().filter(|e| !e.is_parent()) {
                    // The line is text: what it would name is another file.
                    if e.path.file_name().is_some_and(|n| n.to_str().is_none()) {
                        return self.status = Some(t!("err.odd_path"));
                    }
                    // For the shell that runs the line: fish quotes otherwise.
                    let q = config::quote_for(&std::env::var("SHELL").unwrap_or_default(), &e.name);
                    if !self.cmdline.is_empty() && !self.cmdline.ends_with(' ') {
                        self.cmdline.push(' ');
                    }
                    self.cmdline += &q;
                    self.cmdline.push(' ');
                }
            }
            Action::View | Action::Edit | Action::EditHere => {
                if let Some(e) = self.panel().current().filter(|e| !e.is_dir).map(|e| e.path.clone()) {
                    // In cloud storage: F3 views a fetched copy; nothing is edited there.
                    if coxswain_core::storage::inside(&e) {
                        return if a == Action::View { self.storage_view(&e) } else { self.status = Some(t!("storage.read_only")) };
                    }
                    // Inside an archive the file is not on disk: F3 views a copy of it, and
                    // editing waits until it is copied out.
                    if let Some((archive, _)) = coxswain_core::archive::split(&self.panel().dir) {
                        if a == Action::View {
                            return self.peek(e);
                        }
                        return self.status = Some(t!("archive.copy_out_hint", "archive" => archive.file_name().unwrap_or_default().to_string_lossy()));
                    }
                    // A 7z split into parts with one missing: which one, on the status line,
                    // rather than its first part's bytes.
                    if a == Action::View
                        && let Some(why) = coxswain_core::archive::missing_part(&e)
                    {
                        return self.status = Some(why);
                    }
                    // In a snapshot: viewed as it is there; never edited.
                    if a != Action::View && coxswain_core::zfs::in_snapshot(&e).is_some() {
                        return self.status = Some(t!("zfs.read_only"));
                    }
                    // In a history: viewed as it was then, from a copy; never edited.
                    if history::is_history(&e) {
                        if a != Action::View {
                            return self.status = Some(t!("history.read_only"));
                        }
                        return match history::peek(&e) {
                            Ok(copy) => self.view_or_edit(a, &copy),
                            Err(err) => self.status = Some(err.to_string()),
                        };
                    }
                    // Coxswain's own name index or search store, here or a copy: what it holds.
                    if a == Action::View
                        && let Some(r) = coxswain_core::disk::describe(&e)
                    {
                        match coxswain_core::disk::text_copy(&e, &r) {
                            Ok(text) => return self.view_copy(&text, &e, r.title.clone()),
                            Err(err) => self.status = Some(err),
                        }
                    }
                    // Which viewer: the core's table and, where a name is not enough, the bytes
                    // (`viewers::detect`), as the desktop app's preview has it.
                    // A file a plugin shows (Coxswain does not read it itself, or the plugin
                    // was chosen for its type in Settings → Plugins): its session, in blocks.
                    #[cfg(feature = "plugins")]
                    if a == Action::View
                        && let Some(c) = coxswain_core::plugins::registry::claim(&e)
                    {
                        return self.open_plugin(e, c.manifest.name, coxswain_core::plugins::kind_of(&c.manifest.id));
                    }
                    if a != Action::View {
                        return self.view_or_edit(a, &e);
                    }
                    // The one door (#1325): core opens the file's preview session by its kind,
                    // and the session's arm draws it. Each part of #1325 adds its arm here.
                    let any = coxswain_core::viewers::detect_any(&e);
                    let (w, h) = terminal::size().unwrap_or((80, 24));
                    let offer = Offer::terminal(coxswain_core::i18n::language(), w.into(), h.into()).beside(Some(self.panels[self.active ^ 1].dir.clone()));
                    self.door(e, any, offer);
                }
            }
            // In the bin F8 deletes for good; nothing is moved, renamed or made in it.
            Action::Delete | Action::DeleteForever if coxswain_core::bin::is_bin(&self.panel().dir) => self.ask_bin(coxswain_core::bin::Op::Delete),
            Action::Move | Action::Rename | Action::NewFolder if coxswain_core::bin::is_bin(&self.panel().dir) => {
                self.status = Some(t!("bin.read_only"));
            }
            // Cloud storage is read-only: nothing is changed there.
            Action::Move | Action::Rename | Action::NewFolder | Action::Delete | Action::DeleteForever if coxswain_core::storage::inside(&self.panel().dir) => {
                self.status = Some(t!("storage.read_only"));
            }
            // Nor in a git history: its commits and their files are as they were.
            Action::Move | Action::Rename | Action::NewFolder | Action::Delete | Action::DeleteForever if history::is_history(&self.panel().dir) => {
                self.status = Some(t!("history.read_only"));
            }
            // In a ZFS snapshot (or its list) nothing changes: said at once, not after a prompt.
            Action::Move | Action::Rename | Action::NewFolder | Action::Delete | Action::DeleteForever if coxswain_core::zfs::is_read_only(&self.panel().dir) => {
                self.status = Some(t!("zfs.read_only"));
            }
            // Nor in a package's list of files: those belong to pkg.
            Action::Move | Action::Rename | Action::NewFolder | Action::Delete | Action::DeleteForever if coxswain_core::bsd::split(&self.panel().dir).is_some() => {
                self.status = Some(t!("pkg.read_only"));
            }
            Action::Copy | Action::Move => {
                let src = self.panel().targets();
                if src.is_empty() {
                    return;
                }
                let dst = self.panels[self.active ^ 1].dir.to_string_lossy().into_owned();
                let title = t!(if a == Action::Copy { "dialog.copy" } else { "dialog.move" }, "what" => Self::describe(&src));
                // Into an archive it is written anew beside itself: the room that takes.
                let note = coxswain_core::archive::split(&self.panels[self.active ^ 1].dir).and_then(|(a, _)| coxswain_core::archive::short_of_room(&a, &src));
                let prompt = if a == Action::Copy { Prompt::Copy(src) } else { Prompt::Move(src) };
                self.input(&title, t!("dialog.to"), dst, prompt);
                self.input_note = note;
            }
            Action::Extract => {
                let src: Vec<PathBuf> = self.panel().targets().into_iter().filter(|p| coxswain_core::archive::opens(p)).collect();
                if src.is_empty() {
                    return self.status = Some(t!("app.not_archive"));
                }
                let dst = self.panels[1 - self.active].dir.display().to_string();
                let title = t!("app.extract", "what" => Self::describe(&src));
                self.input(&title, t!("dialog.to"), dst, Prompt::Extract(src));
            }
            Action::Pack => {
                let src = self.panel().targets();
                let Some(first) = src.first() else { return };
                let name = if src.len() == 1 { first.file_stem().unwrap_or_default().to_string_lossy().into_owned() } else { self.panel().dir.file_name().map_or("archive".into(), |n| n.to_string_lossy().into_owned()) };
                let ending = coxswain_core::state::AppState::load().pack_ending().to_string();
                let dst = self.panels[1 - self.active].dir.join(format!("{name}{ending}")).display().to_string();
                let title = t!("archive.pack_title", "what" => Self::describe(&src));
                let note = coxswain_core::archive::short_of_room(Path::new(&dst), &src);
                self.input(&title, t!("tui.pack_into"), dst, Prompt::Pack(src));
                self.input_note = note;
            }
            Action::Rename => {
                let Some(e) = self.panel().current().filter(|e| !e.is_parent()) else { return };
                let title = t!("dialog.rename", "what" => Self::describe(std::slice::from_ref(&e.path)));
                // A newline or an escape in the name shows as its picture, and comes back as it was.
                self.input(&title, t!("app.name_label"), coxswain_core::rename::shown(&e.name), Prompt::Rename(e.path));
            }
            Action::ActionMenu => self.action_menu(),
            Action::NewFolder => self.input(&t!("dialog.new_folder"), t!("tui.mkdir_label"), String::new(), Prompt::Mkdir),
            Action::Undo => self.undo_last(),
            Action::Delete | Action::DeleteForever => {
                let paths = self.panel().targets();
                self.ask_delete(paths, a == Action::DeleteForever);
            }
            Action::Search | Action::SearchText | Action::Ask => {
                let chip = match a {
                    Action::SearchText => Kind::InFiles,
                    Action::Ask => Kind::Ask,
                    _ => Kind::All,
                };
                self.find_dismissed = coxswain_core::state::AppState::load().notices_dismissed;
                self.find_hint = coxswain_core::menu::once("find_scope", &self.cfg);
                let show = if chip == Kind::Ask { Show::Answer } else { Show::List };
                self.dialog = Some(Dialog::Search { query: String::new(), chip, here: false, found: Found::default(), cursor: 0, offset: 0, show });
            }
            Action::UserMenu => {
                let p = self.panel();
                let file = p.current().filter(|e| !e.is_parent()).map(|e| e.path);
                let mut items: Vec<MenuItem> = coxswain_core::user_menu::entries(&self.cfg, &p.dir, file.as_deref())
                    .into_iter()
                    .map(|u| MenuItem { key: u.key.clone(), label: u.label.clone(), run: MenuRun::User(u), group: None })
                    .collect();
                items.extend(coxswain_core::user_menu::scripts().into_iter().map(|p| MenuItem { key: String::new(), label: coxswain_core::user_menu::script_label(&p), run: MenuRun::Script(p), group: None }));
                items.push(MenuItem { key: String::new(), label: t!("usermenu.scripts_folder"), run: MenuRun::ScriptsFolder, group: None });
                let key = if items.iter().any(|i| i.key == "+") { "" } else { "+" };
                items.push(MenuItem { key: key.into(), label: t!("usermenu.add"), run: MenuRun::AddUser, group: None });
                self.dialog = Some(Dialog::Menu { title: t!("tui.user_menu"), filter: String::new(), items, cursor: 0, direct: true, feature: "user_menu", back: None });
            }
            Action::Menu => {
                let items = Action::ALL
                    .iter()
                    .filter(|&&x| !x.gui_only() && !matches!(x, Action::Menu | Action::Up | Action::Down) && (x != Action::CommandLine || self.cfg.type_to_jump(false)))
                    .map(|&x| MenuItem { key: self.key_label(x).to_string(), label: self.action_label(x), run: MenuRun::Action(x), group: None })
                    .collect();
                self.dialog = Some(Dialog::Menu { title: t!("menu.commands"), filter: String::new(), items, cursor: 0, direct: false, feature: "command_list", back: None });
            }
            Action::Help => self.dialog = Some(Dialog::Help { scroll: 0 }),
            Action::Features => self.features(String::new(), None),
            Action::FullGuide => self.manual(String::new(), None),
            Action::Settings => self.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(self, "")))),
            Action::DiskUse => self.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(self, "disk")))),
            Action::SuggestTranslation => self.status = Some(Self::suggest_translation()),
            Action::KeyTest => self.dialog = Some(Dialog::Keys { lines: vec![], esc: false }),
            Action::DiskImages => {
                let Some(path) = Config::path() else { return self.status = Some(t!("err.no_config_folder")) };
                let on = serde_json::json!({ "disk_images": true });
                self.status = Some(match self.save_options(&path, on.as_object().expect("an object")) {
                    Ok(()) => coxswain_core::disk_image::next_line(self.key_label(Action::Open), self.key_label(Action::Settings), self.key_label(Action::ActionMenu)),
                    Err(e) => e,
                });
            }
            // Asked for: measure afresh, whatever is remembered and whether or not sizes are on.
            Action::FolderSizes => {
                if coxswain_core::archive::split(&self.panel().dir).is_some() {
                    return;
                }
                let (side, on) = (self.active, std::mem::replace(&mut self.cfg.folder_sizes, true));
                let p = &self.panels[side];
                for e in p.entries.iter().filter(|e| e.is_dir) {
                    self.sizer.forget(&e.path_in(&p.dir));
                }
                self.panels[side].sizes.clear();
                self.measure(side);
                self.cfg.folder_sizes = on;
            }
            a => self.status = Some(t!("tui.gui_only", "action" => a.label())),
        }
    }

    /// The actions that fit the marked entries (or the one under the cursor), under their
    /// headings, each with its key: Enter runs one, Esc closes.
    fn action_menu(&mut self) {
        let s = coxswain_core::menu::Subject { whisper: self.cfg.search.whisper, jump: self.cfg.type_to_jump(false), tabs: self.tabs[self.active].len(), ..self.panel().subject() };
        let mut items = vec![];
        for (g, acts) in coxswain_core::menu::actions(&s, false) {
            let group = g.label();
            items.extend(acts.into_iter().map(|a| MenuItem { key: self.key_label(a).to_string(), label: a.label(), run: MenuRun::Action(a), group: Some(group.clone()) }));
        }
        if items.is_empty() {
            return self.status = Some(t!("menu.none"));
        }
        let src = self.panel().targets();
        let what = if src.is_empty() { t!("menu.this_folder") } else { Self::describe(&src) };
        self.dialog = Some(Dialog::Menu { title: t!("menu.title", "what" => what), filter: String::new(), items, cursor: 0, direct: false, feature: "action_menu", back: None });
    }

    /// F1 → Features, filtered by `filter`; Esc goes back to `back`.
    fn features(&mut self, filter: String, back: Option<Box<Dialog>>) {
        let list = coxswain_core::features::list(&self.cfg, &filter, false);
        self.dialog = Some(Dialog::Features { filter, list, cursor: 0, said: None, back });
    }

    /// The full guide's pages, or the lines that hold `filter`; Esc goes back to `back`. Not
    /// built in (a crate from crates.io): its index on GitHub, in the browser.
    fn manual(&mut self, filter: String, back: Option<Box<Dialog>>) {
        if !coxswain_core::manual::built() {
            self.dialog = back.map(|b| *b);
            return self.status = Some(Self::show_me(&format!("{}{}", coxswain_core::manual::GITHUB, coxswain_core::manual::INDEX)));
        }
        let rows = Self::manual_rows(&filter);
        self.dialog = Some(Dialog::Manual { filter, rows, cursor: 0, back });
    }

    /// The guide's contents, or the lines that hold `filter`.
    fn manual_rows(filter: &str) -> Vec<coxswain_core::manual::Hit> {
        if filter.trim().is_empty() {
            let page = |p: &coxswain_core::manual::Page| coxswain_core::manual::Hit { path: p.path.clone(), title: p.title.clone(), line: 0, anchor: String::new(), text: String::new() };
            coxswain_core::manual::contents().iter().map(page).collect()
        } else {
            coxswain_core::manual::search(filter)
        }
    }

    /// The guide's page `path` in the viewer at `line`; Esc there goes back to `back`.
    fn manual_page(&mut self, path: &str, line: usize, back: Option<Box<Dialog>>) {
        let title = t!("manual.page_title", "title" => coxswain_core::manual::title(path));
        let mut v = viewer::Viewer::guide(path, title, &Self::english_page(path), line);
        v.set_keys(self.manual_keys(false));
        // A yes to a server elsewhere was for the page it was asked on.
        self.translate_sure = None;
        // Why there is no t: said once.
        if let Some(why) = coxswain_core::manual::translate_off_notice(&self.cfg.search) {
            v.say(why);
        }
        self.dialog = Some(Dialog::View { v: Box::new(v), back });
    }

    /// The guide's page `path` in English, by section.
    fn english_page(path: &str) -> Vec<String> {
        coxswain_core::manual::sections(path).into_iter().map(|s| s.text.to_string()).collect()
    }

    /// The guide viewer's key line: with **t** to translate (or back to English) when Ask has a
    /// model for it.
    fn manual_keys(&self, translated: bool) -> String {
        match coxswain_core::manual::translator(&self.cfg.search) {
            coxswain_core::manual::Translator::Off => t!("manual.keys_page"),
            _ if translated => format!("{} · {}", t!("manual.keys_page"), t!("manual.key_english")),
            _ => format!("{} · {}", t!("manual.keys_page"), t!("manual.key_translate")),
        }
    }

    /// **t** on a guide page: back to English when it shows a translation; else translated by
    /// Ask's model (kept from before, or made now, shown as it comes). A server elsewhere is
    /// named first, and only a second **t** sends the page there.
    fn manual_translate(&mut self, mut v: Box<viewer::Viewer>, back: Option<Box<Dialog>>, path: String) {
        use coxswain_core::manual::{self, Translator};
        let title = manual::title(&path);
        let lang = coxswain_core::i18n::language();
        if v.translated {
            (self.translating, self.translate_sure) = (None, None);
            v.retext(t!("manual.page_title", "title" => title), &Self::english_page(&path), false, self.manual_keys(false));
            return self.dialog = Some(Dialog::View { v, back });
        }
        let (model, away) = match manual::translator(&self.cfg.search) {
            // In English there is nothing to translate into, Ask or not (as the action menu says).
            Translator::Off if lang.starts_with("en") => {
                v.say(t!("manual.english"));
                return self.dialog = Some(Dialog::View { v, back });
            }
            Translator::Off => {
                v.say(t!("manual.translate_off"));
                return self.dialog = Some(Dialog::View { v, back });
            }
            Translator::Here { model } => (model, None),
            Translator::Away { model, host } => (model, Some(host)),
        };
        let shown_title = t!("manual.machine_title", "title" => title, "model" => model);
        // Kept from before: shown without asking, nothing is sent.
        if let Some(done) = manual::cached(&path, lang, &model) {
            self.translate_sure = None;
            v.retext(shown_title, &done, true, self.manual_keys(true));
            return self.dialog = Some(Dialog::View { v, back });
        }
        if let Some(host) = away.filter(|h| self.translate_sure.as_ref() != Some(&(h.clone(), path.clone()))) {
            v.say(manual::send_question(&host, true));
            self.translate_sure = Some((host, path));
            return self.dialog = Some(Dialog::View { v, back });
        }
        // Asked again for the next page.
        self.translate_sure = None;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (cfg, p, l, halt, index) = (self.cfg.search.clone(), path.clone(), lang.to_string(), stop.clone(), self.index.clone());
        std::thread::spawn(move || {
            let send = tx.clone();
            let done = manual::translate(&cfg, &index, &p, &l, |i, so_far| !halt.load(std::sync::atomic::Ordering::Relaxed) && (so_far.is_empty() || send.send(Translated::SoFar(i, so_far.to_string())).is_ok()));
            let _ = tx.send(Translated::Done(done));
        });
        v.say(t!("manual.translating", "model" => model));
        v.retext(shown_title, &Self::english_page(&path), true, self.manual_keys(true));
        self.translating = Some((path, rx, stop));
        self.dialog = Some(Dialog::View { v, back });
    }

    /// The action menu (Shift+F10) on a guide page: *Translate into <language>*, or *Show the
    /// English page* on a translation; Esc goes back to the page.
    fn manual_menu(&mut self, v: Box<viewer::Viewer>, back: Option<Box<Dialog>>) {
        let title = t!("manual.page_title", "title" => coxswain_core::manual::title(v.guide.as_deref().unwrap_or_default()));
        let english = coxswain_core::i18n::language().starts_with("en");
        let label = if english {
            t!("manual.english")
        } else if v.translated {
            t!("manual.show_english")
        } else {
            t!("manual.translate")
        };
        // No one to translate (Ask off, or the app in English): why, instead.
        let run = match coxswain_core::manual::translator(&self.cfg.search) {
            coxswain_core::manual::Translator::Off if english => MenuRun::Say(t!("manual.english")),
            coxswain_core::manual::Translator::Off => MenuRun::Say(t!("manual.translate_off")),
            _ => MenuRun::Translate,
        };
        let items = vec![MenuItem { key: "t".into(), label, run, group: None }];
        self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: true, feature: "full_guide", back: Some(Box::new(Dialog::View { v, back })) });
    }

    /// F3 on a file a plugin shows: its session opened on a thread (compiling the plugin, its
    /// `open`, a call ends at its fuel, memory or deadline), then shown in blocks with the
    /// plugin's name before its buttons. An error is said on the status line, never ends the app.
    #[cfg(feature = "plugins")]
    fn open_plugin(&mut self, file: PathBuf, name: String, kind: String) {
        // One at a time: F3 again while one opens says so, and starts nothing.
        if self.plugin_opening.is_some() {
            return self.status = Some(t!("plugins.busy_tui"));
        }
        let name = coxswain_core::plugins::content::line(&name);
        self.status = Some(t!("plugins.reading_with", "name" => name));
        let (w, h) = terminal::size().unwrap_or((80, 24));
        let offer = Offer::terminal(coxswain_core::i18n::language(), w.into(), h.into());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // The plugin that claims it now, by its id: a reopen goes to it or to none.
            let host = Host::<Session>::open(Files::path(file.clone()), &kind, offer, std::time::Instant::now()).map_err(|e| e.to_string());
            let _ = tx.send(PluginOpened { file, name, host });
        });
        self.plugin_opening = Some(rx);
    }

    #[cfg(feature = "plugins")]
    fn poll_plugin_open(&mut self) {
        let Some(rx) = &self.plugin_opening else { return };
        let m = match rx.try_recv() {
            Ok(m) => m,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.plugin_opening = None;
                return self.status = Some(t!("plugins.stopped_tui"));
            }
        };
        self.plugin_opening = None;
        // Opened only where it was asked for: no dialog over the panels, the cursor still on
        // the file. Else the status line says it is ready, and F3 there opens it again.
        let here = self.dialog.is_none() && self.panel().current().is_some_and(|e| e.path == m.file);
        match m.host {
            Ok(host) if here => {
                self.status = None;
                let title = m.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                // The plugin's own name, as its manifest gives it, before its buttons and links.
                let plugin = match host.session() {
                    Some(Session::Plugin(l)) => coxswain_core::plugins::content::line(l.plugin()),
                    _ => m.name,
                };
                self.open_blocks(Box::new(host), title, Some(plugin));
            }
            Ok(_) => self.status = Some(t!("plugins.ready_tui", "name" => m.name, "file" => m.file.file_name().unwrap_or_default().to_string_lossy(), "view" => self.key_label(Action::View))),
            Err(e) => self.status = Some(format!("{}: {}", m.name, coxswain_core::plugins::content::plain_error(&e))),
        }
    }

    /// The preview of `path` in blocks, full screen, at `state` (its session's place: a game).
    fn open_preview_at(&mut self, path: &Path, state: &[u8]) {
        let any = coxswain_core::viewers::detect_any(path);
        let (w, h) = terminal::size().unwrap_or((80, 24));
        let offer = Offer::terminal(coxswain_core::i18n::language(), w.into(), h.into());
        match Host::<Session>::open_at(Files::path(path), any, offer, Some(state), std::time::Instant::now()) {
            Ok(h) => self.session_view(h, path.to_path_buf(), any),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// A session of the one door full screen in blocks: a games session gets the search helper,
    /// for Find this position.
    fn host_blocks(&mut self, mut h: Host<Session>, path: &Path) {
        #[cfg(feature = "games")]
        if let Some(Session::Games(g)) = h.session_mut() {
            g.set_finder(self.index.clone());
            g.set_read_only(self.pick.is_some());
        }
        let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.open_blocks(Box::new(h), title, None);
    }

    /// Opens a preview in blocks full screen: a session (`Host<Session>`, or any preview's host)
    /// on `title`'s file, made by `plugin` when a plugin makes it. The parts of #1325 call it
    /// from the one door.
    /// Its calls run on a thread of their own (`blocks::Worker`): a slow session never holds the keys.
    pub fn open_blocks(&mut self, driver: Box<dyn blocks::Driver + Send>, title: String, plugin: Option<String>) {
        let v = blocks::Viewer::new(Box::new(blocks::Worker::new(driver)), title, plugin).with_help_key(self.key_label(Action::Help)).with_boards(&self.cfg, &self.theme);
        self.dialog = Some(Dialog::Preview(Box::new(v)));
    }

    /// What a preview's button asks the app itself to do (`preview::AppAction`). True when it
    /// left the preview: Settings opened in its place.
    /// `file`: the file the preview shows.
    fn preview_app(&mut self, a: coxswain_core::preview::AppAction, file: Option<PathBuf>) -> bool {
        match a {
            // Build PDF of the AsciiDoc document shown: its question comes from a thread and takes
            // the screen then; until it does, the preview stays.
            coxswain_core::preview::AppAction::AdocPdf => {
                if let Some(doc) = file {
                    self.export_ask(coxswain_core::export::Op::AdocPdf, vec![doc]);
                }
                false
            }
            // The book shown, whatever is marked in the panel: its formats' menu takes the screen.
            coxswain_core::preview::AppAction::ConvertEbook => match file {
                // The preview stays unless the format menu took the screen.
                Some(book) => {
                    self.ebook_menu_for(vec![book]);
                    self.dialog.is_some()
                }
                None => false,
            },
            coxswain_core::preview::AppAction::Settings(at) => {
                self.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(self, &at))));
                true
            }
            coxswain_core::preview::AppAction::Copy(line) => {
                crate::guide::copy(&line);
                self.status = Some(t!("guide.copied", "command" => line));
                false
            }
            // The terminal app's page has no such button; said plainly all the same (#1565).
            coxswain_core::preview::AppAction::PageScripts => {
                self.status = Some(t!("page_scripts.terminal"));
                false
            }
        }
    }

    /// A file or folder a preview asked to show: a folder is entered, a file gets the cursor.
    fn show_from_preview(&mut self, path: &Path) {
        if path.is_dir() {
            self.cd(self.active, path.to_path_buf());
        } else if path.exists() {
            self.reveal(path);
        }
    }

    /// A key in a preview in blocks, and what follows it: its menus, the browser, closing.
    fn preview_key(&mut self, mut v: Box<blocks::Viewer>, key: Key, action: Option<Action>) {
        // F3 again: the file's source in the pager, then back to the preview, as before blocks.
        if action == Some(Action::View)
            && !v.modal()
            && let Some(path) = v.file()
        {
            return self.source(&path, Dialog::Preview(v));
        }
        let outcome = match v.key(key, action) {
            blocks::Outcome::Stay => v.take_show().map_or(blocks::Outcome::Stay, blocks::Outcome::Show),
            o => o,
        };
        match outcome {
            blocks::Outcome::Stay if v.take_app().is_some_and(|a| self.preview_app(a, v.file())) => {}
            blocks::Outcome::Stay => self.dialog = Some(Dialog::Preview(v)),
            // The preview closes, and the panel shows what it named, as the BOM and provenance
            // viewers did.
            blocks::Outcome::Show(path) => self.show_from_preview(&path),
            blocks::Outcome::Close => {}
            blocks::Outcome::Save => {
                self.saving = v.take_saving();
                self.dialog = Some(Dialog::Preview(v));
            }
            blocks::Outcome::Browse(url) => {
                self.status = Some(Self::show_me(&url));
                self.dialog = Some(Dialog::Preview(v));
            }
            // The file in the pager or the editor, as the built-in viewer hands it over; the
            // preview is there again afterwards.
            blocks::Outcome::Pager(file) => {
                self.dialog = Some(Dialog::Preview(v));
                self.run_on(&pager(), &file);
            }
            blocks::Outcome::Edit(file, a) => {
                self.view_or_edit(a, &file);
                match &mut self.dialog {
                    Some(Dialog::Edit { back: b, .. }) => *b = Some(Box::new(Dialog::Preview(v))),
                    None => self.dialog = Some(Dialog::Preview(v)),
                    // A box the editor's start opened (none set, not found) comes first.
                    Some(_) => {}
                }
            }
            blocks::Outcome::Menu => {
                let items = self.preview_items(&v);
                if items.is_empty() {
                    self.status = Some(t!("menu.none"));
                    return self.dialog = Some(Dialog::Preview(v));
                }
                let title = t!("preview.this_preview");
                self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: false, feature: "blocks", back: Some(Box::new(Dialog::Preview(v))) });
            }
            // F9: the preview's buttons first, then every command.
            blocks::Outcome::Commands => {
                let group = Some(t!("preview.this_preview"));
                let mut items: Vec<MenuItem> = self.preview_items(&v).into_iter().map(|i| MenuItem { group: group.clone(), ..i }).collect();
                let commands = Some(t!("menu.commands"));
                items.extend(
                    Action::ALL
                        .iter()
                        .filter(|&&x| !x.gui_only() && !matches!(x, Action::Menu | Action::Up | Action::Down) && (x != Action::CommandLine || self.cfg.type_to_jump(false)))
                        .map(|&x| MenuItem { key: self.key_label(x).to_string(), label: self.action_label(x), run: MenuRun::Action(x), group: commands.clone() }),
                );
                self.dialog = Some(Dialog::Menu { title: t!("menu.commands"), filter: String::new(), items, cursor: 0, direct: false, feature: "blocks", back: Some(Box::new(Dialog::Preview(v))) });
            }
        }
    }

    /// A key typed while a proposed change is saved, or while those typed then are still worked
    /// through: kept, and done in order once the save has ended, as the preview it was typed in
    /// waits for that. Only the first Esc is not kept: it stops the save. So Quit closes the
    /// preview after the save, a second one then leaves the app, and a third leaves it now (a save
    /// on a dead network mount must not hold the app): the file is then whole as it was, or as saved.
    fn hold(&mut self, key: Key) {
        let quit = |k: &Key| self.keymap.get(k) == Some(&Action::Quit);
        if let Some(s) = &self.saving {
            if key == Key::new(KeyCode::Esc, false, false, false) && s.stop() {
                return self.say_saving();
            }
            if quit(&key) && self.held.iter().filter(|k| quit(k)).count() >= 2 {
                s.stop();
                (self.saving, self.dialog, self.quit) = (None, None, true);
                return self.held.clear();
            }
        }
        self.held.push_back(key);
        self.say_saving();
    }

    fn holding(&self) -> bool {
        self.saving.is_some() || !self.held.is_empty()
    }

    /// What the preview says while its change is saved.
    fn say_saving(&mut self) {
        let Some(s) = &self.saving else { return };
        let quits = self.held.iter().filter(|k| self.keymap.get(k) == Some(&Action::Quit)).count();
        let line = if quits >= 2 { t!("status.quit_save", "key" => self.key_label(Action::Quit)) } else { s.line() };
        if let Some(Dialog::Preview(v)) = &mut self.dialog
            && v.is_saving()
        {
            v.say_saving(line);
        }
    }

    /// A proposed change saved: kept for Undo, said in its preview, and the panels read again.
    /// Then the keys typed meanwhile, one a turn, as the loop reads them.
    fn poll_saving(&mut self) {
        if let Some(r) = self.saving.as_ref().and_then(blocks::Saving::ended) {
            self.saving = None;
            let hint = t!("undo.hint", "key" => self.key_label(Action::Undo));
            let record = match &mut self.dialog {
                Some(Dialog::Preview(v)) if v.is_saving() => {
                    let record = v.saved(r);
                    if record.as_ref().is_some_and(|r| !r.is_empty()) {
                        v.say(format!("{} · {hint}", v.said().unwrap_or_default()));
                    }
                    record
                }
                // Its preview is gone: said on the panels' line.
                _ => {
                    let (said, record) = r.map_or_else(|why| (why, None), |done| (done.said, Some(done.record)));
                    self.status = Some(said);
                    record
                }
            };
            if let Some(record) = record {
                self.undo.push(record);
                self.reload();
            }
        }
        // One of them made the preview ask something (a change, a link, a line, a question): the rest
        // were typed before that was shown, and answer nothing.
        if self.saving.is_none() && matches!(&self.dialog, Some(Dialog::Preview(v)) if v.asking()) {
            self.held.clear();
        }
        if self.saving.is_none()
            && let Some(key) = self.held.pop_front()
        {
            self.key_now(key);
        }
    }

    /// The preview's buttons as menu items, then the focused text's own keys and the file's
    /// pager and editor, with Open again while a cap stops it.
    fn preview_items(&self, v: &blocks::Viewer) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = v
            .buttons()
            .into_iter()
            .filter(|b| b.3)
            .map(|(key, label, id, _)| MenuItem { key, label, run: MenuRun::Preview(PreviewRun::Press(id)), group: None })
            .collect();
        items.extend(self.text_items(v, false));
        if v.table_focused() {
            items.push(Self::key_item("← →", t!("preview.key.columns"), None));
        }
        if v.capped().is_some() {
            items.push(MenuItem { key: "Enter".into(), label: coxswain_core::preview::Label::OpenAgain.text(), run: MenuRun::Preview(PreviewRun::OpenAgain), group: None });
        }
        items
    }

    /// A key line of `preview_keys` as a menu item: its first key runs it (a letter as typed,
    /// not with Shift); the arrows only say what they do.
    fn key_item(k: &str, what: String, group: Option<String>) -> MenuItem {
        let first = k.split_whitespace().next().unwrap_or_default();
        let first = if first.len() == 1 { first.to_lowercase() } else { first.to_string() };
        let run = match first.parse::<Key>() {
            Ok(key) if !k.starts_with('↑') => MenuRun::Preview(PreviewRun::Own(key)),
            _ => MenuRun::Say(what.clone()),
        };
        MenuItem { key: k.to_string(), label: what, run, group }
    }

    /// The text block's keys while one has the focus (all of them with `all`, for F1), and the
    /// file's pager and editor when the preview's file is one on disk.
    fn text_items(&self, v: &blocks::Viewer, all: bool) -> Vec<MenuItem> {
        use coxswain_core::preview_keys::{EDIT, TEXT_KEYS};
        let file = v.file().is_some();
        let mut items: Vec<MenuItem> = TEXT_KEYS
            .iter()
            .filter(|(k, _)| all || (v.text_focused() && (*k != "P" || file)))
            .map(|(k, what)| Self::key_item(k, t!(*what), None))
            .collect();
        if all || file {
            let key = self.keymap.iter().find(|(_, a)| **a == Action::Edit).map(|(k, _)| *k);
            if let Some(key) = key {
                items.push(MenuItem { key: self.key_label(Action::Edit).to_string(), label: t!(EDIT), run: MenuRun::Preview(PreviewRun::Key(key, Some(Action::Edit))), group: None });
            }
        }
        items
    }

    /// F1 in a preview in blocks: "This preview", its keys and its buttons, each run from here;
    /// last, the feature in F1 → Features.
    fn this_preview(&mut self, v: Box<blocks::Viewer>) {
        let keys_group = Some(t!("preview.keys"));
        let mut items: Vec<MenuItem> = coxswain_core::preview_keys::keys().into_iter().map(|(k, what)| Self::key_item(k, what, keys_group.clone())).collect();
        items.extend(self.text_items(&v, true).into_iter().map(|i| MenuItem { group: keys_group.clone(), ..i }));
        let buttons = Some(t!("preview.buttons"));
        // Each button with what it does, when its preview says (#1358).
        let tips = v.tips();
        items.extend(v.buttons().into_iter().filter(|b| b.3).map(|(key, label, id, _)| {
            let label = match tips.get(&id) {
                Some(tip) => format!("{label} — {tip}"),
                None => label,
            };
            MenuItem { key, label, run: MenuRun::Preview(PreviewRun::Press(id)), group: buttons.clone() }
        }));
        if v.capped().is_some() {
            items.push(MenuItem { key: "Enter".into(), label: coxswain_core::preview::Label::OpenAgain.text(), run: MenuRun::Preview(PreviewRun::OpenAgain), group: buttons.clone() });
        }
        items.push(MenuItem { key: String::new(), label: t!("preview.about"), run: MenuRun::Preview(PreviewRun::Features), group: None });
        self.dialog = Some(Dialog::Menu { title: t!("preview.this_preview"), filter: String::new(), items, cursor: 0, direct: false, feature: "blocks", back: Some(Box::new(Dialog::Preview(v))) });
    }

    /// A translation as it comes, into the viewer showing it; stopped once that is closed or
    /// back in English.
    fn translate_poll(&mut self) {
        let Some((path, rx, stop)) = self.translating.take() else { return };
        // The page's action menu, or F1 from it, over the viewer: it goes on, shown once back.
        let over = |d: &Dialog| matches!(d, Dialog::Menu { back: Some(b), .. } if matches!(&**b, Dialog::View { v, .. } if v.guide.as_deref() == Some(path.as_str())));
        if self.dialog.as_ref().is_some_and(|d| over(d) || matches!(d, Dialog::Features { back: Some(b), .. } if over(b))) {
            return self.translating = Some((path, rx, stop));
        }
        let Some(Dialog::View { v, .. }) = &mut self.dialog else {
            return stop.store(true, std::sync::atomic::Ordering::Relaxed);
        };
        if v.guide.as_deref() != Some(path.as_str()) || !v.translated {
            return stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // Of a section only the newest: what came before it since the last look is in it.
        let mut last = std::collections::BTreeMap::new();
        while let Ok(m) = rx.try_recv() {
            match m {
                Translated::SoFar(i, text) => drop(last.insert(i, text)),
                Translated::Done(done) => {
                    match done {
                        Ok(whole) => {
                            if let Some(whole) = whole {
                                v.swap_sections(&whole);
                            }
                            v.say(t!("manual.machine_done"));
                        }
                        // Back to English: no half translation stands as one.
                        Err(e) => {
                            let title = t!("manual.page_title", "title" => coxswain_core::manual::title(&path));
                            let keys = self.manual_keys(false);
                            if let Some(Dialog::View { v, .. }) = &mut self.dialog {
                                v.retext(title, &Self::english_page(&path), false, keys);
                                v.say(t!("manual.translate_failed", "error" => e));
                            }
                        }
                    }
                    return;
                }
            }
        }
        for (i, text) in last {
            v.swap_section(i, &text);
        }
        self.translating = Some((path, rx, stop));
    }

    /// Show me: the feature's page on GitHub in the browser, and the address on the terminal's
    /// clipboard for when no browser opens (over ssh); what the dialog says about it.
    fn show_me(url: &str) -> String {
        guide::copy(url);
        match coxswain_core::fs::open_default(Path::new(url)) {
            Ok(()) => t!("features.opened", "url" => url),
            Err(_) => t!("features.copied", "url" => url),
        }
    }

    /// *Suggest a better translation*: a new GitHub issue for the language in use, in the
    /// browser (and on the clipboard); what to say about it.
    pub(crate) fn suggest_translation() -> String {
        Self::show_me(&coxswain_core::i18n::suggest_url(coxswain_core::i18n::language()))
    }

    /// A password that did not open the archive, asked for again: the box says so.
    fn asked_again(&mut self) {
        if let Some(Dialog::Input { label, prompt: Prompt::Peek(_) | Prompt::Unlock(..), .. }) = &mut self.dialog {
            *label = t!("archive.locked_again");
        }
    }

    /// F3 on a file inside an archive: in the viewer, no copy made. A log, JSON Lines or a text
    /// over 16 MB is paged through as it is unpacked (a locked one from a copy), provenance and a
    /// BOM open in their viewers from memory, the rest of the text is held in memory (its first
    /// 16 MB); ChessBase and SCID, a viewer of one's own and a locked log or long text to page
    /// through are read from a copy (its password asked for); a locked file up to 16 MB is shown
    /// from memory once its password is given.
    fn peek(&mut self, path: PathBuf) {
        use coxswain_core::enter;
        // A PGN family file or a DhtmlXQ game: its games read as it is unpacked; an opening
        // book, positions or a Go file in memory.
        if (enter::view(&path, enter::Place::Archive) == enter::View::Games || enter::may_be_games(&path)) && coxswain_core::chess::games::streams(&path) {
            return self.chess(&path, None);
        }
        if self.cfg.viewer.is_none() && enter::view(&path, enter::Place::Archive) == enter::View::Itself && !enter::may_be_games(&path) {
            let keys = [self.key_label(Action::Edit).to_string(), self.key_label(Action::View).to_string()];
            let labels = [keys[0].as_str(), keys[1].as_str()];
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            // A `.intoto.jsonl` is provenance first, as `viewers::detect` has it on the disk.
            let log = coxswain_core::logs::is_log_name(&name) && !coxswain_core::provenance::sniff_name(&name);
            // A log is paged at once; the rest reads its head first to see whether it is long.
            if log && let Ok(Some(v)) = viewer::Viewer::in_archive(&path, labels) {
                return self.dialog = Some(Dialog::View { v: Box::new(v), back: None });
            }
            if let Ok((bytes, more)) = coxswain_core::archive::head(&path, viewer::PLAIN_OVER) {
            // Provenance and a BOM in their viewers, read as they are unpacked (64 MB at most).
            if !log && self.inside_viewer(&path, &bytes) {
                return;
            }
            if more && let Ok(Some(v)) = viewer::Viewer::in_archive(&path, labels) {
                return self.dialog = Some(Dialog::View { v: Box::new(v), back: None });
            }
            // A log that cannot be paged (locked, or no text) is read from a copy when it is
            // longer than the viewer holds, as it was; a shorter one from memory.
            if !log || !more {
                let v = viewer::Viewer::bytes(&path, &bytes, more, labels);
                return self.dialog = Some(Dialog::View { v: Box::new(v), back: None });
            }
        }
        }
        match coxswain_core::archive::peek(&path) {
            // Games (a PGN file, a ChessBase or SCID database with the files beside it, a DhtmlXQ
            // xiangqi game): on their board, as outside (`enter::view`).
            Ok(copy) if coxswain_core::enter::view(&copy, coxswain_core::enter::Place::Disk) == coxswain_core::enter::View::Games => self.chess(&copy, None),
            Ok(copy) => self.view_or_edit(Action::View, &copy),
            Err(e) if e.to_string().contains(coxswain_core::archive::LOCKED) => {
                self.input(&t!("archive.locked_title"), t!("archive.locked_label"), String::new(), Prompt::Peek(path));
            }
            // A game database too large to look at here: offered to be unpacked beside it.
            Err(_) if coxswain_core::archive::beside(&path).is_some() => self.chess(&path, None),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// Provenance or a BOM inside an archive, told by its name or its first bytes (`head`), in
    /// its preview in blocks when its module is on, as on the disk: false for any other file, and
    /// for one that does not read as one after all (the status line says why).
    fn inside_viewer(&mut self, path: &Path, head: &[u8]) -> bool {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
        let ends = |xs: &[&str]| xs.iter().any(|x| name.ends_with(x));
        #[allow(unused_mut)]
        let mut kind: Option<&str> = None;
        #[cfg(feature = "provenance")]
        if coxswain_core::provenance::sniff_name(&name) || (ends(&[".json", ".jsonl", ".ndjson"]) && coxswain_core::provenance::sniff_head(head)) {
            kind = Some("provenance");
        }
        #[cfg(feature = "bom")]
        if kind.is_none() && (coxswain_core::bom::sniff_name(&name) || (ends(&[".json", ".xml"]) && coxswain_core::bom::sniff_head(head))) {
            kind = Some("bom");
        }
        #[cfg(not(any(feature = "bom", feature = "provenance")))]
        let _ = (ends, head);
        let Some(kind) = kind.filter(|k| coxswain_core::modules::off_for(k).is_none()) else { return false };
        let (w, h) = terminal::size().unwrap_or((80, 24));
        let offer = Offer::terminal(coxswain_core::i18n::language(), w.into(), h.into()).beside(Some(self.panels[self.active ^ 1].dir.clone()));
        match Host::<Session>::open(Files::path(path), kind, offer, std::time::Instant::now()) {
            Ok(host) if !matches!(host.session(), Some(Session::Text(_))) => {
                self.open_preview(host, path);
                true
            }
            Ok(_) => false,
            Err(err) => {
                self.status = Some(err.to_string());
                false
            }
        }
    }

    /// The one door (#1325): core opens the file's preview session by its kind, and the
    /// session is drawn. A file its preview cannot read is said on the status line and shown as
    /// it is.
    fn door(&mut self, e: PathBuf, any: &str, offer: Offer) {
        // A recording with its transcript: the transcript, as text.
        if coxswain_core::transcribe::is_speech(&e)
            && let Some(tr) = self.index.transcript(&e).filter(|t| !t.text.is_empty())
        {
            match coxswain_core::transcribe::text_copy(&e, &tr) {
                Ok(copy) => return self.view_copy(&copy, &e, t!("whisper.transcript")),
                Err(err) => self.status = Some(err),
            }
        }
        match Host::<Session>::open(Files::path(e.clone()), any, offer, std::time::Instant::now()) {
            Ok(host) => self.session_view(host, e, any),
            Err(err) => {
                self.status = Some(err.to_string());
                self.view_or_edit(Action::View, &e);
            }
        }
    }

    /// A session of the one door drawn: text, logs and bytes by the built-in viewer (a file of a
    /// module that is off among them, which says once which module would show it), any other
    /// in blocks.
    fn session_view(&mut self, host: Host<Session>, e: PathBuf, any: &str) {
        if !matches!(host.session(), Some(Session::Text(_))) {
            return self.open_preview(host, &e);
        }
        if let Some(Session::Text(t)) = host.into_session() {
            self.text_view(e, t);
        }
        if let Some(m) = coxswain_core::modules::off_for(any) {
            self.module_off(m);
        }
    }

    /// A session in blocks, full screen; a second file it asks for starts as the file under the
    /// other panel's cursor (an older BOM to compare with), as before.
    fn open_preview(&mut self, host: Host<Session>, file: &Path) {
        let other = self.panels[self.active ^ 1].current().filter(|o| !o.is_dir && o.path != file).map(|o| o.path.display().to_string());
        self.host_blocks(host, file);
        if let (Some(Dialog::Preview(v)), Some(o)) = (&mut self.dialog, other) {
            v.pick_from(o);
        }
    }

    fn open(&mut self) {
        let Some(e) = self.panel().current() else { return };
        // In cloud storage: into a folder, else the object fetched and viewed.
        if coxswain_core::storage::inside(&e.path) {
            return if e.is_dir || e.is_parent() { self.cd(self.active, e.path) } else { self.storage_view(&e.path) };
        }
        // Enter goes into anything that holds things, and opens games on their board (`enter`).
        use coxswain_core::enter::{self, Enter};
        let inside = coxswain_core::archive::split(&self.panel().dir);
        let place = if inside.is_some() { enter::Place::Archive } else { enter::Place::Disk };
        let what = enter::enter(&e.path, e.is_dir, place);
        match what {
            Enter::Folder | Enter::Archive | Enter::DiskImage | Enter::Image | Enter::Mailbox => return self.cd(self.active, e.path),
            // From a copy, as F3 (a locked archive's password asked for).
            Enter::Games | Enter::Positions | Enter::Book if inside.is_some() => return self.peek(e.path),
            _ => {}
        }
        if let Some((archive, _)) = inside {
            // A `.bin` that may be an opening book: told by its bytes, in memory up to 64 MB,
            // else by a copy's.
            if enter::may_be_games(&e.path) && coxswain_core::chess::games::streams(&e.path) {
                return self.chess(&e.path, None);
            }
            if enter::may_be_games(&e.path)
                && let Ok(copy) = coxswain_core::archive::peek(&e.path)
                && enter::view(&copy, enter::Place::Disk) == enter::View::Games
            {
                return self.chess(&copy, None);
            }
            let key = if coxswain_core::archive::read_only(&archive) { "disk_image.copy_out_hint" } else { "archive.copy_out_hint" };
            return self.status = Some(t!(key, "archive" => archive.file_name().unwrap_or_default().to_string_lossy()));
        }
        if history::is_history(&self.panel().dir) {
            return self.status = Some(t!("history.file_hint"));
        }
        // A file of a package: to its folder, the cursor on it.
        if coxswain_core::bsd::split(&self.panel().dir).is_some() {
            return self.reveal(&e.path.clone());
        }
        // Games on their board, positions, an opening book; in a snapshot too.
        if matches!(what, Enter::Games | Enter::Positions | Enter::Book) {
            return self.chess(&e.path, None);
        }
        // The first part of a split file: Join is offered.
        if coxswain_core::split::joins_into(&e.path).is_some() && coxswain_core::zfs::in_snapshot(&e.path).is_none() {
            return self.join_menu(e.path.clone());
        }
        // A list of checksums is checked (in a snapshot too).
        if coxswain_core::checksum::is_list(&e.path) {
            return self.sums_verify(e.path.clone());
        }
        // A file in a snapshot: what changed in it since, in the viewer.
        if coxswain_core::zfs::in_snapshot(&e.path).is_some() {
            let path = e.path.clone();
            return self.later(e.name.clone(), move || Later::Diff(coxswain_core::zfs::diff_file(&path)));
        }
        let dir = self.panel().dir.clone();
        if e.is_exec {
            let mut line = Line::default();
            // By its own name: the shown one may be another's (a name that is no valid text).
            let name = line.word(e.path.file_name().unwrap_or(e.name.as_ref()));
            line.cmd = if cfg!(windows) { name } else { format!("./{name}") };
            self.run = Some(Run::Shell { line, typed: false, dir, wait: true });
            return;
        }
        self.status = Some(match bfs::open_default(&e.path) {
            Ok(()) => t!("status.opened", "name" => e.name),
            Err(err) => t!("status.open_failed", "error" => err),
        });
    }

    /// Into the history of the entry under the cursor (of this folder on `..`): its commits on
    /// this branch, every branch's or those against the upstream (`scope`). In a history, every
    /// branch's and against the upstream switch to that list, and back.
    fn history(&mut self, scope: history::Scope) {
        let p = self.panel();
        let target = match p.current() {
            Some(e) if !e.is_parent() => e.path.clone(),
            _ => p.dir.clone(),
        };
        // Every branch and against the upstream are git's: other systems have one history.
        let base = history::split(&p.dir).map_or_else(|| target.clone(), |at| at.base);
        if scope != history::Scope::Branch && p.git.is_some() && !history::scoped(&base) {
            return self.status = Some(t!("history.all_not_here"));
        }
        if scope != history::Scope::Branch && history::is_history(&p.dir) {
            return match history::switch_scope(&p.dir, &target, scope) {
                Some(to) => self.cd(self.active, to),
                None => self.status = Some(t!("history.all_not_here")),
            };
        }
        if history::is_history(&target) || coxswain_core::archive::split(&target).is_some() || !target.exists() {
            return self.status = Some(t!("history.not_here"));
        }
        if p.git.is_none() {
            return self.status = Some(t!("history.no_repo"));
        }
        let to = history::path_in(&target, scope, None);
        // A Subversion or CVS history is on its server: asked once per server, before anything is sent.
        if let Some(ask) = coxswain_core::wc::ask_first(&target) {
            return self.dialog = Some(Dialog::Server { title: t!("history.ask_server_title"), text: ask.text(), feature: if ask.program == "svn" { "subversion" } else { "cvs" }, server: ask.server, to });
        }
        self.cd(self.active, to);
    }

    /// To the snapshots of the ZFS dataset the folder under the cursor (or this one) is on.
    /// Inside a snapshot: back to the list.
    fn snapshots(&mut self) {
        let p = self.panel();
        if let Some(s) = coxswain_core::zfs::in_snapshot(&p.dir) {
            let live = s.live();
            let to = if live.is_dir() { live } else { s.mountpoint };
            return self.cd(self.active, coxswain_core::zfs::path(&to));
        }
        if virtual_list(&p.dir) || coxswain_core::archive::split(&p.dir).is_some() {
            return self.status = Some(t!("zfs.not_here"));
        }
        let target = match p.current() {
            Some(e) if e.is_dir && !e.is_parent() => e.path.clone(),
            _ => p.dir.clone(),
        };
        if coxswain_core::zfs::dataset_of(&target).is_none() {
            return self.status = Some(t!("zfs.not_zfs", "dir" => target.display()));
        }
        self.cd(self.active, coxswain_core::zfs::path(&target));
    }

    /// To the files of the package the file under the cursor belongs to (FreeBSD).
    fn package(&mut self) {
        let Some(e) = self.panel().current().filter(|e| !e.is_dir) else { return self.status = Some(t!("pkg.not_here")) };
        if virtual_list(&self.panel().dir) || coxswain_core::archive::split(&self.panel().dir).is_some() {
            return self.status = Some(t!("pkg.not_here"));
        }
        // `pkg which` on a thread.
        let (path, name, side) = (e.path.clone(), e.name.clone(), self.active);
        let what = self.action_label(Action::Package);
        self.later(what, move || {
            let has = coxswain_core::bsd::package_of(&path).is_some();
            Later::Package(side, path, name, has)
        });
    }

    /// The user flags of the entry under the cursor, to change in a prompt (FreeBSD, macOS).
    fn flags(&mut self) {
        let Some(e) = self.panel().current().filter(|e| !e.is_parent()) else { return };
        let f = coxswain_core::flags::read(&e.path).filter(|f| !f.user.is_empty());
        let Some(f) = f else { return self.status = Some(t!("flags.not_here")) };
        if !f.can_set {
            return self.status = Some(t!("flags.not_owner", "name" => e.name));
        }
        let names: Vec<&str> = f.user.iter().map(|(n, _)| *n).collect();
        let on: Vec<&str> = f.user.iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
        self.input(&t!("action.flags"), t!("flags.prompt", "names" => names.join(" ")), on.join(" "), Prompt::Flags(e.path));
    }

    /// Properties of the entry under the cursor (of this folder on `..`), read on a thread: a
    /// folder's size is a walk of it.
    fn properties(&mut self) {
        let p = self.panel();
        let path = match p.current() {
            Some(e) if !e.is_parent() => e.path.clone(),
            _ => p.dir.clone(),
        };
        if virtual_list(&path) || coxswain_core::zfs::split(&p.dir).is_some() || !path.exists() {
            // A part of an archive split into parts, inside an archive: which part, by its name.
            if let Some((k, v)) = coxswain_core::facts::part(&path.file_name().unwrap_or_default().to_string_lossy()) {
                return self.status = Some(format!("{k}: {v}"));
            }
            return self.status = Some(t!("tui.props_not_here"));
        }
        let (tx, rx) = mpsc::channel();
        self.status = Some(t!("app.reading_properties"));
        let cfg = self.cfg.preview.clone();
        std::thread::spawn(move || {
            // A video's length, size and tracks too, by ffprobe (`media`).
            let r = bfs::properties(&path).map(|p| coxswain_core::media::with_facts(p, &cfg, &path)).map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.props_rx = Some(rx);
    }

    /// The ZFS footer of a panel: dataset, compression ratio, space; none off ZFS.
    pub fn zfs_line(f: &coxswain_core::zfs::Facts) -> String {
        let size = ui::size;
        if f.quota > 0 {
            t!("zfs.footer_quota", "dataset" => f.dataset, "ratio" => f.compressratio, "used" => size(f.used), "quota" => size(f.quota))
        } else {
            t!("zfs.footer", "dataset" => f.dataset, "ratio" => f.compressratio, "used" => size(f.used), "free" => size(f.available))
        }
    }

    fn goto_prompt(&mut self, side: usize) {
        let cur = self.panels[side].dir.to_string_lossy().into_owned();
        let title = if side == 0 { t!("tui.left_panel") } else { t!("tui.right_panel") };
        self.input(&title, t!("tui.goto"), cur, Prompt::Goto(side));
    }

    /// To the branches or the worktrees of the repository this folder is in.
    fn git_view(&mut self, view: history::View) {
        let p = self.panel();
        // From the branches to the worktrees (and back), and inside a branch.
        let listed = history::split(&p.dir).filter(|at| at.view != history::View::History).map(|at| at.base);
        if listed.is_none() && (history::is_history(&p.dir) || coxswain_core::archive::split(&p.dir).is_some()) {
            return self.status = Some(t!("branches.not_here"));
        }
        let Some(root) = listed.or_else(|| p.git.as_ref().map(|g| g.root.clone())) else { return self.status = Some(t!("branches.no_repo")) };
        self.cd(self.active, history::path_of(&root, view));
    }

    /// The branch under the cursor in the list of branches: asked first, then `git switch`.
    fn switch_branch(&mut self) {
        let p = self.panel();
        let in_list = history::split(&p.dir).is_some_and(|at| at.view == history::View::Branches && at.commit.is_none());
        let Some(e) = p.current().filter(|e| in_list && !e.is_parent()) else {
            return self.status = Some(t!("branches.switch_where", "key" => self.key_label(Action::Branches)));
        };
        let branch = coxswain_core::branches::name_of(&e.name);
        let repo = p.dir.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        let text = t!("branches.switch_text", "branch" => branch, "repo" => repo);
        self.dialog = Some(Dialog::Switch { title: t!("action.switch_branch"), text, dir: p.dir.clone(), entry: e.name.clone() });
    }

    /// Fetch or Pull the repository of the panel's folder (`coxswain_core::remote`), on a
    /// thread: the status line says it contacts the remote, with the tool's progress, and Esc
    /// (or the key again) stops it. The panels and the git line are read again after.
    fn remote_start(&mut self, action: Action) {
        use coxswain_core::remote::{self, Op};
        if let Some(r) = &self.remote {
            r.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            return self.status = Some(t!("media.stopping"));
        }
        let p = self.panel();
        let in_list = history::split(&p.dir).is_some_and(|at| at.view == history::View::Branches && at.commit.is_none());
        if !in_list && (p.git.is_none() || history::is_history(&p.dir)) {
            return self.status = Some(t!("branches.no_repo"));
        }
        let op = if action == Action::Fetch { Op::Fetch } else { Op::Pull };
        let dir = p.dir.clone();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            let at = tx.clone();
            let r = remote::run(&dir, op, &flag, &mut |l| drop(at.send(RemoteMsg::At(l.to_string()))));
            let _ = tx.send(RemoteMsg::Done(r));
        });
        self.remote = Some(RemoteRun { action, line: String::new(), shown: String::new(), stop, rx });
        self.poll_remote();
    }

    /// How far a fetch or pull is, on the status line; when done, what came of it.
    fn poll_remote(&mut self) {
        let Some(r) = &self.remote else { return };
        let what = self.action_label(r.action);
        let Some(r) = &mut self.remote else { return };
        let mut done = None;
        while let Ok(msg) = r.rx.try_recv() {
            match msg {
                RemoteMsg::At(l) => r.line = l,
                RemoteMsg::Done(d) => done = Some(d),
            }
        }
        let Some(done) = done else {
            let tail = if r.stop.load(std::sync::atomic::Ordering::Relaxed) { t!("media.stopping") } else { t!("searchable.stop_key", "key" => "Esc") };
            let mut new = t!("remote.busy", "what" => what);
            if !r.line.is_empty() {
                new = format!("{new} · {}", r.line);
            }
            new = format!("{new} · {tail}");
            if self.status.is_none() || self.status.as_ref() == Some(&r.shown) {
                self.status = Some(new.clone());
            }
            r.shown = new;
            return;
        };
        self.remote = None;
        self.reload();
        match done {
            Ok(said) => self.status = Some(said.lines().next().unwrap_or_default().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => self.status = Some(e.to_string()),
            Err(e) => {
                // The progress line goes: the dialog says what came of it.
                // Our reason is the first line, whole (`failure` would keep only what follows
                // its last colon); the tool's own words under it.
                self.status = None;
                let e = e.to_string();
                let text = match e.split_once('\n') {
                    Some((first, rest)) => format!("{first}\n\n{}:\n{}", t!("dialog.details"), rest.trim()),
                    None => e,
                };
                self.dialog = Some(Dialog::Message { title: what, text });
            }
        }
    }

    /// A name for a new branch: from the branch under the cursor in the list of branches, or
    /// from the current commit.
    fn new_branch(&mut self) {
        let p = self.panel();
        let in_list = history::split(&p.dir).is_some_and(|at| at.view == history::View::Branches && at.commit.is_none());
        if !in_list && (p.git.is_none() || history::is_history(&p.dir)) {
            return self.status = Some(t!("branches.no_repo"));
        }
        let from = p.current().filter(|e| in_list && !e.is_parent()).map(|e| e.name.clone());
        let label = match &from {
            Some(e) => t!("branches.new_from", "branch" => coxswain_core::branches::name_of(e)),
            None => t!("branches.new_here"),
        };
        self.input(&t!("action.new_branch"), label, String::new(), Prompt::NewBranch(p.dir.clone(), from));
    }

    /// Commit, push, pull and the rest: the repository in the user's own git tool. One that
    /// runs in a terminal runs in this one, as F4's editor does; a window of its own is started
    /// beside. The panels are read again after.
    fn git_tool(&mut self) {
        use coxswain_core::handoff;
        let p = self.panel();
        // From the branches and the history too: their repository.
        let dir = history::split(&p.dir).map_or_else(|| p.dir.clone(), |at| at.base);
        let h = match handoff::handoff(&self.cfg.git.tool, self.cfg.terminal.as_deref().unwrap_or_default(), &dir, true) {
            Ok(h) => h,
            Err(e) => return self.status = Some(e),
        };
        self.status = Some(handoff::opened(&h));
        match &h.run {
            handoff::Run::Here(cmd) => self.run = Some(Run::Shell { line: Line::from(cmd.clone()), typed: false, dir: h.root.clone(), wait: false }),
            handoff::Run::Spawn(..) | handoff::Run::Line(_) => {
                if let Err(e) = handoff::spawn(&h) {
                    self.status = Some(e.to_string());
                }
                self.reload();
            }
        }
    }

    /// A chess file full screen: a PGN file's games (at the game of a Find hit's snippet), an EPD or
    /// FEN file's positions.
    #[cfg(feature = "games")]
    fn chess(&mut self, path: &Path, state: Option<String>) {
        // Inside an archive: PGN family files and DhtmlXQ games as they are unpacked, an opening
        // book, positions and Go in memory (`games::in_memory`), the rest (ChessBase, SCID, a
        // locked file, a book or Go file over 64 MB) from a copy.
        let copy;
        let path = if !path.exists() && coxswain_core::archive::split(path).is_some() && !coxswain_core::chess::games::streams(path) {
            match coxswain_core::archive::peek(path) {
                Ok(c) => {
                    copy = c;
                    &copy
                }
                // A game database too large to look at here: unpacked beside the archive, asked
                // first; one unpacked before is opened there.
                Err(e) => match coxswain_core::archive::beside(path) {
                    Some(b) if b.unpacked() => return self.chess(&b.open.clone(), state),
                    Some(b) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let text = t!("chess.beside_ask", "name" => name, "size" => coxswain_core::settings::human(b.bytes), "folder" => b.folder.display());
                        return self.dialog = Some(Dialog::Beside { title: t!("chess.beside_title"), text, beside: Box::new(b) });
                    }
                    None => return self.status = Some(e.to_string()),
                },
            }
        } else {
            path
        };
        // The games preview in blocks, at the state given (`hit_state`).
        self.open_preview_at(path, state.as_deref().unwrap_or_default().as_bytes());
    }

    /// The games module left out of the build: no file opens as games (`modules::on`), so only
    /// a stray call lands here.
    #[cfg(not(feature = "games"))]
    fn chess(&mut self, _: &Path, _: Option<String>) {
        self.status = Some(coxswain_core::modules::not_built("games"));
    }

    /// The git config as git uses it in the panel's folder, read now, full screen. Outside a
    /// repository: the system and global config.
    /// Permissions and dates (`attrs`) of the marked entries, or the one under the cursor.
    fn attrs(&mut self) {
        if self.panel().subject().place != coxswain_core::menu::Place::Disk {
            return self.status = Some(t!("attrs.not_here"));
        }
        let roots = self.panel().targets();
        if roots.is_empty() {
            return self.status = Some(t!("attrs.nothing_marked"));
        }
        let base = self.panel().dir.clone();
        self.dialog = Some(Dialog::Attrs(Box::new(attrs::Viewer::new(roots, base))));
    }

    /// Permissions and dates have been changed: said on the status line, kept for undo.
    fn attrs_done(&mut self, done: Result<coxswain_core::attrs::Applied, String>) {
        let done = match done {
            Ok(d) => d,
            Err(e) => return self.dialog = Some(failure(t!("attrs.failed"), &e)),
        };
        let mut ok = done.summary();
        if !done.record.is_empty() {
            ok += &format!(" · {}", t!("undo.hint", "key" => self.key_label(Action::Undo)));
            self.undo.push(done.record);
        }
        self.after_op(ok, t!("attrs.failed"), done.failed);
    }

    /// One side has been made like the other: said on the status line, kept for undo; the
    /// compare starts again, so the marks show what is left.
    fn sync_done(&mut self, done: Result<coxswain_core::compare::sync::Applied, String>) {
        let done = match done {
            Ok(d) => d,
            Err(e) => return self.dialog = Some(failure(t!("sync.failed"), &e)),
        };
        let mut ok = done.summary();
        if let Some(k) = done.kept_text() {
            ok += &format!(" · {k}");
        }
        if !done.record.is_empty() {
            ok += &format!(" · {}", t!("undo.hint", "key" => self.key_label(Action::Undo)));
            self.undo.push(done.record);
        }
        if let Some(c) = self.panels[0].cmp.clone() {
            self.folders_start(c.f.mode);
            self.folders_lead = Some(ok.clone());
        }
        self.after_op(ok, t!("sync.failed"), done.failed);
    }

    /// Find and replace (`replace`) in `files` (Find's results), else the marked entries, the
    /// one under the cursor or, on `..`, the panel's folder.
    fn replace(&mut self, from_find: Option<(Vec<PathBuf>, String)>) {
        let dir = self.panel().dir.clone();
        if self.panel().subject().place != coxswain_core::menu::Place::Disk && from_find.is_none() {
            return self.status = Some(t!("replace.not_here"));
        }
        let (roots, find, base) = match from_find {
            Some((files, find)) => {
                let base = common_dir(&files).unwrap_or_default();
                (files, find, base)
            }
            None => {
                let t = self.panel().targets();
                (if t.is_empty() { vec![dir.clone()] } else { t }, String::new(), dir)
            }
        };
        if roots.is_empty() {
            return self.status = Some(t!("replace.no_files"));
        }
        self.dialog = Some(Dialog::Replace(Box::new(replace::Viewer::new(roots, base, find))));
    }

    /// A replace has been written: what came of it on the status line, kept for undo.
    fn replaced(&mut self, done: Result<coxswain_core::replace::Applied, String>) {
        let done = match done {
            Ok(d) => d,
            Err(e) => return self.dialog = Some(failure(t!("replace.failed"), &e)),
        };
        let mut ok = done.summary();
        if !done.record.is_empty() {
            ok += &format!(" · {}", t!("undo.hint", "key" => self.key_label(Action::Undo)));
            self.undo.push(done.record);
        }
        self.after_op(ok, t!("replace.failed"), done.failed);
    }

    fn git_config(&mut self) {
        let p = self.panel();
        let dir = history::split(&p.dir).map_or_else(|| p.dir.clone(), |at| at.base);
        let entries = match coxswain_core::git_config::read(&dir) {
            Ok(v) => v,
            Err(e) => return self.dialog = Some(failure(t!("action.git_config"), &e)),
        };
        let repo = coxswain_core::git_config::repo_name(&dir);
        let labels = [self.key_label(Action::Edit), self.key_label(Action::Copy), self.key_label(Action::GitTool)];
        // How a hidden secret is shown: said the first few times one is there.
        let hint = entries.iter().any(|e| e.hidden.is_some()) && coxswain_core::menu::once("git_config_show", &self.cfg);
        let v = git_config::Viewer::new(entries, repo, labels, hint);
        self.dialog = Some(Dialog::GitConfig(Box::new(v)));
    }

    /// *Make PDF searchable* on the PDFs among the marked entries (or the one under the cursor):
    /// asked first, with what it writes, which program runs and what a first run pulls. While
    /// one runs, its key stops it.
    fn searchable_pdf(&mut self) {
        use coxswain_core::searchable;
        if let Some(r) = &self.searchable {
            return self.status = Some(r.halt());
        }
        // A PDF only in the cloud is left out: it is not downloaded to be read.
        let pdfs: Vec<PathBuf> = self.panel().targets().into_iter().filter(|p| searchable::is_pdf(p) && !coxswain_core::cloud::unasked(p) && p.is_file()).collect();
        if pdfs.is_empty() {
            return self.status = Some(t!("searchable.none"));
        }
        // Asking podman for the image can take a moment: on a thread, so keys keep working.
        let (tx, rx) = mpsc::channel();
        let cfg = self.cfg.preview.clone();
        std::thread::spawn(move || {
            let plan = searchable::how(&cfg).map(|how| {
                let what = match pdfs.as_slice() {
                    [one] => {
                        let name = one.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let target = searchable::target(one).file_name().unwrap_or_default().to_string_lossy().into_owned();
                        t!("searchable.confirm_one", "name" => name, "target" => target)
                    }
                    many => t!("searchable.confirm_many", "n" => many.len()),
                };
                format!("{what} {}", searchable::about(&how).0)
            });
            let _ = tx.send((pdfs, plan));
        });
        self.searchable_plan = Some(rx);
    }

    /// *Transcribe speech* on the marked entries (or the one under the cursor): with
    /// transcribing off, how to turn it on; else the question, once the lengths are read.
    fn transcribe(&mut self) {
        let title = t!("action.transcribe");
        if !self.cfg.search.whisper || !self.cfg.search.text {
            let text = t!("whisper.off_tui", "key" => self.key_label(Action::Settings));
            return self.dialog = Some(Dialog::Message { title, text });
        }
        let paths: Vec<PathBuf> = self.panel().targets();
        let (tx, rx) = mpsc::channel();
        let (cfg, rate) = (self.cfg.clone(), self.index.status().transcripts.and_then(|t| t.rate));
        std::thread::spawn(move || {
            let survey = coxswain_core::transcribe::survey(&paths);
            let text = coxswain_core::transcribe::plan_text(&cfg, &survey, rate);
            let _ = tx.send((survey.files, text));
        });
        self.status = Some(t!("common.loading"));
        self.transcribe_plan = Some(rx);
    }

    fn poll_transcribe_plan(&mut self) {
        let Some(rx) = &self.transcribe_plan else { return };
        let Ok((files, text)) = rx.try_recv() else { return };
        self.transcribe_plan = None;
        self.status = None;
        let title = t!("action.transcribe");
        self.dialog = Some(if files.is_empty() { Dialog::Message { title, text: t!("whisper.none") } } else { Dialog::Transcribe { title, text, files } });
    }

    /// The question worked out: the dialog, or what is missing with the key of Settings.
    fn poll_searchable_plan(&mut self) {
        let Some(rx) = &self.searchable_plan else { return };
        let Ok((pdfs, plan)) = rx.try_recv() else { return };
        self.searchable_plan = None;
        let title = t!("action.searchable_pdf");
        self.dialog = Some(match plan {
            Ok(text) => Dialog::Searchable { title, text, pdfs },
            Err(e) => Dialog::Message { title, text: format!("{e}\n\n{}", t!("searchable.settings_key", "key" => self.key_label(Action::Settings))) },
        });
    }

    /// The files of `b` copied out of their archive into its folder, as **F5** copies them (the
    /// job's line, Esc stops it, **Ctrl+Z** undoes it); then the database opens there.
    fn unpack_beside(&mut self, b: coxswain_core::archive::Beside) {
        if self.picker_refuses() {
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&b.folder) {
            return self.status = Some(e.to_string());
        }
        let src = b.missing();
        self.open_after = Some(b.open.clone());
        self.transfer(Transfer::Copy, src, b.folder.clone(), None, None);
        // Not started (another job runs): nothing opens after a later copy.
        if self.job.is_none() {
            self.open_after = None;
        }
    }

    fn searchable_start(&mut self, pdfs: Vec<PathBuf>) {
        use coxswain_core::searchable::{self, Said};
        let cfg = self.cfg.preview.clone();
        self.searchable = Some(runs::Run::start("searchable", Action::SearchablePdf, pdfs, move |pdfs, stop, tell| {
            let made = searchable::run_all(&cfg, pdfs, stop, |i| tell(RunMsg::At(i)), |s| {
                tell(RunMsg::Said(match s {
                    Said::Pulling(l) => runs::pulling(&cfg, searchable::TOOL, l),
                    Said::Line(l) => l.to_string(),
                }))
            });
            made.into_iter().map(|r| r.map(|p| vec![p])).collect()
        }));
        self.poll_searchable();
    }

    fn poll_searchable(&mut self) {
        use coxswain_core::searchable::{How, how};
        if self.poll_run(|app| &mut app.searchable)
            && let Ok(How::Container { image, .. }) = how(&self.cfg.preview)
        {
            runs::used(&image);
        }
    }

    /// *Convert video or audio* (ffmpeg), *Convert or edit pictures* (ImageMagick), *Convert
    /// geodata* (GDAL), *Export 3D model* (OpenSCAD) or *Export from KiCad* (kicad-cli) on the files among the marked entries (or the one under the cursor) it takes: what to make of them,
    /// from a menu. While one runs, the action stops it.
    fn media_menu(&mut self, program: coxswain_core::media::Program) {
        use coxswain_core::media::Op;
        if let Some(r) = &self.media {
            return self.status = Some(r.halt());
        }
        let takes = |p: &PathBuf| Op::menu(program).iter().any(|o| o.takes(p));
        // A file only in the cloud is left out: it is not downloaded to be read.
        let files: Vec<PathBuf> = self.panel().targets().into_iter().filter(|p| takes(p) && !coxswain_core::cloud::unasked(p) && p.is_file()).collect();
        if files.is_empty() {
            return self.status = Some(program.none());
        }
        let items = Op::menu(program)
            .into_iter()
            .enumerate()
            .map(|(i, op)| MenuItem { key: (i + 1).to_string(), label: op.label(), run: MenuRun::Media(op, files.clone()), group: None })
            .collect();
        let action = media_action(program);
        self.dialog = Some(Dialog::Menu { title: self.action_label(action), filter: String::new(), items, cursor: 0, direct: true, feature: media_feature(program), back: None });
    }

    /// *Preview with…* on the file under the cursor: the choices for its kind of file
    /// (`preview_tools`), what each would use, the line that installs its program, and Settings
    /// at Preview tools (where its image is pulled).
    fn preview_with(&mut self) {
        use coxswain_core::preview_tools as pt;
        let Some(kind) = self.panel().current().filter(|e| !e.is_dir).and_then(|e| pt::for_path(&e.path)) else {
            return self.status = Some(t!("ptools.none_here"));
        };
        let Some(r) = pt::row_of(&self.cfg.preview, kind.id) else { return };
        let installed: Vec<String> = r.programs.iter().filter(|p| p.path.is_some()).map(|p| p.version.as_ref().map_or_else(|| p.name.to_string(), |v| format!("{} {v}", p.name))).collect();
        let image = r.images.iter().find(|i| !i.image.is_empty());
        let now = |c: &str| if r.choice == c { format!(" · {}", t!("ptools.current")) } else { String::new() };
        let default = t!("ptools.choice.default", "value" => settings::choice_label("preview_prefer", &self.cfg.preview.prefer));
        let local = format!("{}: {}", t!("ptools.choice.local"), if installed.is_empty() { t!("convert.not_installed", "program" => r.programs.first().map_or("", |p| p.name)) } else { installed.join(", ") });
        let container = match image {
            Some(i) => format!("{}: {} ({})", t!("ptools.choice.container"), coxswain_core::images::short(&i.image).rsplit('/').next().unwrap_or_default(), match (i.pulled, &i.download) {
                (Some(b), _) => t!("settings.image_pulled", "size" => coxswain_core::settings::human(b)),
                (None, Some(d)) => format!("{} ({d})", t!("settings.image_not_pulled")),
                (None, None) => t!("settings.image_not_pulled"),
            }),
            // No image: Container cannot run it, so it is no choice here.
            None => String::new(),
        };
        let mut items: Vec<MenuItem> = [("", default), ("local", local), ("container", container), ("off", t!("ptools.choice.off"))]
            .into_iter()
            .filter(|(_, label)| !label.is_empty())
            .enumerate()
            .map(|(i, (c, label))| MenuItem { key: (i + 1).to_string(), label: format!("{label}{}", now(c)), run: MenuRun::PreviewTool(kind.id, c), group: None })
            .collect();
        if let (true, Some(line)) = (installed.is_empty(), &r.install) {
            items.push(MenuItem { key: "c".into(), label: t!("ptools.menu_copy", "line" => line.as_str()), run: MenuRun::CopyLine(line.clone()), group: None });
        }
        items.push(MenuItem { key: "s".into(), label: t!("ptools.menu_settings"), run: MenuRun::SettingsAt("preview_tools"), group: None });
        let title = format!("{} {}", self.action_label(Action::PreviewWith), r.title);
        self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: true, feature: "preview_tools", back: None });
    }

    /// *Long files: sample or everything…* on the folder under the cursor: *Everything here*,
    /// *Sample here* or *Like the folders above*, each with what it would cost
    /// (`long_files::choices`); the one taken is written into config.toml. The store works the
    /// costs out on a thread, so the panels never wait for it.
    fn long_files(&mut self) {
        let Some(dir) = self.panel().current().filter(|e| e.is_dir && e.name != "..").map(|e| e.path.clone()) else {
            return self.status = Some(t!("long.on_folder"));
        };
        let (index, search) = (self.index.clone(), self.cfg.search.clone());
        let name = dir.file_name().map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let measured = index.status().meaning_ms_per_passage;
            let choices = coxswain_core::long_files::choices(&search, &dir, measured, |r| index.long_files_cost(r, Some(&dir)));
            let _ = tx.send((name, choices));
        });
        self.long_files_plan = Some(rx);
    }

    /// *Long files*' choices, once worked out: the menu.
    fn poll_long_files_plan(&mut self) {
        let Some(rx) = &self.long_files_plan else { return };
        let (name, choices) = match rx.try_recv() {
            Ok(done) => done,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.long_files_plan = None;
                return;
            }
        };
        self.long_files_plan = None;
        // Something else opened meanwhile: the menu is not put over it.
        if self.dialog.is_some() {
            return;
        }
        let items = choices
            .into_iter()
            .enumerate()
            .map(|(i, c)| MenuItem { key: (i + 1).to_string(), label: c.cost.map_or_else(|| c.label.clone(), |w| format!("{}: {w}", c.label)), run: MenuRun::Save(c.changes, name.clone()), group: None })
            .collect();
        let title = format!("{} {name}", self.action_label(Action::LongFiles));
        self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: true, feature: "long_files", back: None });
    }

    /// A choice of *Preview with…* written into config.toml and used at once.
    fn preview_tool(&mut self, kind: &str, choice: &str) {
        let Some(path) = Config::path() else { return self.status = Some(t!("err.no_config_folder")) };
        self.status = Some(match coxswain_core::preview_tools::set_choice(&path, kind, choice) {
            Ok(cfg) => {
                self.cfg = cfg;
                t!("settings.saved", "path" => path.display())
            }
            Err(e) => e,
        });
    }

    /// What to make was chosen: a clip and a size are asked for first, then the question.
    fn media_chose(&mut self, op: coxswain_core::media::Op, files: Vec<PathBuf>) {
        use coxswain_core::media::Op;
        let title = op.label();
        self.dialog = Some(match op {
            Op::Clip { .. } => Dialog::Input { title, label: t!("media.clip_label"), value: "0:00 0:30".into(), prompt: Prompt::Clip(files) },
            Op::Resize(n) => Dialog::Input { title, label: t!("media.resize_label"), value: n.to_string(), prompt: Prompt::Resize(files) },
            _ => return self.media_ask(op, files),
        });
    }

    /// The question, worked out on a thread (asking podman for the image takes a moment).
    fn media_ask(&mut self, op: coxswain_core::media::Op, files: Vec<PathBuf>) {
        use coxswain_core::media;
        // Only the files this choice takes (a bill of materials of a schematic, not a board).
        let files: Vec<PathBuf> = files.into_iter().filter(|p| op.takes(p)).collect();
        if files.is_empty() {
            return self.status = Some(op.program().none());
        }
        let (tx, rx) = mpsc::channel();
        let cfg = self.cfg.preview.clone();
        std::thread::spawn(move || {
            let plan = media::how(&cfg, op.program()).map(|how| format!("{} {}", media::confirm(&op, &files), media::about(&how).0));
            let _ = tx.send((op, files, plan));
        });
        self.media_plan = Some(rx);
    }

    fn poll_media_plan(&mut self) {
        let Some(rx) = &self.media_plan else { return };
        let Ok((op, files, plan)) = rx.try_recv() else { return };
        self.media_plan = None;
        let title = op.label();
        self.dialog = Some(match plan {
            Ok(text) => Dialog::Media { title, text, op, files },
            Err(e) => Dialog::Message { title, text: format!("{e}

{}", t!("searchable.settings_key", "key" => self.key_label(Action::Settings))) },
        });
    }

    fn media_start(&mut self, op: coxswain_core::media::Op, files: Vec<PathBuf>) {
        use coxswain_core::media::{self, Said};
        let cfg = self.cfg.preview.clone();
        self.media = Some(runs::Run::start("media", media_action(op.program()), files, move |files, stop, tell| {
            let made = media::run_all(&cfg, &op, files, stop, |i| tell(RunMsg::At(i)), |s| {
                tell(RunMsg::Said(match s {
                    Said::Pulling(l) => runs::pulling(&cfg, op.program().tool(), l),
                    Said::Percent(p) => format!("{p} %"),
                    Said::Line(l) => l.to_string(),
                }))
            });
            made.into_iter().map(|r| r.map(|p| vec![p])).collect()
        }));
        self.poll_media();
    }

    fn poll_media(&mut self) {
        self.poll_run(|app| &mut app.media);
    }

    /// Make checksums: the algorithm from a menu, for the marked entries (or the one under the
    /// cursor). Its key again while checksums are made or checked stops them.
    fn sums_menu(&mut self) {
        use coxswain_core::checksum::Algo;
        if let Some(w) = &self.work {
            w.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            return self.status = Some(t!("media.stopping"));
        }
        if self.panel().subject().place != coxswain_core::menu::Place::Disk {
            return self.status = Some(t!("sums.not_here"));
        }
        let files = self.panel().targets();
        if files.is_empty() {
            return self.status = Some(t!("sums.nothing"));
        }
        let dir = self.panel().dir.clone();
        let items = Algo::ALL
            .into_iter()
            .enumerate()
            .map(|(i, a)| MenuItem { key: (i + 1).to_string(), label: t!("sums.algo", "algo" => a.name(), "file" => coxswain_core::checksum::target(&dir, a).file_name().unwrap_or_default().to_string_lossy()), run: MenuRun::Sums(a, files.clone()), group: None })
            .collect();
        self.dialog = Some(Dialog::Menu { title: self.action_label(Action::MakeChecksums), filter: String::new(), items, cursor: 0, direct: true, feature: "checksums", back: None });
    }

    fn work_start(&mut self, action: Action, run: impl FnOnce(&std::sync::atomic::AtomicBool, &dyn Fn(&coxswain_core::checksum::Progress)) -> WorkMsg + Send + 'static) {
        if self.work.is_some() {
            return self.status = Some(t!("sums.busy_already"));
        }
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            let at = tx.clone();
            // A message every megabyte would flood the loop: one a tenth of a second.
            let last = std::sync::Mutex::new(Instant::now() - Duration::from_secs(1));
            let msg = run(&flag, &|p| {
                let mut l = last.lock().unwrap();
                if l.elapsed() >= Duration::from_millis(100) {
                    *l = Instant::now();
                    let _ = at.send(WorkMsg::At(p.clone()));
                }
            });
            let _ = tx.send(msg);
        });
        self.work = Some(Work { action, progress: Default::default(), shown: String::new(), stop, rx });
        self.poll_work();
    }

    /// *Pause background reading*: for how long, or going on when it is paused; `back` is what the
    /// menu was opened on.
    pub(crate) fn pause_menu(&mut self, back: Option<Box<Dialog>>) {
        use coxswain_core::gentle::pause::{self, For};
        let paused = self.index.status().by_hand;
        let resume = paused.map(|_| (t!("reading.resume"), None));
        let items = resume
            .into_iter()
            .chain(For::ALL.map(|f| (f.label(), Some(f))))
            .enumerate()
            .map(|(i, (label, f))| MenuItem { key: (i + 1).to_string(), label, run: MenuRun::PauseReading(f), group: None })
            .collect();
        let title = paused.map_or_else(|| self.action_label(Action::PauseReading), pause::text);
        self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: true, feature: "idle_reading", back });
    }

    pub(crate) fn pause_reading(&mut self, how: Option<coxswain_core::gentle::pause::For>) {
        let until = how.map(|f| f.until());
        self.status = Some(match self.index.pause_reading(until) {
            Ok(()) => until.map_or_else(|| t!("reading.goes_on"), coxswain_core::gentle::pause::text),
            Err(e) => e.to_string(),
        });
    }

    /// Split the file under the cursor: the size of the parts from a menu, or typed.
    fn split_menu(&mut self) {
        if let Some(w) = &self.work {
            w.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            return self.status = Some(t!("media.stopping"));
        }
        let Some(e) = self.panel().current().filter(|e| !e.is_dir && !e.is_parent()) else {
            return self.status = Some(t!("split.no_file"));
        };
        if self.panel().subject().place != coxswain_core::menu::Place::Disk {
            return self.status = Some(t!("sums.not_here"));
        }
        let mut items: Vec<MenuItem> = coxswain_core::split::PRESETS
            .iter()
            .enumerate()
            .map(|(i, (size, id))| MenuItem { key: (i + 1).to_string(), label: t!(&format!("split.size.{id}")), run: MenuRun::Split(e.path.clone(), Some(*size)), group: None })
            .collect();
        items.push(MenuItem { key: (items.len() + 1).to_string(), label: t!("split.size.other"), run: MenuRun::Split(e.path.clone(), None), group: None });
        let title = format!("{} {}", self.action_label(Action::SplitFile), e.name);
        self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: true, feature: "split_and_join", back: None });
    }

    fn split_start(&mut self, file: PathBuf, size: u64) {
        self.work_start(Action::SplitFile, move |stop, at| WorkMsg::Split(coxswain_core::split::split(&file, size, stop, at)));
    }

    /// Join the parts from `first` on: asked first, and again before a file of that name is
    /// replaced.
    fn join_menu(&mut self, first: PathBuf) {
        let Some(target) = coxswain_core::split::joins_into(&first) else { return };
        let n = coxswain_core::split::parts_of(&first).len();
        let name = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let there = std::fs::symlink_metadata(&target).is_ok();
        let label = if there { t!("split.replace", "name" => &name) } else { tn!("split.join_into", n, "name" => &name) };
        let items = vec![MenuItem { key: "1".into(), label, run: MenuRun::Join(first, there), group: None }];
        self.dialog = Some(Dialog::Menu { title: self.action_label(Action::JoinParts), filter: String::new(), items, cursor: 0, direct: true, feature: "split_and_join", back: None });
    }

    fn join_start(&mut self, first: PathBuf, replace: bool) {
        self.work_start(Action::JoinParts, move |stop, at| WorkMsg::Joined(coxswain_core::split::join(&first, replace, stop, at)));
    }

    fn sums_make(&mut self, algo: coxswain_core::checksum::Algo, files: Vec<PathBuf>) {
        let dir = self.panel().dir.clone();
        self.work_start(Action::MakeChecksums, move |stop, at| WorkMsg::Made(coxswain_core::checksum::make(&dir, &files, algo, stop, at)));
    }

    fn sums_verify(&mut self, list: PathBuf) {
        self.work_start(Action::VerifyChecksums, move |stop, at| {
            let r = coxswain_core::checksum::verify(&list, stop, at);
            WorkMsg::Checked(list, r)
        });
    }

    /// How far checksums are, on the status line; when done, what came of them.
    fn poll_work(&mut self) {
        use coxswain_core::checksum::{self, State};
        let Some(w) = &self.work else { return };
        let key = match self.key_label(w.action) {
            "" => format!("{} → {}", self.key_label(Action::Menu), self.action_label(w.action)),
            k => k.to_string(),
        };
        let what = self.action_label(w.action);
        let Some(w) = &mut self.work else { return };
        let mut done = None;
        while let Ok(msg) = w.rx.try_recv() {
            match msg {
                WorkMsg::At(p) => w.progress = p,
                m => done = Some(m),
            }
        }
        let Some(done) = done else {
            let stopping = w.stop.load(std::sync::atomic::Ordering::Relaxed);
            let tail = if stopping { t!("media.stopping") } else { t!("searchable.stop_key", "key" => key) };
            let new = format!("{} · {tail}", w.progress.line(&what));
            if self.status.is_none() || self.status.as_ref() == Some(&w.shown) {
                self.status = Some(new.clone());
            }
            w.shown = new;
            return;
        };
        self.work = None;
        match done {
            WorkMsg::Made(Ok(m)) => {
                self.reload();
                self.status = Some(tn!("sums.made", m.files, "name" => m.path.file_name().unwrap_or_default().to_string_lossy()));
            }
            WorkMsg::Made(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => self.status = Some(t!("sums.stopped")),
            WorkMsg::Split(Ok(s)) => {
                self.reload();
                let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.status = Some(tn!("split.done", s.parts.len(), "sums" => name(&s.sums)));
            }
            WorkMsg::Joined(Ok(j)) => {
                self.reload();
                let name = j.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                match j.matches {
                    Some(false) => {
                        self.status = None;
                        self.dialog = Some(Dialog::Message { title: self.action_label(Action::JoinParts), text: t!("split.mismatch", "name" => name) });
                    }
                    Some(true) => self.status = Some(t!("split.joined_ok", "name" => name)),
                    None => self.status = Some(t!("split.joined", "name" => name)),
                }
            }
            WorkMsg::Split(Err(e)) | WorkMsg::Joined(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => self.status = Some(t!("split.stopped")),
            WorkMsg::Split(Err(e)) => {
                self.status = None;
                self.dialog = Some(failure(t!("split.split_failed"), &e.to_string()));
            }
            WorkMsg::Joined(Err(e)) => {
                self.status = None;
                self.dialog = Some(failure(t!("split.join_failed"), &e.to_string()));
            }
            WorkMsg::Made(Err(e)) => {
                self.status = None;
                self.dialog = Some(failure(t!("sums.make_failed"), &e.to_string()));
            }
            WorkMsg::Checked(_, Err(e)) => {
                self.status = None;
                self.dialog = Some(failure(t!("sums.verify_failed"), &e.to_string()));
            }
            WorkMsg::Checked(list, Ok((all, stopped))) => {
                // The entries of the list's folder that hold a changed or unreadable file are
                // marked, in each panel that shows that folder.
                let dir = list.parent().unwrap_or(Path::new("")).to_path_buf();
                let bad: HashSet<PathBuf> = all
                    .iter()
                    .filter(|c| matches!(c.state, State::Changed | State::Unreadable(_)))
                    .filter_map(|c| c.path.strip_prefix(&dir).ok()?.components().next().map(|f| dir.join(f)))
                    .collect();
                for p in self.panels.iter_mut().filter(|p| p.dir == dir) {
                    p.clear_marks();
                    for i in 0..p.entries.len() {
                        if bad.contains(&*p.entries[i].path_in(&p.dir)) {
                            p.toggle_mark(i);
                        }
                    }
                }
                const SHOWN: usize = 30;
                let problems: Vec<String> = all.iter().filter(|c| c.state != State::Ok).map(|c| format!("{}: {}", c.name, checksum::word(&c.state))).collect();
                let mut text = checksum::summary(&all, stopped);
                if !bad.is_empty() {
                    text = format!("{text}\n{}", t!("sums.marked"));
                }
                if !problems.is_empty() {
                    text.push_str("\n\n");
                    text.push_str(&problems.iter().take(SHOWN).cloned().collect::<Vec<_>>().join("\n"));
                    if problems.len() > SHOWN {
                        text = format!("{text}\n{}", tn!("sums.more", problems.len() - SHOWN));
                    }
                }
                self.status = None;
                let name = list.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.dialog = Some(Dialog::Message { title: t!("sums.verify_title", "name" => name), text });
            }
            WorkMsg::At(_) => {}
        }
    }

    /// *Build PDF of AsciiDoc* (`adoc`) or *Export draw.io diagram* on the files among the
    /// marked entries (or the one under the cursor) it takes; a diagram's format is picked from
    /// a menu first. While one runs, either action stops it.
    fn export_menu(&mut self, adoc: bool) {
        use coxswain_core::export::{self, Op};
        if let Some(r) = &self.export {
            return self.status = Some(r.halt());
        }
        let takes = |p: &PathBuf| if adoc { export::is_adoc(p) } else { export::is_drawio(p) };
        // A file only in the cloud is left out: it is not downloaded to be read.
        let files: Vec<PathBuf> = self.panel().targets().into_iter().filter(|p| takes(p) && !coxswain_core::cloud::unasked(p) && p.is_file()).collect();
        if files.is_empty() {
            return self.status = Some(t!(if adoc { "export.none_adoc" } else { "export.none_drawio" }));
        }
        if adoc {
            return self.export_ask(Op::AdocPdf, files);
        }
        let items = Op::DRAWIO
            .into_iter()
            .enumerate()
            .map(|(i, op)| MenuItem { key: (i + 1).to_string(), label: op.label(), run: MenuRun::Export(op, files.clone()), group: None })
            .collect();
        self.dialog = Some(Dialog::Menu { title: self.action_label(Action::DrawioExport), filter: String::new(), items, cursor: 0, direct: true, feature: "drawio_export", back: None });
    }

    /// The question, worked out on a thread (asking podman for the image takes a moment).
    fn export_ask(&mut self, op: coxswain_core::export::Op, files: Vec<PathBuf>) {
        use coxswain_core::export;
        let (tx, rx) = mpsc::channel();
        let cfg = self.cfg.preview.clone();
        std::thread::spawn(move || {
            let plan = export::how(&cfg, op.tool()).map(|how| format!("{} {}", export::confirm(op, &files), export::about(&how).0));
            let _ = tx.send((op, files, plan));
        });
        self.export_plan = Some(rx);
    }

    fn poll_export_plan(&mut self) {
        let Some(rx) = &self.export_plan else { return };
        let Ok((op, files, plan)) = rx.try_recv() else { return };
        self.export_plan = None;
        let title = self.action_label(export_action(op));
        self.dialog = Some(match plan {
            Ok(text) => Dialog::Export { title, text, op, files },
            Err(e) => Dialog::Message { title, text: format!("{e}\n\n{}", t!("searchable.settings_key", "key" => self.key_label(Action::Settings))) },
        });
    }

    fn export_start(&mut self, op: coxswain_core::export::Op, files: Vec<PathBuf>) {
        use coxswain_core::export::{self, Said};
        let cfg = self.cfg.preview.clone();
        self.export = Some(runs::Run::start("export", export_action(op), files, move |files, stop, tell| {
            export::run_all(&cfg, op, files, stop, |i| tell(RunMsg::At(i)), |s| {
                tell(RunMsg::Said(match s {
                    Said::Pulling(l) => runs::pulling(&cfg, op.tool(), l),
                    Said::Line(l) => l.to_string(),
                }))
            })
        }));
        self.poll_export();
    }

    fn poll_export(&mut self) {
        use coxswain_core::export::{How, Op, how};
        let Some(action) = self.export.as_ref().map(|r| r.action) else { return };
        // Every draw.io format has one tool.
        let op = if action == Action::AdocPdf { Op::AdocPdf } else { Op::DRAWIO[0] };
        if self.poll_run(|app| &mut app.export)
            && let Ok(How::Container { image, .. }) = how(&self.cfg.preview, op.tool())
        {
            runs::used(&image);
        }
    }

    /// Space on the folder under the cursor, else the panel's: walked now, full screen.
    fn space_view(&mut self) {
        let p = self.panel();
        if coxswain_core::archive::split(&p.dir).is_some() || history::split(&p.dir).is_some() || history::is_history(&p.dir) {
            return self.status = Some(t!("space.not_here"));
        }
        let dir = p.current().filter(|e| e.is_dir && !e.is_parent() && p.marked.is_empty()).map_or_else(|| p.dir.clone(), |e| e.path.clone());
        let labels = [Action::View, Action::Edit, Action::Delete, Action::Refresh].map(|a| self.key_label(a).to_string());
        self.dialog = Some(Dialog::Space(Box::new(space::Viewer::new(dir, labels))));
    }

    /// What git said, on the status line; when it refused, in a dialog under `title` (what could
    /// not be done), as it can be long.
    fn git_said(&mut self, title: String, r: std::io::Result<String>) {
        // Listed again first: a list of branches says it is busy meanwhile, which would hide this.
        self.reload();
        match r {
            Ok(said) => self.status = Some(said.lines().next().unwrap_or_default().to_string()),
            Err(e) => self.dialog = Some(failure(title, &e.to_string())),
        }
    }

    /// `file` in the editor at `line`: config.toml at `[keys]` (Settings) or `[[user_menu]]` (F2).
    /// Pick mode: whether to stop here, the status line saying a picker only chooses.
    fn picker_refuses(&mut self) -> bool {
        let yes = self.pick.is_some();
        if yes {
            self.status = Some(t!("pick.refused"));
        }
        yes
    }

    pub fn edit_at(&mut self, file: &Path, line: usize) {
        if self.picker_refuses() {
            return;
        }
        let Some(editor) = self.editor() else { return self.edit_here(file, Some(line), None) };
        if let Some(prog) = editor_missing(&editor) {
            return self.status = Some(t!("edit.not_found", "name" => prog));
        }
        let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
        self.run = Some(Run::Shell { line: config::edit_command(&editor, file, Some(line)), typed: false, dir, wait: false });
    }

    /// View, edit (in the editor set, else the built-in one) or edit here (the built-in one).
    /// A file of a module that is off is shown as text: the first time for that module, the
    /// status line says which module would show it and where to turn it on.
    /// Said in the built-in viewer when it opened, so the viewer does not hide it.
    fn module_off(&mut self, m: &coxswain_core::modules::Module) {
        let Some(text) = coxswain_core::modules::notice_once(m, self.key_label(Action::Settings)) else { return };
        match self.dialog.take() {
            Some(Dialog::View { v, back }) => self.dialog = Some(Dialog::View { v: Box::new((*v).saying(text)), back }),
            other => {
                self.dialog = other;
                self.status = Some(text);
            }
        }
    }

    fn view_or_edit(&mut self, a: Action, file: &Path) {
        if a == Action::View && self.cfg.viewer.is_none() {
            return self.view_in(file, None);
        }
        let prog = match a {
            Action::View => self.cfg.viewer.clone().unwrap_or_else(pager),
            _ => match self.editor().filter(|_| a == Action::Edit) {
                Some(editor) => editor,
                None => return self.edit_here(file, None, None),
            },
        };
        // Said in the status line: the shell's own "not found" would flash by unread.
        if a == Action::Edit && let Some(prog) = editor_missing(&prog) {
            return self.status = Some(t!("edit.not_found", "name" => prog));
        }
        self.run_on(&prog, file);
    }

    /// Shift+F2: the two marked files compared, else the file under the cursor with the one under
    /// the other panel's; the left panel's on the left.
    fn compare_files(&mut self) {
        let p = self.panel();
        let marked: Vec<PathBuf> = p.marked_entries().into_iter().filter(|e| !e.is_dir).map(|e| e.path).collect();
        let pair = if marked.len() == 2 {
            Some((marked[0].clone(), marked[1].clone()))
        } else {
            let file = |i: usize| self.panels[i].current().filter(|e| !e.is_dir && !e.is_parent()).map(|e| e.path.clone());
            file(0).zip(file(1))
        };
        let Some((a, b)) = pair else { return self.status = Some(t!("compare.pick_two")) };
        // Only files on the disk: a file inside an archive or a history is copied out first.
        if [&a, &b].iter().any(|f| f.parent().is_some_and(|d| coxswain_core::archive::split(d).is_some()) || history::is_history(f)) {
            return self.status = Some(t!("compare.not_here"));
        }
        self.dialog = Some(Dialog::Compare(Box::new(compare::Viewer::open(&a, &b))));
    }

    /// Ctrl+F2: the left panel's folder compared with the right one's; while a compare is on,
    /// its menu.
    fn compare_folders(&mut self) {
        use coxswain_core::compare::folders::Mode;
        let Some(c) = self.panels[0].cmp.clone() else { return self.folders_start(Mode::Quick) };
        let item = |key: &str, label: String, run| MenuItem { key: key.into(), label, run: MenuRun::Folders(run), group: None };
        let other = if c.f.mode == Mode::Quick { Mode::Content } else { Mode::Quick };
        let items = vec![
            item("1", t!("compare.mark_differences"), FoldersRun::Mark),
            item("2", t!(if c.diff_only { "compare.show_all" } else { "compare.differences_only" }), FoldersRun::DiffOnly),
            item("3", t!(if other == Mode::Content { "compare.by_content" } else { "compare.by_size_date" }), FoldersRun::Again(other)),
            item("4", t!("compare.stop_comparing"), FoldersRun::Stop),
            item("5", t!("compare.make_right"), FoldersRun::Make(1)),
            item("6", t!("compare.make_left"), FoldersRun::Make(0)),
        ];
        self.dialog = Some(Dialog::Menu { title: self.action_label(Action::CompareFolders), filter: String::new(), items, cursor: 0, direct: true, feature: "compare_folders", back: None });
    }

    fn folders_start(&mut self, mode: coxswain_core::compare::folders::Mode) {
        let f = Arc::new(coxswain_core::compare::folders::Folders::open(&self.panels[0].dir, &self.panels[1].dir, mode));
        let diff_only = self.panels[0].cmp.as_ref().is_some_and(|c| c.diff_only);
        for side in 0..2 {
            self.panels[side].cmp = Some(Cmp { f: f.clone(), side, diff_only });
        }
        self.folders_said = false;
        self.folders_lead = None;
        self.status = Some(t!("compare.comparing", "n" => 0));
    }

    fn folders_run(&mut self, r: FoldersRun) {
        let Some(c) = self.panels[0].cmp.clone() else { return };
        match r {
            FoldersRun::Mark => {
                let mut n = 0;
                for side in 0..2 {
                    let p = &mut self.panels[side];
                    let ahead: Vec<usize> = (0..p.entries.len()).filter(|&i| !p.entries[i].is_parent() && c.f.state(side, &p.entries[i].path_in(&p.dir)).is_some_and(|s| s.ahead(side))).collect();
                    for i in ahead {
                        if !p.marked.contains(&*p.entries[i].path_in(&p.dir)) {
                            p.toggle_mark(i);
                            n += 1;
                        }
                    }
                }
                self.status = Some(tn!("compare.marked", n));
            }
            FoldersRun::DiffOnly => {
                for p in &mut self.panels {
                    if let Some(c) = &mut p.cmp {
                        c.diff_only = !c.diff_only;
                    }
                }
                self.reload();
                // The summary stays on the status line: the key that chose this took it away.
                let found = c.f.found();
                if found.done {
                    self.status = Some(found.error.clone().unwrap_or_else(|| found.summary()));
                }
            }
            FoldersRun::Again(mode) => self.folders_start(mode),
            FoldersRun::Make(to) => {
                let (from, dest) = (c.f.roots[1 - to].clone(), c.f.roots[to].clone());
                if let Err(e) = coxswain_core::compare::sync::check(&from, &dest) {
                    return self.status = Some(e);
                }
                let undo = self.key_label(Action::Undo);
                self.dialog = Some(Dialog::Sync(Box::new(sync::Viewer::new(from, dest, c.f.mode, undo.to_string()))));
            }
            FoldersRun::Stop => {
                c.f.stop();
                let all = c.diff_only;
                for p in &mut self.panels {
                    p.cmp = None;
                }
                if all {
                    self.reload();
                }
                self.status = Some(t!("compare.stopped_comparing"));
            }
        }
    }

    /// How far Compare folders is.
    fn poll_folders(&mut self) {
        let Some(c) = self.panels[0].cmp.clone() else { return };
        if self.folders_said {
            return;
        }
        let found = c.f.found();
        let lead = |s: String| match &self.folders_lead {
            Some(l) => format!("{l} · {s}"),
            None => s,
        };
        if found.done {
            let line = lead(found.error.clone().unwrap_or_else(|| found.summary()));
            drop(found);
            self.folders_said = true;
            self.status = Some(line);
            if c.diff_only {
                self.reload();
            }
        } else {
            drop(found);
            self.status = Some(lead(t!("compare.comparing", "n" => coxswain_core::settings::count(c.f.seen.load(std::sync::atomic::Ordering::Relaxed) as usize))));
        }
    }

    /// `file` in the built-in editor, at `line` (from 1); `back` is shown again when it closes.
    fn edit_here(&mut self, file: &Path, line: Option<usize>, back: Option<Box<Dialog>>) {
        if self.picker_refuses() {
            return;
        }
        match editor::Editor::open(file) {
            Ok(e) => {
                let mut e = e.git_keys(self.key_label(Action::Blame), self.key_label(Action::LineHistory));
                if let Some(n) = line {
                    e.buf.go_to(n);
                }
                self.dialog = Some(Dialog::Edit { e: Box::new(e), back });
            }
            Err(err) => {
                self.status = Some(format!("{}: {err}", file.display()));
                self.dialog = back.map(|b| *b);
            }
        }
    }

    /// F3 on `of`, shown as `copy`, the text made of it: in the built-in viewer titled with
    /// `of`'s name and `kind`, its format (never "plain text").
    fn view_copy(&mut self, copy: &Path, of: &Path, kind: String) {
        if self.cfg.viewer.is_some() {
            return self.view_or_edit(Action::View, copy);
        }
        let labels = [self.key_label(Action::Edit), self.key_label(Action::View)];
        match viewer::Viewer::open(copy, labels) {
            Ok(v) => self.dialog = Some(Dialog::View { v: Box::new(v.made_of(of, kind)), back: None }),
            Err(e) => self.status = Some(format!("{}: {e}", copy.display())),
        }
    }

    /// `file` in the built-in viewer; `back` is shown again when it closes.
    fn view_in(&mut self, file: &Path, back: Option<Box<Dialog>>) {
        let labels = [self.key_label(Action::Edit), self.key_label(Action::View)];
        match viewer::Viewer::open(file, labels) {
            Ok(v) => self.show_viewer(v, back),
            Err(e) => {
                self.status = Some(format!("{}: {e}", file.display()));
                self.dialog = back.map(|b| *b);
            }
        }
    }

    /// The built-in viewer on screen, `back` shown again after it.
    fn show_viewer(&mut self, v: viewer::Viewer, back: Option<Box<Dialog>>) {
        // What the log keys do is not guessed: said the first few times a log is viewed.
        let v = if v.is_log() && coxswain_core::menu::once("viewer_log", &self.cfg) { v.saying(t!("viewer.log_hint")) } else { v };
        let v = v.git_keys(self.key_label(Action::Blame), self.key_label(Action::LineHistory));
        self.dialog = Some(Dialog::View { v: Box::new(v), back });
    }

    /// F3 on a text, a log or a file of bytes (`Session::Text`): the built-in viewer draws the
    /// session, unless `viewer` names a program of the user's.
    fn text_view(&mut self, e: PathBuf, session: coxswain_core::preview::text::TextFile) {
        if self.cfg.viewer.is_some() {
            return self.view_or_edit(Action::View, &e);
        }
        let labels = [self.key_label(Action::Edit), self.key_label(Action::View)];
        self.show_viewer(viewer::Viewer::session(&e, session, labels), None);
    }

    /// A viewer's source (F3 in the BOM or provenance viewer): in the viewer, `back` shown
    /// again after it.
    fn source(&mut self, file: &Path, back: Dialog) {
        // Inside an archive: its text as it is unpacked, in the built-in viewer (no copy).
        if !file.exists() && coxswain_core::archive::split(file).is_some() {
            let labels = [self.key_label(Action::Edit), self.key_label(Action::View)];
            return match coxswain_core::archive::head(file, viewer::PLAIN_OVER) {
                Ok((bytes, more)) => self.dialog = Some(Dialog::View { v: Box::new(viewer::Viewer::bytes(file, &bytes, more, labels)), back: Some(Box::new(back)) }),
                Err(e) => {
                    self.status = Some(e.to_string());
                    self.dialog = Some(back);
                }
            };
        }
        match self.cfg.viewer.clone() {
            Some(prog) => {
                self.run_on(&prog, file);
                self.dialog = Some(back);
            }
            None => self.view_in(file, Some(Box::new(back))),
        }
    }

    /// `prog` run on `file`, in the file's folder, with the panels hidden meanwhile.
    fn run_on(&mut self, prog: &str, file: &Path) {
        if self.picker_refuses() {
            return;
        }
        let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut line = Line::default();
        line.cmd = format!("{prog} {}", line.word(file));
        self.run = Some(Run::Shell { line, typed: false, dir, wait: false });
    }

    /// The editor F4 starts: `editor`, else `$VISUAL`, else `$EDITOR`; `None` for the built-in one.
    fn editor(&self) -> Option<String> {
        let env = |v: &str| std::env::var(v).ok().filter(|s| !s.is_empty());
        self.cfg.editor.clone().or_else(|| env("VISUAL")).or_else(|| env("EDITOR"))
    }

    /// F2's last entry: config.toml in the editor at `[[user_menu]]`, an example there first.
    fn add_user(&mut self) {
        match coxswain_core::user_menu::prepare() {
            Ok((path, line)) => self.edit_at(&path, line),
            Err(e) => self.status = Some(e),
        }
    }

    fn run_cmdline(&mut self) {
        let cmd = std::mem::take(&mut self.cmdline);
        if self.pick.is_some() {
            return self.status = Some(t!("pick.refused"));
        }
        let t = cmd.trim();
        // `cd` has to change our own directory, so it is built in.
        if t == "cd" || t.starts_with("cd ") {
            let arg = t[2..].trim().trim_matches(['"', '\'']);
            let target = if arg.is_empty() { coxswain_core::dirs::home_dir().unwrap_or_default() } else { resolve(&self.panel().dir, arg) };
            if target.is_dir() {
                self.cd(self.active, coxswain_core::fs::canonical(&target).unwrap_or(target));
            } else {
                self.status = Some(t!("status.no_dir", "dir" => arg));
            }
            return;
        }
        self.run = Some(Run::Shell { line: Line::from(cmd), typed: true, dir: self.panel().dir.clone(), wait: false });
    }

    /// The cloud stores in panel `side` (`storage`); with none named, the status line says how to
    /// name one.
    fn open_storage(&mut self, side: usize) {
        match coxswain_core::storage::path() {
            Some(p) if !self.cfg.storage.stores.is_empty() => self.cd(side, p),
            Some(_) => self.status = Some(t!("storage.none")),
            None => self.status = Some(t!("storage.no_home")),
        }
    }

    /// An object in a cloud store, fetched on a thread (to `[storage] preview_mb`) and viewed as
    /// F3 does once it is here; the keys go on meanwhile.
    fn storage_view(&mut self, path: &Path) {
        if self.storage_rx.is_some() {
            return self.status = Some(t!("status.busy", "what" => Self::describe(std::slice::from_ref(&path.to_path_buf()))));
        }
        let (tx, rx) = mpsc::channel();
        let p = path.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(coxswain_core::storage::peek(&p));
        });
        self.storage_rx = Some(rx);
        self.status = Some(t!("status.busy", "what" => Self::describe(std::slice::from_ref(&path.to_path_buf()))));
    }

    /// The bin in panel `side`; on a Mac without Full Disk Access, in Finder (the notice says
    /// why).
    fn open_bin(&mut self, side: usize) {
        // Whether it can be listed here, its folders not measured: that is for the sidebar's row.
        if coxswain_core::bin::list().is_err() {
            self.status = Some(match coxswain_core::bin::run_finder(false) {
                Ok(()) => t!("bin.in_finder"),
                Err(e) => e,
            });
            return;
        }
        self.cd(side, coxswain_core::bin::path().unwrap_or_default());
    }

    /// Restore, delete for good or empty the bin, asked first: how many, their size, and that
    /// it cannot be undone.
    fn ask_bin(&mut self, op: coxswain_core::bin::Op) {
        use coxswain_core::bin::Op;
        if op != Op::Empty && !coxswain_core::bin::is_bin(&self.panel().dir) {
            return self.status = Some(t!("bin.not_here"));
        }
        if op == Op::Restore && !coxswain_core::bin::restores() {
            return self.status = Some(t!("bin.no_restore"));
        }
        let paths = if op == Op::Empty { vec![] } else { self.panel().targets() };
        if op != Op::Empty && paths.is_empty() {
            return;
        }
        let Some((text, asked)) = coxswain_core::bin::question(op, &paths) else { return self.status = Some(t!("bin.empty")) };
        let title = Action::from_bin(op).label();
        self.dialog = Some(Dialog::Bin { title, text, op, paths, free_name: false, asked });
    }

    // ponytail: on the UI thread; a bin of many gigabytes deletes for seconds. On a job thread if
    // that is felt.
    fn bin_run(&mut self, op: coxswain_core::bin::Op, paths: Vec<PathBuf>, free_name: bool, asked: coxswain_core::bin::Asked) {
        use coxswain_core::bin::Op;
        let r = match op {
            Op::Restore => coxswain_core::bin::restore(&paths, free_name, &asked),
            Op::Delete => coxswain_core::bin::delete(&paths, &asked),
            Op::Empty => coxswain_core::bin::empty(&asked),
        };
        self.status = Some(match op {
            Op::Restore => t!("bin.restored", "what" => coxswain_core::tn!("items", r.done)),
            Op::Delete => t!("bin.deleted", "what" => coxswain_core::tn!("items", r.done)),
            Op::Empty => t!("bin.emptied"),
        });
        self.reload();
        if !r.failed.is_empty() {
            self.dialog = Some(failure(t!("bin.failed"), &r.failed.join("\n")));
        } else if !r.taken.is_empty() {
            let what = if r.taken.len() == 1 { r.taken[0].file_name().unwrap_or_default().to_string_lossy().into_owned() } else { coxswain_core::tn!("items", r.taken.len()) };
            self.dialog = Some(Dialog::Bin { title: Action::BinRestore.label(), text: t!("bin.taken", "what" => what), op: Op::Restore, paths: r.taken, free_name: true, asked });
        }
    }

    /// Delete `paths` (in the panel's folder, or Space's file), asking first as the settings say.
    fn ask_delete(&mut self, paths: Vec<PathBuf>, forever: bool) {
        if paths.is_empty() {
            return;
        }
        // On a disk that does not answer, whether the folder is in an archive is not asked for
        // a put, which would hang the keys: the put refuses and says why.
        // By a name in it: the folder itself may be a link to that disk.
        let dir = &self.panel().dir;
        let inside = if !forever && bfs::silent_disk(&dir.join("x")).is_some() { None } else { coxswain_core::archive::split(dir) };
        let plan = bfs::delete_plan(&paths, forever, inside.is_some());
        if self.cfg.confirm_delete || plan.must_confirm {
            let archive = inside.map(|(a, _)| a.file_name().unwrap_or_default().to_string_lossy().into_owned()).unwrap_or_default();
            let text = t!(plan.question, "what" => Self::describe(&paths), "archive" => archive);
            self.dialog = Some(Dialog::Confirm { title: t!("dialog.delete"), text, paths, forever: plan.forever });
        } else {
            self.delete(paths, plan.forever);
        }
    }

    fn delete(&mut self, paths: Vec<PathBuf>, forever: bool) {
        self.transfer(Transfer::Delete(forever), paths, PathBuf::new(), None, None);
    }

    /// Copy, move or extract `src` to `dst`, delete `src`, or make the folder `src`, on a
    /// thread: keys keep working, and the status line says which item it is on. Then the
    /// cursor goes on `select`.
    fn transfer(&mut self, op: Transfer, src: Vec<PathBuf>, dst: PathBuf, password: Option<String>, select: Option<PathBuf>) {
        self.start(Some(op), src, dst, password, select);
    }

    /// Run a file operation (`None`: pack `src` into `dst`) on its thread. One at a time: while
    /// one runs, another is not started and the status line says why.
    fn start(&mut self, op: Option<Transfer>, src: Vec<PathBuf>, dst: PathBuf, password: Option<String>, select: Option<PathBuf>) {
        if let Some(j) = &self.job {
            return self.status = Some(j.shown());
        }
        // Nothing goes into the bin's panel (a pack's archive neither): a real `@bin` folder
        // would hide the bin. Said at once, before anything starts.
        if !matches!(op, Some(Transfer::Delete(_))) && coxswain_core::bin::inside(&dst) {
            return self.status = Some(t!("bin.read_only"));
        }
        // Nor into cloud storage, nor out of it but by a copy.
        if coxswain_core::storage::inside(&dst) || !matches!(op, Some(Transfer::Copy) | None) && src.iter().any(|s| coxswain_core::storage::inside(s)) {
            return self.status = Some(t!("storage.read_only"));
        }
        // Measured in `finish`: while it runs, a folder's size would be halfway.
        self.forget(&job_op(op).touches(&src, &dst));
        let (tx, rx) = mpsc::channel();
        let (items, to, pw) = (src.clone(), dst.clone(), password.clone());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let bytes = Arc::new(coxswain_core::undo::Bytes::default());
        let counted = bytes.clone();
        std::thread::spawn(move || {
            let r = coxswain_core::undo::run_counted(job_op(op), &items, &to, pw.as_deref(), &flag, &counted, |i| drop(tx.send(JobMsg::At(i))));
            if op == Some(Transfer::Delete(false)) && !r.failed.is_empty() {
                let _ = tx.send(JobMsg::Way(coxswain_core::fs::open_way(&r.failed.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>())));
            }
            let _ = tx.send(JobMsg::Done(r.failed, r.rec, r.stopped));
        });
        let line = t!("status.busy", "what" => Self::describe(&src));
        let select = select.map(|n| (self.active, n));
        let job = Job { op, src, dst, password, select, line, rx, stop: Some(stop), bytes, way: None };
        self.status = Some(job.shown());
        self.job = Some(job);
    }

    /// How far the job is; when it is done, what came of it.
    fn poll_job(&mut self) {
        let Some(job) = &mut self.job else { return };
        let (mut done, mut undone, mut gone) = (None, None, false);
        loop {
            let msg = match job.rx.try_recv() {
                Ok(msg) => msg,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            };
            match msg {
                JobMsg::At(i) if job.src.len() > 1 => {
                    let what = Self::describe(std::slice::from_ref(&job.src[i]));
                    let was = job.shown();
                    job.line = t!("status.busy_of", "what" => what, "n" => i + 1, "all" => job.src.len());
                    if self.status.as_ref() == Some(&was) || self.status.is_none() {
                        self.status = Some(job.shown());
                    }
                }
                JobMsg::At(_) => {}
                JobMsg::Done(failed, rec, stopped) => done = Some((failed, Some(rec), stopped)),
                JobMsg::Way(w) => job.way = w,
                JobMsg::Undone(u) => undone = Some(u),
            }
        }
        // Its thread ended without saying it was done (it panicked): the job goes, so the app
        // can quit, and the user is told. An undo's record is lost then.
        if gone && done.is_none() && undone.is_none() {
            let what = if job.src.is_empty() { job.line.clone() } else { Self::describe(&job.src) };
            self.job = None;
            self.status = None;
            return self.after_op(String::new(), t!("error.job_stopped", "what" => what), vec![t!("error.job_stopped_detail")]);
        }
        if let Some(mut u) = undone {
            self.job = None;
            self.status = None;
            // Measured while it ran, a folder's size would be halfway.
            self.changed(&u.touched);
            // Refused for a reason that can pass: it is still there to undo, or the one that goes
            // before it now.
            self.undo.undone(&mut u);
            self.after_op(t!("undo.done", "what" => &u.label), t!("undo.partly", "what" => &u.label), u.refused);
            if let Some(next) = u.next {
                // How to get past a wait is said the first few times (#1601).
                let past = if u.waits.is_some() && coxswain_core::menu::once("undo_waits", &self.cfg) { format!(" · {}", t!("undo.waits_hint")) } else { String::new() };
                let waits = u.waits.map(|w| format!(" · {}{past}", t!("undo.waits", "what" => w))).unwrap_or_default();
                self.status = Some(format!("{} · {}{waits}", t!("undo.menu", "what" => next), t!("undo.hint", "key" => self.key_label(Action::Undo))));
            }
            // The cursor goes on what came back, where its folder is shown.
            for side in 0..2 {
                if let Some(p) = u.back.iter().find(|p| p.parent() == Some(self.panels[side].dir.as_path())) {
                    self.panels[side].select(p);
                }
            }
            return;
        }
        // A key clears the status line; while the job runs, it comes back, and how far in
        // bytes moves on.
        if self.status.is_none() || self.status.as_ref().is_some_and(|s| s.starts_with(&job.line)) {
            self.status = Some(job.shown());
        }
        let Some((failed, rec, stopped)) = done else { return };
        let job = self.job.take().expect("a job");
        self.status = None;
        self.finish(job, failed, rec, stopped);
    }

    /// When only locked archives were in the way, ask for the password and run again with it,
    /// for just what was locked.
    /// `stopped`: Esc stopped it, and the line that says how far it got.
    fn finish(&mut self, job: Job, failed: Vec<(PathBuf, std::io::Error)>, rec: Option<Record>, stopped: Option<String>) {
        let Job { op, src, dst, password, select, way, .. } = job;
        let was_stopped = stopped.is_some();
        // Again now it has ended: a folder measured while it ran would keep a size halfway.
        self.changed(&job_op(op).touches(&src, &dst));
        let what = Self::describe(&src);
        // What can be undone is kept, and the status line says how.
        let key = self.key_label(Action::Undo).to_string();
        let hint = match rec {
            _ if op == Some(Transfer::Delete(false)) && !coxswain_core::undo::trash_restores() => format!(" · {}", t!("undo.no_restore_hint", "key" => key)),
            Some(r) if !r.is_empty() => {
                self.undo.push(r);
                format!(" · {}", t!("undo.hint", "key" => key))
            }
            _ => String::new(),
        };
        let Some(op) = op else {
            let errors = failed.iter().map(|(p, e)| format!("{}: {e}", p.display())).collect();
            let fail = coxswain_core::undo::failure_title(job_op(None), &what, src.len(), failed.len());
            let ok = stopped.unwrap_or_else(|| t!("archive.packed", "what" => what));
            return self.after_op(ok + &hint, fail, errors);
        };
        if stopped.is_none() && !failed.is_empty() && failed.iter().all(|(_, e)| e.to_string().contains(coxswain_core::archive::LOCKED)) {
            let label = t!(if password.is_none() { "archive.locked_label" } else { "archive.locked_again" });
            let again = failed.into_iter().map(|(p, _)| p).collect();
            // Nothing is being worked on while the password is asked for (and after Esc).
            self.status = None;
            return self.input(&t!("archive.locked_title"), label, String::new(), Prompt::Password(op, again, dst));
        }
        let errors = failed.iter().map(|(p, e)| format!("{}: {e}", p.display())).collect();
        let ok = match op {
            _ if stopped.is_some() => stopped.unwrap_or_default(),
            Transfer::Copy => t!("status.copied", "what" => what),
            Transfer::Move => t!("status.moved", "what" => what),
            Transfer::Rename => t!("status.renamed", "what" => what),
            Transfer::Extract => t!("app.extracted", "what" => what),
            Transfer::Delete(true) => t!("status.deleted", "what" => what),
            Transfer::Delete(false) => t!("status.trashed", "what" => what),
            Transfer::Mkdir => t!("status.created", "what" => src.first().map(|p| p.display().to_string()).unwrap_or_default()),
        };
        // How many of them went through, and how many did not.
        let fail = match op {
            Transfer::Rename => t!("error.rename", "what" => what),
            Transfer::Mkdir => t!("error.create", "what" => src.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            _ => coxswain_core::undo::failure_title(job_op(Some(op)), &what, src.len(), failed.len()),
        };
        let whole = failed.is_empty() && !was_stopped;
        self.after_op(ok + &hint, fail, errors);
        // Kept out of their disk's bin by folders open to other users: why, and the fix when the
        // folders are the user's own (#1264).
        if let Some((why, fix, paths)) = way
            && let Some(Dialog::Message { title, text }) = self.dialog.take()
        {
            let text = format!("{why}\n\n{text}");
            self.dialog = Some(match fix {
                Some(_) => Dialog::CloseOpen { title, text, paths },
                None => Dialog::Message { title, text },
            });
        }
        if let Some((side, n)) = select {
            self.panels[side].select(&n);
        }
        // A game database unpacked beside its archive: opened there.
        if let Some(open) = self.open_after.take().filter(|o| whole && op == Transfer::Copy && o.parent() == Some(dst.as_path())) {
            self.chess(&open, None);
        }
    }

    /// Done: `ok` on the status line, or the errors under `fail` (what could not be done).
    fn after_op(&mut self, ok: String, fail: String, errors: Vec<String>) {
        self.panels.iter_mut().for_each(Panel::clear_marks);
        self.reload();
        if errors.is_empty() {
            self.status = Some(ok);
        } else {
            self.dialog = Some(failure(fail, &errors.join("\n")));
        }
    }

    /// Ctrl+Z: undo the newest operation in the history, on the job's thread, as it ran.
    fn undo_last(&mut self) {
        if let Some(j) = &self.job {
            return self.status = Some(j.shown());
        }
        let Some(rec) = self.undo.pop() else { return self.status = Some(t!("undo.nothing")) };
        self.forget(&rec.touched());
        let line = t!("status.busy", "what" => rec.label());
        let (tx, rx) = mpsc::channel();
        // Esc stops it, a wait for a bin another Coxswain is busy in too.
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        std::thread::spawn(move || {
            let u = rec.undo_until(&s, |i| drop(tx.send(JobMsg::At(i))));
            let _ = tx.send(JobMsg::Undone(u));
        });
        self.status = Some(line.clone());
        self.job = Some(Job { op: None, src: vec![], dst: PathBuf::new(), password: None, select: None, line, rx, stop: Some(stop), bytes: Arc::default(), way: None });
    }

    fn pack(&mut self, src: Vec<PathBuf>, to: PathBuf, password: Option<String>) {
        self.start(None, src, to, password, None);
    }

    fn submit(&mut self, prompt: Prompt, value: String) {
        let base = self.panel().dir.clone();
        match prompt {
            Prompt::Copy(src) | Prompt::Move(src) | Prompt::Extract(src) | Prompt::Pack(src) if value.trim().is_empty() => drop(src),
            Prompt::Copy(src) => self.transfer(Transfer::Copy, src, resolve(&base, &value), None, None),
            Prompt::Extract(src) => self.transfer(Transfer::Extract, src, resolve(&base, &value), None, None),
            Prompt::Password(op, src, dst) => self.transfer(op, src, dst, Some(value), None),
            Prompt::Peek(path) => {
                if let Some((archive, _)) = coxswain_core::archive::split(&path) {
                    coxswain_core::archive::remember(&archive, &value);
                }
                self.peek(path);
                self.asked_again();
            }
            Prompt::Unlock(side, dir) => {
                if let Some((archive, _)) = coxswain_core::archive::split(&dir) {
                    coxswain_core::archive::remember(&archive, &value);
                }
                // The step into it was taken when it was asked for: none more (`go`).
                self.go(side, dir);
                self.asked_again();
            }
            Prompt::Rename(_) if value.trim().is_empty() => {}
            Prompt::Rename(src) => {
                // The text as it was shown: nothing to rename.
                let name = src.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let Some(value) = coxswain_core::rename::typed(&name, &value) else { return };
                let dst = resolve(&base, &value);
                let one = (dst.parent() == Some(base.as_path())).then(|| dst.clone());
                self.transfer(Transfer::Rename, vec![src], dst, None, one);
            }
            Prompt::Move(src) => {
                let dst = resolve(&base, &value);
                let one = (src.len() == 1 && dst.parent() == Some(base.as_path())).then(|| dst.clone());
                self.transfer(Transfer::Move, src, dst, None, one);
            }
            Prompt::Pack(src) => {
                let to = resolve(&base, &value);
                let _ = coxswain_core::state::AppState::edit_if(|st| ((), coxswain_core::archive::remember_format(st, &value)));
                if coxswain_core::archive::takes_password(&to) {
                    self.input(&t!("archive.pack_title", "what" => Self::describe(&src)), t!("archive.pack_password"), String::new(), Prompt::PackPassword(src, to));
                } else {
                    self.pack(src, to, None);
                }
            }
            Prompt::PackPassword(src, to) if value.is_empty() => self.pack(src, to, None),
            Prompt::PackPassword(src, to) => self.input(&t!("archive.pack_title", "what" => Self::describe(&src)), t!("archive.pack_confirm"), String::new(), Prompt::PackConfirm(src, to, value)),
            Prompt::PackConfirm(src, to, pw) if pw == value => self.pack(src, to, Some(pw)),
            Prompt::PackConfirm(..) => self.status = Some(t!("archive.pack_mismatch")),
            Prompt::NewBranch(..) if value.trim().is_empty() => {}
            // git on a thread: a switch in a huge work tree takes minutes, and the keys go on.
            Prompt::NewBranch(dir, from) => {
                let what = self.action_label(Action::NewBranch);
                self.later(what, move || {
                    let r = coxswain_core::branches::create(&dir, &value, from.as_deref());
                    Later::Said(t!("error.new_branch", "name" => value.trim()), r)
                });
            }
            Prompt::SaveAs => {
                let dir = self.panel().dir.clone();
                self.pick_save(&dir, &value, false);
            }
            Prompt::Mkdir if value.trim().is_empty() => {}
            Prompt::Mkdir => {
                let d = resolve(&base, &value);
                let first = d.strip_prefix(&base).ok().and_then(|r| r.components().next()).map(|c| base.join(c));
                self.transfer(Transfer::Mkdir, vec![d], PathBuf::new(), None, first);
            }
            Prompt::Goto(side) => {
                let d = resolve(&self.panels[side].dir, &value);
                let d = coxswain_core::fs::canonical(&d).unwrap_or(d);
                if d.is_dir() {
                    self.cd(side, d);
                } else {
                    self.status = Some(t!("status.not_dir", "dir" => d.display()));
                }
            }
            Prompt::Clip(files) => match coxswain_core::media::clip(&value) {
                Some(op) => self.media_ask(op, files),
                None => self.status = Some(t!("media.clip_bad")),
            },
            Prompt::SplitSize(file) => match coxswain_core::split::parse_size(&value) {
                Some(size) => self.split_start(file, size),
                None => self.status = Some(t!("split.size_bad")),
            },
            Prompt::Resize(files) => match coxswain_core::media::Op::parse(&format!("resize:{}", value.trim())) {
                Some(op) => self.media_ask(op, files),
                None => self.status = Some(t!("media.resize_bad")),
            },
            Prompt::Flags(path) => {
                let on: Vec<&str> = value.split([' ', ',']).filter(|s| !s.is_empty()).collect();
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.status = Some(match coxswain_core::flags::set_user(&path, &on) {
                    Ok(()) => t!("flags.set", "name" => name, "flags" => if on.is_empty() { t!("props.flags_none") } else { on.join(", ") }),
                    Err(e) => t!("flags.failed", "name" => name, "error" => e),
                });
            }
            Prompt::Mark(sel) => {
                // By letters, not bytes: `?` is one "æ" or "日", as in the desktop app.
                let pats: Vec<Vec<char>> = value.split([' ', ';', ',']).filter(|s| !s.is_empty()).map(|s| s.to_lowercase().chars().collect()).collect();
                let p = self.panel_mut();
                for e in p.entries.iter().filter(|e| !e.is_dir) {
                    let name: Vec<char> = e.name.to_lowercase().chars().collect();
                    if pats.iter().any(|g| index::glob(g, &name)) {
                        if sel {
                            p.marked.insert(e.path_in(&p.dir).into_owned());
                        } else {
                            p.marked.remove(&*e.path_in(&p.dir));
                        }
                    }
                }
                p.recount_marks();
            }
        }
    }

    /// Draw the screen. A notice `tell` put on the status line counts as seen from here: the
    /// terminal app has no dismiss button.
    fn draw<B: ratatui::backend::Backend>(&mut self, term: &mut ratatui::Terminal<B>) -> Result<(), B::Error> {
        term.draw(|f| ui::draw(f, self))?;
        if let Some(id) = self.notice.take() {
            let _ = coxswain_core::state::AppState::edit(|st| coxswain_core::notices::dismiss(st, &id));
        }
        Ok(())
    }

    /// Every few seconds: the terminal's title (the version), and
    /// once, a notice of what can be turned on, in the status line (seen once it is drawn:
    /// `draw`). Never in pick mode, whose status line says what is asked for, nor while a line
    /// is typed or a quick search hides the status.
    fn tell(&mut self) {
        if self.told.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.told = Instant::now();
        let now = self.index.status();
        let title = t!("title.window", "version" => coxswain_core::update::VERSION);
        let _ = execute!(std::io::stdout(), terminal::SetTitle(title));
        let hidden = self.quick.is_some() || self.cmd_open || !self.cmdline.is_empty();
        if self.pick.is_some() || hidden || self.status.is_some() || self.dialog.is_some() || now.state != State::Ready {
            return;
        }
        // The desktop app shares the state file: it is written only when something changed.
        let (shown, _) = coxswain_core::state::AppState::edit_if(|st| {
            let mut changed = coxswain_core::notices::started(st) | coxswain_core::notices::name_old_tip(st);
            // The repositories looked into, as the desktop app keeps them (the history notice).
            for g in self.panels.iter().filter_map(|p| p.git.as_ref()) {
                if !st.recent_repos.contains(&g.root) {
                    changed |= st.touch_repo(&g.root);
                }
            }
            (coxswain_core::notices::next(&self.cfg, &now, st, true), changed)
        });
        if let Some(n) = shown {
            self.status = Some(n.text);
            self.notice = Some(n.id);
        } else if self.idle.elapsed() >= TIP_IDLE && !self.working() {
            self.tip();
        }
    }

    /// Whether anything is under way that a tip must not come into: a command half typed, a
    /// quick search, the picker, or work on a thread.
    fn working(&self) -> bool {
        self.pick.is_some()
            || self.holding()
            || self.run.is_some()
            || self.job.is_some()
            || self.searchable.is_some()
            || self.searchable_plan.is_some()
            || self.media.is_some()
            || self.media_plan.is_some()
            || self.long_files_plan.is_some()
            || self.ebook.is_some()
            || self.ebook_plan.is_some()
            || self.work.is_some()
            || self.remote.is_some()
            || self.transcribe_plan.is_some()
            || self.export.is_some()
            || self.export_plan.is_some()
            || self.viruses.is_some()
            || self.viruses_plan.is_some()
            || self.translating.is_some()
            || self.quick.is_some()
            || self.cmd_open
            || !self.cmdline.is_empty()
    }

    /// A feature tip, if one is due: a line of the status line as any other, gone with the next
    /// key, which does what it always does. Not shown when it could not be saved as shown: it
    /// would come again for ever.
    fn tip(&mut self) {
        // Nothing to tell, or nowhere to note it: asked again after as long once more.
        self.idle = Instant::now();
        let (tip, saved) = coxswain_core::state::AppState::edit_if(|st| {
            let tip = coxswain_core::tips::next(&self.cfg, st, false, coxswain_core::tips::now());
            let changed = tip.is_some();
            (tip, changed)
        });
        self.say_tip(tip, saved);
    }

    fn say_tip(&mut self, tip: Option<coxswain_core::tips::Tip>, saved: std::io::Result<()>) {
        if let (Some(tip), Ok(())) = (tip, saved) {
            self.status = Some(format!("{} · {}", tip.line, tip.more));
        }
    }

    /// Ask for the search in the dialog on the searching thread; the answer comes in `tick`.
    /// Keys are never held up by a search, and a search that a newer one replaces is dropped.
    fn search_now(&mut self) {
        if let Some(Dialog::Search { query, chip, here, .. }) = &self.dialog {
            self.search_gen += 1;
            let kind = find::parse(query).0.unwrap_or(*chip);
            let rows = if kind == Kind::All { find::ALL_ROWS } else { self.cfg.search.max_results };
            let _ = self.search_tx.send((self.search_gen, query.clone(), *chip, here.then(|| self.panel().dir.clone()), rows, find::away_shown(&self.find_dismissed)));
        }
    }

    /// Whether Ask can be asked: set up, and its chat model can answer.
    pub fn ask_state(&self) -> Result<(), Off> {
        find::ask_ready(&self.cfg.search)?;
        self.ask_problem.clone().map_or(Ok(()), |p| Err(Off::AskModel(p)))
    }

    /// Find's rows for what it shows now.
    pub fn find_rows(&self, query: &str, chip: Kind, found: &Found) -> Vec<Row> {
        find::rows(query, chip, found, self.ask_state(), &self.slow.1, |id| self.find_dismissed.iter().any(|d| d == id))
    }

    /// Where a hit of Find or a source of Ask opens (`find::place`): `None` while its disk is
    /// not plugged in, and the status line says to plug it in.
    fn hit_place(&mut self, hit: &coxswain_core::index::Hit) -> Option<PathBuf> {
        find::place(hit).map_err(|e| self.status = Some(e)).ok()
    }

    /// Ask's source `n` of the last answer, as a hit: its path, and its disk when not plugged in.
    fn source_hit(&self, n: usize) -> Option<coxswain_core::index::Hit> {
        let turn = self.chat.last()?;
        Some(coxswain_core::index::Hit { path: turn.sources.get(n)?.clone(), away: turn.away.get(n).cloned().flatten(), ..Default::default() })
    }

    /// A hit or a source of Find: its folder, with the cursor on it; a commit's folder as it was.
    fn go_to_hit(&mut self, path: &Path) {
        self.forget_chat();
        if history::is_history(path) {
            return self.cd(self.active, path.to_path_buf());
        }
        self.reveal(path);
    }

    /// To a file's folder, the cursor on it.
    fn reveal(&mut self, path: &Path) {
        if let (Some(dir), Some(_)) = (path.parent(), path.file_name()) {
            self.cd(self.active, dir.to_path_buf());
            self.panel_mut().select(path);
        }
    }

    /// The step of a row that says what is missing: start the helper, read the folder too, or
    /// run the setup guide (which needs the terminal: Find closes).
    fn find_step(&mut self, off: Off) {
        match off {
            Off::NoHelper => {
                self.index.restart();
                self.search_now();
            }
            Off::Busy => self.search_now(),
            Off::MeaningChanged(..) => self.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(self, "search_meaning")))),
            Off::NotRead(dir) => match find::save_read_too(&self.cfg.search, &dir) {
                Ok(cfg) => {
                    self.cfg.search = cfg.search;
                    self.slow.0 = None;
                    self.index.restart();
                    self.status = Some(t!("find.reading_too", "folder" => dir.display()));
                    self.search_now();
                }
                Err(e) => self.status = Some(e),
            },
            _ => {
                self.forget_chat();
                self.dialog = None;
                self.setup_guide();
            }
        }
    }

    /// The better model of a poor choice (`setup::poor`), saved; a tip's install line, copied;
    /// without either, Settings opens at the option, where its line says what to do.
    fn take_better(&mut self, poor: &coxswain_core::setup::Poor) {
        if let Some(line) = &poor.copy {
            crate::guide::copy(line);
            return self.status = Some(t!("guide.copied", "command" => line));
        }
        if poor.button.is_none() {
            let at = if poor.ask { "ask_model" } else { "meaning_engine" };
            return self.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(self, at))));
        }
        // Another model for the vectors is asked about, in Settings.
        if !poor.ask {
            let s = settings::Settings::open(self, "meaning_engine");
            return self.settings_change(Box::new(s), poor.changes.clone());
        }
        let Some(path) = Config::path() else { return self.status = Some(t!("err.no_config_folder")) };
        self.status = Some(match self.save_options(&path, &poor.changes) {
            Ok(()) => t!("settings.saved", "path" => path.display()),
            Err(e) => e,
        });
        self.search_now();
    }

    /// Ask the question in Find file on a thread of its own; the answer comes in `tick`.
    fn ask(&mut self, question: String, scope: Option<PathBuf>) {
        use std::sync::atomic::Ordering;
        // The one before stops writing; its turn stays as far as it came.
        self.ask_stop.store(true, Ordering::SeqCst);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ask_stop = stop.clone();
        let earlier: Vec<coxswain_core::meaning::Turn> = self.chat.iter().filter(|t| t.error.is_none() && !t.answer.is_empty()).map(|t| (t.question.clone(), t.answer.clone())).collect();
        if let Some(t) = self.chat.last_mut() {
            t.end();
        }
        self.chat.push(Turn { question: question.clone(), ..Turn::default() });
        let (tx, rx) = mpsc::channel();
        self.ask_rx = Some(rx);
        let (index, cfg, here) = (self.index.clone(), self.cfg.search.clone(), self.panel().dir.clone());
        let away = find::away_shown(&self.find_dismissed);
        std::thread::spawn(move || {
            // The chat model loads while the sources are looked up.
            coxswain_core::meaning::warm(&cfg);
            let done = match coxswain_core::ask::sources(|q, s, b| index.passages(q, s, b, away), &cfg, &earlier, &question, scope.as_deref(), &here) {
                Err(e) => Err(e),
                // Stopped while searching: the model is not asked.
                Ok(_) if stop.load(Ordering::SeqCst) => Ok(()),
                Ok((sources, similar, failed)) => {
                    let paths: Vec<PathBuf> = sources.iter().map(|(p, _)| p.clone()).collect();
                    let away = index.away(&paths);
                    let _ = tx.send(AskMsg::Sources(paths, similar, coxswain_core::ask::read(&sources, failed.as_deref()), away));
                    index.answer(&cfg, &earlier, &question, &sources, |text| !stop.load(Ordering::SeqCst) && (text.is_empty() || tx.send(AskMsg::Piece(text.to_string())).is_ok()))
                }
            };
            let _ = tx.send(AskMsg::Done(done));
        });
    }

    /// Find file is closed: an answer being written stops, and the questions are forgotten.
    fn forget_chat(&mut self) {
        self.ask_stop.store(true, std::sync::atomic::Ordering::SeqCst);
        self.ask_rx = None;
        self.chat.clear();
        self.ask_checked = None;
    }

    fn dialog_key(&mut self, key: Key) {
        let action = self.keymap.get(&key).copied();
        let ch = typed(&key);
        let esc = key.code == KeyCode::Esc || action == Some(Action::Quit);
        // A plugin on its way in or out: every key waits, F1 and Quit too, so it is never cut short.
        #[cfg(feature = "plugins")]
        if self.plugin_rx.is_some() {
            return;
        }
        let Some(dialog) = self.dialog.take() else { return };
        // F1 in a preview in blocks: "This preview", its keys and buttons.
        // Not while it waits for its own answer (a question, a line, a link): F1 then goes to it.
        if action == Some(Action::Help) && matches!(&dialog, Dialog::Preview(v) if !v.modal()) {
            let Dialog::Preview(v) = dialog else { unreachable!() };
            return self.this_preview(v);
        }
        // F1 in a dialog: Features, at what it is about; Esc comes back.
        if action == Some(Action::Help) && !matches!(dialog, Dialog::Help { .. } | Dialog::Features { .. } | Dialog::Search { .. }) {
            let filter = feature_of(&dialog).map(|id| t!(&format!("feature.{id}.title"))).unwrap_or_default();
            return self.features(filter, Some(Box::new(dialog)));
        }
        match dialog {
            Dialog::Input { title, label, mut value, prompt } => match (key.code, ch) {
                _ if esc => {}
                (KeyCode::Enter, _) => self.submit(prompt, value),
                // Pack: Tab and Shift+Tab put the next and the previous format's ending on the name.
                (KeyCode::Tab, _) if matches!(prompt, Prompt::Pack(_)) => {
                    value = coxswain_core::archive::cycle_ending(&value, key.shift);
                    self.status = coxswain_core::archive::pack_format(&value).map(|f| t!(&format!("archive.format_{}", f.id)));
                    self.dialog = Some(Dialog::Input { title, label, value, prompt });
                }
                (KeyCode::Backspace, _) => {
                    value.pop();
                    self.dialog = Some(Dialog::Input { title, label, value, prompt });
                }
                (KeyCode::Char('u'), None) if key.ctrl => {
                    value.clear();
                    self.dialog = Some(Dialog::Input { title, label, value, prompt });
                }
                (_, c) => {
                    value.extend(c);
                    self.dialog = Some(Dialog::Input { title, label, value, prompt });
                }
            },
            Dialog::Bin { title, text, op, paths, free_name, asked } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.bin_run(op, paths, free_name, asked),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Bin { title, text, op, paths, free_name, asked }),
            },
            Dialog::Overwrite { title, text, path } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => {
                    let (dir, name) = (path.parent().unwrap_or(Path::new("")).to_path_buf(), path.file_name().unwrap_or_default().to_string_lossy().into_owned());
                    self.pick_save(&dir, &name, true);
                }
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Overwrite { title, text, path }),
            },
            Dialog::Confirm { title, text, paths, forever } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.delete(paths, forever),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Confirm { title, text, paths, forever }),
            },
            Dialog::CloseOpen { title, text, paths } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => match coxswain_core::fs::close_on_way(&paths) {
                    Ok(()) => self.transfer(Transfer::Delete(false), paths, PathBuf::new(), None, None),
                    Err(e) => self.dialog = Some(failure(t!("bin.failed"), &e.to_string())),
                },
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::CloseOpen { title, text, paths }),
            },
            Dialog::Media { title, text, op, files } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.media_start(op, files),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Media { title, text, op, files }),
            },
            Dialog::Ebook { title, text, to, books } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.ebook_start(to, books),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Ebook { title, text, to, books }),
            },
            Dialog::Transcribe { title, text, files } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => {
                    self.status = Some(match self.index.transcribe(&files) {
                        Some(n) => t!("whisper.taken", "n" => n, "key" => self.key_label(Action::Settings)),
                        None => t!("whisper.no_helper"),
                    });
                }
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Transcribe { title, text, files }),
            },
            Dialog::Export { title, text, op, files } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.export_start(op, files),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Export { title, text, op, files }),
            },
            Dialog::Beside { title, text, beside } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.unpack_beside(*beside),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Beside { title, text, beside }),
            },
            Dialog::Searchable { title, text, pdfs } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.searchable_start(pdfs),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Searchable { title, text, pdfs }),
            },
            Dialog::VirusScan { title, text, targets } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.viruses_start(targets),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::VirusScan { title, text, targets }),
            },
            Dialog::Viruses(v) => self.viruses_key(v, key.code, ch, esc),
            Dialog::RunUser { title, text, line, dir, wait, fits } => match (key.code, ch) {
                // Only once the whole command has been on screen.
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) if fits => self.run = Some(Run::Shell { line, typed: false, dir, wait }),
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => {
                    self.status = Some(t!("usermenu.enlarge"));
                    self.dialog = Some(Dialog::RunUser { title, text, line, dir, wait, fits });
                }
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::RunUser { title, text, line, dir, wait, fits }),
            },
            Dialog::Switch { title, text, dir, entry } => match (key.code, ch) {
                // On a thread: a checkout of a big tree takes minutes, and the keys go on.
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => self.later(title, move || {
                    let r = coxswain_core::branches::switch(&dir, &entry);
                    let branch = coxswain_core::branches::name_of(&entry);
                    Later::Said(t!("error.switch", "branch" => branch), r)
                }),
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Switch { title, text, dir, entry }),
            },
            Dialog::Server { title, text, server, to, feature } => match (key.code, ch) {
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => {
                    let (_, saved) = coxswain_core::state::AppState::edit(|st| {
                        if !st.history_servers.contains(&server) {
                            st.history_servers.push(server);
                        }
                        coxswain_core::wc::allow(&st.history_servers);
                    });
                    if let Err(e) = saved {
                        self.status = Some(e.to_string());
                    }
                    self.cd(self.active, to);
                }
                _ if esc || matches!(ch, Some('n' | 'N')) => {}
                _ => self.dialog = Some(Dialog::Server { title, text, server, to, feature }),
            },
            Dialog::Link { link, fits, at, back } => match (key.code, ch) {
                // Only once the whole address has been on screen, and not by the Enter that asked
                // (held, it repeats): a terminal tells no repeat from a press.
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) if fits && at.elapsed() >= LINK_WAIT => {
                    self.status = Some(Self::show_me(&link.href));
                    self.dialog = Some(*back);
                }
                (KeyCode::Enter, _) | (_, Some('y' | 'Y')) => {
                    self.status = Some(t!(if fits { "preview.link_wait" } else { "preview.link_enlarge" }));
                    self.dialog = Some(Dialog::Link { link, fits, at, back });
                }
                _ if esc || matches!(ch, Some('n' | 'N')) => self.dialog = Some(*back),
                _ => self.dialog = Some(Dialog::Link { link, fits, at, back }),
            },
            Dialog::Search { mut query, mut chip, mut here, found, mut cursor, mut offset, mut show } => {
                let rows = self.find_rows(&query, chip, &found);
                // Ask's cursor: on the last answer's sources, then on its links.
                let stops = self.chat.last().map_or(0, |t| t.sources.len() + coxswain_core::answer::links(&t.blocks).len());
                let (prefix, question) = find::parse(&query);
                let question = question.trim().to_string();
                let answer = show == Show::Answer || prefix == Some(Kind::Ask);
                let scope = here.then(|| self.panel().dir.clone());
                let mut requery = false;
                let mut asked = false;
                // Enter on the not-plugged-in line: the cursor stays on it, so Enter again undoes it.
                let mut on_away = false;
                match (key.code, ch) {
                    _ if esc && show == Show::List => return self.forget_chat(),
                    _ if esc => {
                        show = Show::List;
                        if chip == Kind::Ask {
                            chip = Kind::All;
                        }
                        requery = true;
                    }
                    // F1: the syntax; again, the questions about Find.
                    (KeyCode::F(1), _) if show == Show::Syntax => {
                        let back = Dialog::Search { query, chip, here, found, cursor, offset, show };
                        return self.features(t!("feature.find_file.title"), Some(Box::new(back)));
                    }
                    (KeyCode::F(1), _) => show = Show::Syntax,
                    // The scope: everywhere, or the panel's folder.
                    _ if action == Some(Action::Search) => {
                        here = !here;
                        requery = true;
                    }
                    _ if action == Some(Action::SearchText) => {
                        chip = if chip == Kind::InFiles { Kind::All } else { Kind::InFiles };
                        show = Show::List;
                        requery = true;
                    }
                    // Ask the text typed, from any row: Alt+Enter (Ctrl+Enter where the terminal tells it).
                    _ if action == Some(Action::Ask) || key.code == KeyCode::Enter && (key.alt || key.ctrl) => {
                        if question.is_empty() {
                            chip = Kind::Ask;
                            show = Show::Answer;
                        } else {
                            asked = true;
                        }
                    }
                    // Find and replace in the files listed, what was searched for in them typed in.
                    _ if action == Some(Action::Replace) && !answer => {
                        let mut files: Vec<PathBuf> = vec![];
                        // Not those on a disk that is not plugged in: they cannot be changed.
                        for h in found.names.hits.iter().chain(&found.in_files.hits) {
                            if !h.is_dir && h.away.is_none() && !history::is_history(&h.path) && !files.contains(&h.path) {
                                files.push(h.path.clone());
                            }
                        }
                        let text = chip == Kind::InFiles || prefix == Some(Kind::InFiles);
                        return self.replace(Some((files, if text { question } else { String::new() })));
                    }
                    (KeyCode::Tab, _) => {
                        chip = chip.next(key.shift);
                        query = find::parse(&query).1.to_string();
                        show = if chip == Kind::Ask { Show::Answer } else { Show::List };
                        requery = true;
                    }
                    (KeyCode::Enter, _) if answer => {
                        if !question.is_empty() {
                            asked = true;
                        } else if let Some(hit) = self.source_hit(cursor)
                            && let Some(path) = self.hit_place(&hit)
                        {
                            return self.go_to_hit(&path);
                        } else if let Some(link) = self.chat.last().and_then(|t| t.link(cursor)).and_then(coxswain_core::preview::weblink::web_link) {
                            let back = Box::new(Dialog::Search { query, chip, here, found, cursor, offset, show });
                            return self.dialog = Some(Dialog::Link { link, fits: false, at: Instant::now(), back });
                        }
                    }
                    (KeyCode::Enter, _) => match rows.get(cursor) {
                        Some(Row::Ask { off: None }) => asked = true,
                        Some(Row::Ask { off: Some(off) } | Row::Off { off, .. }) => {
                            let off = off.clone();
                            self.dialog = Some(Dialog::Search { query, chip, here, found, cursor, offset, show });
                            return self.find_step(off);
                        }
                        // Hits on disks that are not plugged in: hidden, or shown again.
                        Some(Row::Away { .. }) => {
                            let (dismissed, saved) = coxswain_core::state::AppState::edit(|st| {
                                find::toggle_away(st);
                                st.notices_dismissed.clone()
                            });
                            if let Err(e) = saved {
                                self.status = Some(e.to_string());
                            }
                            self.find_dismissed = dismissed;
                            requery = true;
                            on_away = true;
                        }
                        // On a disk that is not plugged in: where it is now, or the status line
                        // says to plug it in, and Find stays.
                        Some(Row::Hit { hit, .. }) if hit.away.is_some() => {
                            if let Some(path) = self.hit_place(&hit.clone()) {
                                return self.go_to_hit(&path);
                            }
                        }
                        Some(Row::Hit { hit, .. }) => {
                            // A game in a PGN file: that game, on the board.
                            if (matches!(coxswain_core::chess::format(&hit.path), Some(coxswain_core::chess::Format::Pgn | coxswain_core::chess::Format::Sgf | coxswain_core::chess::Format::Pdn | coxswain_core::chess::Format::Kif | coxswain_core::chess::Format::Csa | coxswain_core::chess::Format::Pbn))
                                    // A backgammon match (`.mat`), told from MATLAB's by its bytes.
                                    || is_match(&hit.path))
                                && coxswain_core::modules::on("games")
                                && let Some(snippet) = hit.snippet.clone()
                            {
                                let (path, game) = (hit.path.clone(), hit.game);
                                self.go_to_hit(&path);
                                // A game of a database Find looked through game by game: by its number.
                                self.chess(&path, Some(hit_state(snippet, game)));
                                return;
                            }
                            return self.go_to_hit(&hit.path.clone());
                        }
                        // The better chat model, taken; or Settings at Ask, where the line says what to do.
                        Some(Row::Slow { poor }) => {
                            let poor = poor.clone();
                            self.dialog = Some(Dialog::Search { query, chip, here, found, cursor, offset, show });
                            return self.take_better(&poor);
                        }
                        Some(Row::More { group, .. }) => {
                            chip = group.kind();
                            requery = true;
                        }
                        _ => {}
                    },
                    (KeyCode::Delete, _) => {
                        if let Some(id) = rows.get(cursor).and_then(|r| match r {
                            Row::Ask { off: Some(off) } | Row::Off { off, .. } => off.dismiss_id().map(String::from),
                            Row::Slow { poor } => poor.id.clone(),
                            _ => None,
                        }) {
                            match coxswain_core::state::AppState::edit(|st| coxswain_core::notices::dismiss(st, &id)).1 {
                                Ok(()) => {
                                    self.slow.1.retain(|p| p.id.as_ref() != Some(&id));
                                    self.find_dismissed.push(id);
                                }
                                Err(e) => self.status = Some(e.to_string()),
                            }
                        }
                    }
                    _ if matches!(action, Some(Action::View | Action::Edit | Action::EditHere)) => {
                        let hit = if answer {
                            self.source_hit(cursor)
                        } else {
                            match rows.get(cursor) {
                                Some(Row::Hit { hit, .. }) if !hit.is_dir && !history::is_history(&hit.path) => Some(hit.clone()),
                                _ => None,
                            }
                        };
                        let path = hit.and_then(|h| self.hit_place(&h));
                        if let Some(path) = path {
                            self.view_or_edit(action.unwrap(), &path);
                            // The built-in viewer or editor over the search, which comes back
                            // as it was when it closes.
                            let search = Box::new(Dialog::Search { query, chip, here, found, cursor, offset, show });
                            match &mut self.dialog {
                                Some(Dialog::View { back, .. } | Dialog::Edit { back, .. }) => *back = Some(search),
                                _ => self.dialog = Some(*search),
                            }
                            return;
                        }
                    }
                    // The last answer as the model wrote it, formulas as LaTeX.
                    _ if action == Some(Action::ClipCopy) && answer => {
                        if let Some(t) = self.chat.last().filter(|t| !t.answer.is_empty()) {
                            guide::copy(&t.answer);
                            self.status = Some(t!("common.copied"));
                        }
                    }
                    (KeyCode::Up, _) if answer => cursor = cursor.saturating_sub(1),
                    (KeyCode::Down, _) if answer => cursor = (cursor + 1).min(stops.saturating_sub(1)),
                    (KeyCode::Up, _) => cursor = find::step(&rows, cursor, -1),
                    (KeyCode::Down, _) => cursor = find::step(&rows, cursor, 1),
                    (KeyCode::PageUp, _) => cursor = find::step(&rows, cursor, -10),
                    (KeyCode::PageDown, _) => cursor = find::step(&rows, cursor, 10),
                    (KeyCode::Backspace, _) => requery = query.pop().is_some() && !answer,
                    // Ctrl+U clears the field, as in every prompt.
                    (KeyCode::Char('u'), None) if key.ctrl => {
                        requery = !query.is_empty() && !answer;
                        query.clear();
                    }
                    (_, Some(c)) => {
                        query.push(c);
                        requery = show != Show::Answer;
                    }
                    _ => {}
                }
                // Ask not set up: the answer's place says what it needs.
                if asked {
                    if self.ask_state().is_ok() {
                        self.ask(question, scope);
                        query.clear();
                    }
                    (show, cursor) = (Show::Answer, 0);
                }
                if requery && !on_away {
                    (cursor, offset) = (0, 0);
                }
                self.dialog = Some(Dialog::Search { query, chip, here, found, cursor, offset, show });
                if requery {
                    self.search_now();
                    self.find_away_gen = on_away.then_some(self.search_gen);
                }
            }
            Dialog::Menu { title, mut filter, items, mut cursor, direct, feature, back } => {
                let visible = menu_visible(&items, &filter);
                let run = match (key.code, ch) {
                    _ if esc => return self.dialog = back.map(|b| *b),
                    (KeyCode::Enter, _) => visible.get(cursor).copied(),
                    (_, Some(c)) if direct => items.iter().position(|it| it.key == c.to_string()),
                    (KeyCode::Up, _) => {
                        cursor = cursor.saturating_sub(1);
                        None
                    }
                    (KeyCode::Down, _) => {
                        cursor = (cursor + 1).min(visible.len().saturating_sub(1));
                        None
                    }
                    (KeyCode::Backspace, _) => {
                        filter.pop();
                        cursor = 0;
                        None
                    }
                    (_, Some(c)) => {
                        filter.push(c);
                        cursor = 0;
                        None
                    }
                    _ => None,
                };
                match run.map(|i| &items[i].run) {
                    Some(r) if self.pick.is_some() && !matches!(r, MenuRun::Action(_) | MenuRun::Goto(..) | MenuRun::Say(_) | MenuRun::Bin(_) | MenuRun::Translate | MenuRun::Preview(_)) => self.status = Some(t!("pick.refused")),
                    Some(MenuRun::Action(a)) => {
                        self.act(*a);
                        // Run from F9 or the menu again and again, never by its key: the key is named.
                        let named = coxswain_core::menu::ran(*a, true, self.status.is_none() && self.dialog.is_none(), &self.cfg);
                        if self.status.is_none() {
                            self.status = named;
                        }
                    }
                    Some(MenuRun::User(u)) => self.run_user(u),
                    Some(MenuRun::Script(path)) => self.run_script(&path.clone()),
                    Some(MenuRun::ScriptsFolder) => match coxswain_core::user_menu::scripts_folder() {
                        Ok(dir) => self.cd(self.active, dir),
                        Err(e) => self.status = Some(e),
                    },
                    Some(MenuRun::AddUser) => self.add_user(),
                    Some(MenuRun::Goto(side, None)) => self.goto_prompt(*side),
                    Some(MenuRun::Goto(side, Some(dir))) => self.cd(*side, dir.clone()),
                    // Said in the viewer the menu was opened on, back on it.
                    Some(MenuRun::Say(why)) => match back.map(|b| *b) {
                        Some(Dialog::View { mut v, back }) => {
                            v.say(why.clone());
                            self.dialog = Some(Dialog::View { v, back });
                        }
                        other => {
                            self.dialog = other;
                            self.status = Some(why.clone());
                        }
                    },
                    Some(MenuRun::Bin(side)) => self.open_bin(*side),
                    Some(MenuRun::Export(op, files)) => self.export_ask(*op, files.clone()),
                    Some(MenuRun::Media(op, files)) => self.media_chose(op.clone(), files.clone()),
                    Some(MenuRun::Ebook(to, books)) => self.ebook_ask(to, books.clone()),
                    Some(MenuRun::Sums(algo, files)) => self.sums_make(*algo, files.clone()),
                    Some(MenuRun::Drop(src, mv)) => {
                        let dst = self.panel().dir.clone();
                        self.transfer(if *mv { Transfer::Move } else { Transfer::Copy }, src.clone(), dst, None, None);
                    }
                    Some(MenuRun::PauseReading(f)) => {
                        let f = *f;
                        self.pause_reading(f);
                        self.dialog = back.map(|b| *b);
                    }
                    Some(MenuRun::Split(file, Some(size))) => self.split_start(file.clone(), *size),
                    Some(MenuRun::Split(file, None)) => self.input(&self.action_label(Action::SplitFile), t!("split.size_label"), "250M".into(), Prompt::SplitSize(file.clone())),
                    Some(MenuRun::Join(first, replace)) => self.join_start(first.clone(), *replace),
                    Some(MenuRun::PreviewTool(kind, choice)) => self.preview_tool(kind, choice),
                    Some(MenuRun::Save(changes, name)) => {
                        let (changes, name) = (changes.clone(), name.clone());
                        self.status = Some(match Config::path() {
                            Some(path) => match self.save_options(&path, &changes) {
                                Ok(()) => t!("long.saved", "name" => name),
                                Err(e) => e,
                            },
                            None => t!("err.no_config_folder"),
                        });
                    }
                    Some(MenuRun::CopyLine(line)) => {
                        crate::guide::copy(line);
                        self.status = Some(t!("guide.copied", "command" => line));
                    }
                    Some(MenuRun::SettingsAt(at)) => self.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(self, at)))),
                    Some(MenuRun::Folders(r)) => self.folders_run(*r),
                    Some(MenuRun::Translate) => match back.map(|b| *b) {
                        Some(Dialog::View { v, back }) => {
                            let page = v.guide.clone().unwrap_or_default();
                            self.manual_translate(v, back, page);
                        }
                        other => self.dialog = other,
                    },
                    Some(MenuRun::Preview(r)) => match back.map(|b| *b) {
                        Some(Dialog::Preview(mut v)) => match r {
                            PreviewRun::Press(id) => {
                                v.press(id);
                                if let Some(path) = v.take_show() {
                                    self.show_from_preview(&path);
                                } else if !v.take_app().is_some_and(|a| self.preview_app(a, v.file())) {
                                    self.dialog = Some(Dialog::Preview(v));
                                }
                            }
                            PreviewRun::OpenAgain => {
                                v.open_again();
                                self.dialog = Some(Dialog::Preview(v));
                            }
                            PreviewRun::Key(k, a) => {
                                let (k, a) = (*k, *a);
                                self.preview_key(v, k, a);
                            }
                            // Only where the focused block uses it: elsewhere a button may have
                            // the key (a game's s is Save, not Sort).
                            PreviewRun::Own(k) if v.takes(*k) => {
                                let k = *k;
                                self.preview_key(v, k, None);
                            }
                            PreviewRun::Own(_) => self.dialog = Some(Dialog::Preview(v)),
                            PreviewRun::Features => {
                                let filter = t!("feature.blocks.title");
                                self.features(filter, Some(Box::new(Dialog::Preview(v))));
                            }
                        },
                        other => self.dialog = other,
                    },
                    None => self.dialog = Some(Dialog::Menu { title, filter, items, cursor, direct, feature, back }),
                }
            }
            Dialog::Help { .. } if matches!(ch, Some('g' | 'G')) => self.dialog = Some(Dialog::Guide(Box::default())),
            Dialog::Help { .. } if key.code == KeyCode::Tab => self.features(String::new(), None),
            Dialog::Help { scroll } if matches!(ch, Some('d' | 'D')) => self.manual(String::new(), Some(Box::new(Dialog::Help { scroll }))),
            Dialog::Features { mut filter, mut list, mut cursor, mut said, back } => {
                let last = list.len().saturating_sub(1);
                let mut refilter = false;
                match (key.code, ch) {
                    _ if esc || action == Some(Action::Help) => return self.dialog = back.map(|b| *b),
                    (KeyCode::Tab, _) => return self.dialog = Some(Dialog::Help { scroll: 0 }),
                    // Read more: the feature's page in the built-in guide (on GitHub when the guide
                    // is not built in); Esc in the viewer comes back here.
                    (KeyCode::Enter, _) if cursor < list.len() => match coxswain_core::manual::feature(list[cursor].id) {
                        Some(page) => {
                            let here = Dialog::Features { filter, list, cursor, said: None, back };
                            return self.manual_page(&page, 0, Some(Box::new(here)));
                        }
                        None => said = Some(Self::show_me(&list[cursor].url)),
                    },
                    (KeyCode::Up, _) => cursor = cursor.saturating_sub(1),
                    (KeyCode::Down, _) => cursor = (cursor + 1).min(last),
                    (KeyCode::PageUp, _) => cursor = cursor.saturating_sub(5),
                    (KeyCode::PageDown, _) => cursor = (cursor + 5).min(last),
                    (KeyCode::Backspace, _) => refilter = filter.pop().is_some(),
                    (_, Some(c)) => {
                        filter.push(c);
                        refilter = true;
                    }
                    _ => {}
                }
                if refilter {
                    list = coxswain_core::features::list(&self.cfg, &filter, false);
                    (cursor, said) = (0, None);
                }
                self.dialog = Some(Dialog::Features { filter, list, cursor, said, back });
            }
            Dialog::Manual { mut filter, mut rows, mut cursor, back } => {
                let last = rows.len().saturating_sub(1);
                let mut refilter = false;
                match (key.code, ch) {
                    _ if esc => return self.dialog = back.map(|b| *b),
                    (KeyCode::Enter, _) if cursor < rows.len() => {
                        let (path, line) = (rows[cursor].path.clone(), rows[cursor].line);
                        let here = Dialog::Manual { filter, rows, cursor, back };
                        return self.manual_page(&path, line, Some(Box::new(here)));
                    }
                    (KeyCode::Up, _) => cursor = cursor.saturating_sub(1),
                    (KeyCode::Down, _) => cursor = (cursor + 1).min(last),
                    (KeyCode::PageUp, _) => cursor = cursor.saturating_sub(10),
                    (KeyCode::PageDown, _) => cursor = (cursor + 10).min(last),
                    (KeyCode::Backspace, _) => refilter = filter.pop().is_some(),
                    (_, Some(c)) => {
                        filter.push(c);
                        refilter = true;
                    }
                    _ => {}
                }
                if refilter {
                    rows = Self::manual_rows(&filter);
                    cursor = 0;
                }
                self.dialog = Some(Dialog::Manual { filter, rows, cursor, back });
            }
            Dialog::Help { scroll } => match key.code {
                KeyCode::Up => self.dialog = Some(Dialog::Help { scroll: scroll.saturating_sub(1) }),
                KeyCode::Down => self.dialog = Some(Dialog::Help { scroll: scroll + 1 }),
                KeyCode::PageUp => self.dialog = Some(Dialog::Help { scroll: scroll.saturating_sub(10) }),
                KeyCode::PageDown => self.dialog = Some(Dialog::Help { scroll: scroll + 10 }),
                _ => {}
            },
            Dialog::Message { .. } => {}
            // Its keys come raw, before this (`key_seen`).
            d @ Dialog::Keys { .. } => self.dialog = Some(d),
            Dialog::Refused { line, .. } if key.code == KeyCode::Enter => match Config::path() {
                Some(path) => self.edit_at(&path, line),
                None => self.status = Some(t!("err.no_config_folder")),
            },
            Dialog::Refused { .. } => {}
            Dialog::Settings(s) => self.settings_key(s, key, action),
            Dialog::Guide(g) => self.guide_key(g, key, esc),
            Dialog::View { mut v, back } => match v.key(key, action) {
                viewer::Outcome::Stay => self.dialog = Some(Dialog::View { v, back }),
                viewer::Outcome::Close => self.dialog = back.map(|b| *b),
                // Shown from inside an archive, no copy: editing waits until it is copied out.
                viewer::Outcome::Edit(file, _) if !file.exists() && coxswain_core::archive::split(&file).is_some() => {
                    let archive = coxswain_core::archive::split(&file).map(|(a, _)| a).unwrap_or_default();
                    // Said in the viewer, which covers the status line.
                    v.say(t!("archive.copy_out_hint", "archive" => archive.file_name().unwrap_or_default().to_string_lossy()));
                    self.dialog = Some(Dialog::View { v, back });
                }
                // Back to the BOM or provenance it was opened from, once the editor ends.
                viewer::Outcome::Edit(file, a) => {
                    self.view_or_edit(a, &file);
                    match &mut self.dialog {
                        Some(Dialog::Edit { back: b, .. }) => *b = back,
                        _ => self.dialog = back.map(|b| *b),
                    }
                }
                // A picker runs no program: the viewer stays, the status line says why.
                viewer::Outcome::Pager(_) if self.pick.is_some() => {
                    self.status = Some(t!("pick.refused"));
                    self.dialog = Some(Dialog::View { v, back });
                }
                // Shown from inside an archive: the pager gets a copy.
                viewer::Outcome::Pager(file) if !file.exists() && coxswain_core::archive::split(&file).is_some() => {
                    match coxswain_core::archive::peek(&file) {
                        Ok(copy) => self.run_on(&pager(), &copy),
                        Err(e) => {
                            self.status = Some(e.to_string());
                            self.dialog = Some(Dialog::View { v, back });
                        }
                    }
                }
                viewer::Outcome::Pager(file) => self.run_on(&pager(), &file),
                // A facts card's file as it is (hex for a model); Esc comes back to the card.
                viewer::Outcome::Original(file) => self.view_in(&file, Some(Box::new(Dialog::View { v, back }))),
                viewer::Outcome::Translate(page) => self.manual_translate(v, back, page),
                viewer::Outcome::Menu => self.manual_menu(v, back),
            },
            Dialog::Preview(v) => self.preview_key(v, key, action),
            Dialog::Edit { mut e, back } => match e.key(key, action) {
                editor::Outcome::Stay => self.dialog = Some(Dialog::Edit { e, back }),
                editor::Outcome::Close => {
                    self.dialog = back.map(|b| *b);
                    self.reload();
                }
                editor::Outcome::Copy(text) => {
                    guide::copy(&text);
                    self.dialog = Some(Dialog::Edit { e, back });
                }
            },
            Dialog::Compare(mut v) => match v.key(key, action) {
                compare::Outcome::Stay => self.dialog = Some(Dialog::Compare(v)),
                compare::Outcome::Close | compare::Outcome::Save => self.reload(),
            },
            Dialog::Replace(mut v) => match v.key(key, action) {
                replace::Outcome::Stay => self.dialog = Some(Dialog::Replace(v)),
                replace::Outcome::Close => {}
            },
            Dialog::Attrs(mut v) => match v.key(key, action) {
                attrs::Outcome::Stay => self.dialog = Some(Dialog::Attrs(v)),
                attrs::Outcome::Close => {}
            },
            Dialog::Sync(mut v) => match v.key(key, action) {
                sync::Outcome::Stay => self.dialog = Some(Dialog::Sync(v)),
                sync::Outcome::Close => {}
            },
            Dialog::GitConfig(mut v) => match v.key(key, action) {
                git_config::Outcome::Stay => self.dialog = Some(Dialog::GitConfig(v)),
                git_config::Outcome::Close => {}
                git_config::Outcome::Edit(file) => self.view_or_edit(Action::Edit, &file),
                git_config::Outcome::Copy(line) => {
                    guide::copy(&line);
                    self.status = Some(t!("gitconfig.copied", "line" => line));
                    self.dialog = Some(Dialog::GitConfig(v));
                }
                git_config::Outcome::Tool => self.git_tool(),
                git_config::Outcome::Say(said) => {
                    self.status = Some(said);
                    self.dialog = Some(Dialog::GitConfig(v));
                }
            },
            Dialog::Space(mut v) => match v.key(key, action) {
                space::Outcome::Stay => self.dialog = Some(Dialog::Space(v)),
                space::Outcome::Close => {}
                space::Outcome::Go(path) => self.reveal(&path),
                space::Outcome::Hand(a, path) => {
                    // A picker only chooses: Space's Delete and Edit are refused there too.
                    if self.pick.is_some() && coxswain_core::pick::changes_files(a) {
                        self.status = Some(t!("pick.refused"));
                        self.dialog = Some(Dialog::Space(v));
                    } else if a == Action::Delete {
                        // That file, by its path: not whatever the panel's cursor is on (a hidden
                        // file is not in the list).
                        self.space_back = Some((v, path.clone()));
                        self.ask_delete(vec![path], false);
                    } else if a == Action::View {
                        // In the built-in viewer (or the user's own), Space shown again after it.
                        self.source(&path, Dialog::Space(v));
                    } else {
                        self.space_back = Some((v, path.clone()));
                        self.view_or_edit(a, &path);
                    }
                }
            },
        }
    }

    fn run_user(&mut self, u: &config::UserCommand) {
        let p = self.panel();
        let file = p.current().filter(|e| !e.is_parent()).map(|e| e.path);
        let marked: Vec<PathBuf> = p.marked_entries().into_iter().map(|e| e.path).collect();
        match u.expand(&p.dir, file.as_deref(), &marked) {
            // A name may reach a program that reads it as code: the command is shown first.
            Ok(line) if line.ask => {
                let text = format!("{}\n\n{}", t!("usermenu.ask"), coxswain_core::menu_rule::shown(&line));
                self.dialog = Some(Dialog::RunUser { title: u.label.clone(), text, line, dir: p.dir.clone(), wait: u.wait, fits: false });
            }
            Ok(line) => self.run = Some(Run::Shell { line, typed: false, dir: p.dir.clone(), wait: u.wait }),
            Err(e) => self.status = Some(e),
        }
    }

    /// A script from F2's scripts folder, on the marked files or else the file under the cursor,
    /// as full paths; the output stays until a key is pressed.
    fn run_script(&mut self, script: &Path) {
        let p = self.panel();
        let file = p.current().filter(|e| !e.is_parent()).map(|e| e.path);
        let marked: Vec<PathBuf> = p.marked_entries().into_iter().map(|e| e.path).collect();
        match coxswain_core::user_menu::script_line(script, file.as_deref(), &marked) {
            Ok(line) => self.run = Some(Run::Shell { line, typed: false, dir: p.dir.clone(), wait: true }),
            Err(e) => self.status = Some(e),
        }
    }

    /// Text the terminal pasted (bracketed paste): into the editor as it is; anywhere else
    /// as the keys it was typed with before, a line break as Enter.
    fn on_paste(&mut self, text: &str) {
        self.idle = Instant::now();
        if self.pick.is_some() {
            return;
        }
        if let Some(Dialog::Edit { e, .. }) = &mut self.dialog {
            return e.paste(text);
        }
        // Files dropped on the terminal come as their paths: copy or move them into the panel.
        if self.dialog.is_none()
            && self.cmdline.is_empty()
            && let Some(src) = coxswain_core::drag::dropped(text)
        {
            return self.dropped(src);
        }
        for c in text.replace("\r\n", "\n").chars() {
            let code = match c {
                '\n' | '\r' => KeyCode::Enter,
                '\t' => KeyCode::Tab,
                c => KeyCode::Char(c),
            };
            self.key_typed(Key::new(code, false, false, false));
        }
    }

    /// The menu for files dropped on the terminal: Copy here, Move here.
    fn dropped(&mut self, src: Vec<PathBuf>) {
        let dir = self.panel().dir.clone();
        if let Some(key) = coxswain_core::drag::read_only(&dir) {
            return self.status = Some(t!(key));
        }
        let folder = dir.file_name().map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned());
        let title = t!("app.drop_title", "what" => Self::describe(&src), "folder" => ui::printable(&folder));
        let item = |key: &str, label, mv| MenuItem { key: key.into(), label, run: MenuRun::Drop(src.clone(), mv), group: None };
        let items = vec![item("c", t!("app.copy_here"), false), item("m", t!("app.move_here"), true)];
        self.dialog = Some(Dialog::Menu { title, filter: String::new(), items, cursor: 0, direct: true, feature: "drag_and_drop", back: None });
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        self.idle = Instant::now();
        // Aimed at the preview whose change is being saved, which takes none.
        if self.holding() {
            return;
        }
        self.hint_stale = true;
        if let Some(Dialog::View { v, .. }) = &mut self.dialog {
            match m.kind {
                MouseEventKind::ScrollUp => v.scroll(-3),
                MouseEventKind::ScrollDown => v.scroll(3),
                _ => {}
            }
            return;
        }
        if let Some(Dialog::Compare(v)) = &mut self.dialog {
            match m.kind {
                MouseEventKind::ScrollUp => v.scroll(-3),
                MouseEventKind::ScrollDown => v.scroll(3),
                _ => {}
            }
            return;
        }
        if let Some(Dialog::Edit { e, .. }) = &mut self.dialog {
            match m.kind {
                MouseEventKind::ScrollUp => e.scroll(-3),
                MouseEventKind::ScrollDown => e.scroll(3),
                _ => {}
            }
            return;
        }
        // A tab line: a click shows the tab, a middle click closes it.
        if self.dialog.is_none()
            && let Some((side, i)) = (0..2).find_map(|side| {
                let (row, spans) = self.tab_hits[side].as_ref()?;
                row.contains((m.column, m.row).into()).then(|| (side, spans.iter().find(|&&(a, b, _)| (a..b).contains(&m.column)).map(|&(.., i)| i)))
            })
        {
            match (m.kind, i) {
                (MouseEventKind::Down(MouseButton::Left), Some(i)) => self.show_tab(side, i),
                (MouseEventKind::Down(MouseButton::Middle), Some(i)) => {
                    self.active = side;
                    if self.tabs[side].active == i {
                        self.tab_action(Action::CloseTab);
                    } else {
                        // One not shown: the one shown stays as it is.
                        self.park(side);
                        drop(self.tabs[side].close(i));
                        self.unpark(side);
                        self.save_tabs();
                    }
                }
                (MouseEventKind::ScrollUp | MouseEventKind::ScrollDown, _) => {
                    self.active = side;
                    self.tab_action(if m.kind == MouseEventKind::ScrollUp { Action::PrevTab } else { Action::NextTab });
                }
                _ => {}
            }
            return;
        }
        let Some(side) = (0..2).find(|&i| self.areas[i].contains((m.column, m.row).into())) else { return };
        if self.dialog.is_some() {
            return;
        }
        let area = self.areas[side];
        // The entry clicked: rows start below the border and the column header, and end
        // above the separator and the info line.
        let p = &self.panels[side];
        let i = m.row.checked_sub(area.y + 2).map(usize::from).filter(|&r| r < p.page).map(|r| p.offset + r).filter(|&i| i < p.entries.len());
        if m.kind == MouseEventKind::Down(MouseButton::Left) && m.row == area.y + 1 {
            self.active = side;
            self.last_click = None;
            let w = usize::from(area.width.saturating_sub(2));
            if let Some(key) = m.column.checked_sub(area.x + 1).and_then(|x| ui::header_key(w, usize::from(x)).filter(|_| area.height >= 6)) {
                self.panels[side].sort_by(key);
            }
            return;
        }
        match m.kind {
            MouseEventKind::ScrollUp => self.panels[side].move_cursor(-3),
            MouseEventKind::ScrollDown => self.panels[side].move_cursor(3),
            MouseEventKind::Down(MouseButton::Left) => {
                self.active = side;
                if let Some(i) = i {
                    self.panels[side].cursor = i;
                    let double = self.last_click.is_some_and(|(t, x, y)| t.elapsed() < Duration::from_millis(400) && (x, y) == (m.column, m.row));
                    self.last_click = Some((Instant::now(), m.column, m.row));
                    if double {
                        self.last_click = None;
                        if self.pick.is_some() {
                            self.pick_choose(false);
                        } else {
                            self.open();
                        }
                    }
                }
            }
            // Marks the row, as in NC; or, with `right_click = "menu"`, puts the cursor on it
            // and opens the action menu.
            MouseEventKind::Down(MouseButton::Right) => {
                self.active = side;
                let Some(i) = i else { return };
                if !self.cfg.right_click_menu(false) {
                    return self.panels[side].toggle_mark(i);
                }
                self.panels[side].cursor = i;
                self.action_menu();
            }
            _ => {}
        }
    }

    /// What changed on disk, once it has settled: a panel whose folder changed is read again
    /// (the cursor stays on its name), and git's line when anything did, its `.git` too.
    fn follow_disk(&mut self) {
        // Worked out again only for other folders or repositories: the bin is read and `.git`
        // looked for once per folder, not at every tick.
        let dirs: Vec<PathBuf> = self.panels.iter().map(|p| p.dir.clone()).collect();
        let roots: Vec<PathBuf> = self.panels.iter().filter_map(|p| p.git.as_ref()).map(|g| g.root.clone()).collect();
        if self.watch_for.0 != dirs || self.watch_for.1 != roots {
            let mut want = dirs.clone();
            // A panel in the bin follows the bin's own folders.
            let bin_dirs = if dirs.iter().any(|d| coxswain_core::bin::is_bin(d)) { coxswain_core::bin::watch() } else { vec![] };
            want.extend(bin_dirs.iter().cloned());
            // Jujutsu's operation heads change with every jj command.
            want.extend(roots.iter().flat_map(|r| [r.join(".git"), r.join(".hg/store"), r.join(".jj/repo/op_heads/heads")]).filter(|g| g.is_dir()));
            want.dedup();
            self.watch.set(want);
            self.watch_for = (dirs, roots, bin_dirs);
        }
        let paths = self.watch.changed();
        if paths.is_empty() {
            return;
        }
        let stale = self.forget(&paths);
        let sides = git_sides(&self.panels, &paths);
        for (side, stale) in stale.into_iter().enumerate() {
            let dir = &self.panels[side].dir;
            let bin_dirs = &self.watch_for.2;
            let in_bin = !bin_dirs.is_empty() && coxswain_core::bin::is_bin(dir) && !coxswain_core::fs::changed_dirs(bin_dirs, &paths).is_empty();
            let reread = in_bin || !coxswain_core::fs::changed_dirs(std::slice::from_ref(dir), &paths).is_empty();
            if reread {
                self.load(side, None);
            }
            if reread || stale {
                self.measure(side);
            }
        }
        self.refresh_git(&sides);
    }

    /// Git results and index progress, polled between events.
    /// The hint for what is under the cursor, worked out again when that changes. Not while
    /// typing, in quick search, a dialog, or with something on the status line: it would be
    /// counted as shown without being seen.
    fn follow_hint(&mut self) {
        if !self.cfg.hints {
            return self.hint = None;
        }
        if self.dialog.is_some() || self.status.is_some() || self.quick.is_some() || !self.cmdline.is_empty() || !self.hint_stale {
            return;
        }
        self.hint_stale = false;
        let s = coxswain_core::menu::Subject { whisper: self.cfg.search.whisper, tabs: self.tabs[self.active].len(), ..self.panel().subject() };
        if self.hint_for.as_ref() == Some(&s) {
            return;
        }
        let last = self.hint_for.as_ref().zip(self.hint.as_ref().map(|h| h.0));
        self.hint = coxswain_core::menu::hint(&s, &self.cfg, last);
        self.hint_for = Some(s);
    }

    /// What Enter does on the entry under the cursor, worked out again when it is another one.
    fn follow_enter(&mut self) {
        while let Ok((path, line)) = self.enter_rx.try_recv() {
            // The look at another entry kept this one's back: it is looked at now.
            self.enter_on = self.enter_on.take().and_then(|(on, was)| if on == path { Some((on, line)) } else { was.is_some().then_some((on, was)) });
        }
        let Some(e) = self.panel().current().filter(|e| !e.is_parent()) else { return self.enter_on = None };
        if self.enter_on.as_ref().is_some_and(|(p, _)| *p == e.path) {
            return;
        }
        use coxswain_core::enter;
        // A tar or a `.bin` is read for it: no line until its disk answers, however late (`tick`).
        let tx = self.enter_tx.clone();
        let (dir, path, on, is_dir) = (self.panel().dir.clone(), e.path.clone(), e.path.clone(), e.is_dir);
        let label = coxswain_core::clouds::answered_then(coxswain_core::clouds::LookFor::KeyLine, vec![dir.clone()], move |_| {
            let place = if coxswain_core::archive::split(&dir).is_some() { enter::Place::Archive } else { enter::Place::Disk };
            enter::key_line(&path, is_dir, place)
        }, move |line| _ = tx.send((on, line.clone())))
        .flatten();
        self.enter_on = Some((e.path.clone(), label));
    }

    /// The git facts of the repository under each panel's cursor (`Panel::facts_dir`), read on
    /// a thread when the cursor comes to it: never for a whole listing.
    fn follow_facts(&mut self) {
        for p in &mut self.panels {
            let Some(at) = p.facts_dir() else { continue };
            if p.facts.as_ref().is_some_and(|(d, _)| *d == at) {
                continue;
            }
            if p.facts_seen.as_ref() != Some(&at) {
                p.facts_seen = Some(at);
                continue;
            }
            p.facts = Some((at.clone(), None));
            // The panel's own repository has its status already.
            let st = p.current().filter(|e| e.is_parent()).and(p.git.clone());
            // Where they apply, the keys that fetch and pull (both reach the remote).
            let keys = st.as_ref().filter(|g| coxswain_core::remote::fetches(g.summary.system)).map(|_| {
                let k = |a| self.cfg.tty_key(a).unwrap_or("").to_string();
                t!("remote.keys", "fetch" => k(Action::Fetch), "pull" => k(Action::Pull))
            });
            let (tx, g, dir) = (self.git_tx.clone(), self.glyphs.clone(), p.dir.clone());
            std::thread::spawn(move || {
                // On `..` the git line on the border shows the first line already.
                let (f, skip) = match st {
                    Some(st) => (Some(st.facts(&g)), 1),
                    None => (git::facts(&at, &g), 0),
                };
                let line = f.map(|f| f.lines()[skip..].iter().cloned().chain(keys).collect::<Vec<_>>().join(" · "));
                let _ = tx.send((dir, Git::Facts(at, line)));
            });
        }
    }

    fn tick(&mut self, last_state: &mut State) {
        self.poll_saving();
        self.poll_folders();
        self.poll_later();
        while let Ok((dir, place)) = self.place_rx.try_recv() {
            for p in self.panels.iter_mut().filter(|p| p.place.as_ref().is_some_and(|(d, _)| *d == dir)) {
                p.place = Some((dir.clone(), place.clone()));
            }
        }
        if let Some(Dialog::Replace(v)) = &mut self.dialog
            && let Some(done) = v.poll()
        {
            self.dialog = None;
            self.replaced(done);
        }
        if let Some(Dialog::Attrs(v)) = &mut self.dialog
            && let Some(done) = v.poll()
        {
            self.dialog = None;
            self.attrs_done(done);
        }
        if let Some(Dialog::Sync(v)) = &mut self.dialog
            && let Some(done) = v.poll()
        {
            self.dialog = None;
            self.sync_done(done);
        }
        if matches!(self.dialog, Some(Dialog::Search { .. })) && self.slow.0.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            self.slow = (Some(Instant::now()), coxswain_core::setup::poor(&self.cfg.search, false));
        }
        self.follow_hint();
        self.follow_enter();
        self.follow_facts();
        if let Ok((v, how)) = self.update_rx.try_recv() {
            use coxswain_core::update::{Upgrade, RELEASES_URL};
            self.status = Some(match how {
                Some(Upgrade { cmd, lags: Some(channel), .. }) => t!("status.update_lags", "version" => v, "how" => cmd, "channel" => channel),
                up => t!("status.update", "version" => v, "how" => up.map_or(RELEASES_URL, |u| u.cmd)),
            });
        }
        while let Ok((dir, folder, bytes)) = self.sizes_rx.try_recv() {
            for p in self.panels.iter_mut().filter(|p| p.dir == dir) {
                p.sized(folder.clone(), bytes);
            }
        }
        // At most four sorts a second while a folder of thousands is measured.
        for p in &mut self.panels {
            if p.resort_due.is_some_and(|at| at.elapsed() >= Duration::from_millis(250)) {
                p.resort();
            }
        }
        while let Ok((generation, now)) = self.search_rx.try_recv() {
            self.search_got = generation;
            if generation != self.search_gen {
                continue;
            }
            let Some(Dialog::Search { query, chip, .. }) = &self.dialog else { continue };
            let rows = self.find_rows(query, *chip, &now);
            // After Enter on the not-plugged-in line the cursor stays on it.
            let on_away = self.find_away_gen.take() == Some(generation);
            let start = rows.iter().position(|r| matches!(r, Row::Away { .. })).filter(|_| on_away).unwrap_or_else(|| find::start(query, &rows));
            if let Some(Dialog::Search { found, cursor, offset, .. }) = &mut self.dialog {
                (*found, *cursor, *offset) = (now, start, 0);
            }
        }
        // Find open: the chat model is asked whether it can answer, once per opening.
        let model = &self.cfg.search.ask_model;
        if matches!(self.dialog, Some(Dialog::Search { .. })) && find::ask_ready(&self.cfg.search).is_ok() && self.ask_checked.as_ref() != Some(model) {
            self.ask_checked = Some(model.clone());
            self.ask_problem = None;
            let (tx, rx) = mpsc::channel();
            let cfg = self.cfg.search.clone();
            std::thread::spawn(move || tx.send(coxswain_core::meaning::chat_problem(&cfg, false)));
            self.ask_check_rx = Some(rx);
        }
        if let Some(problem) = self.ask_check_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.ask_problem = problem;
            self.ask_check_rx = None;
        }
        self.translate_poll();
        while let Some(msg) = self.ask_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            let Some(turn) = self.chat.last_mut() else { break };
            match msg {
                AskMsg::Sources(paths, similar, read, away) => (turn.sources, turn.similar, turn.read, turn.away) = (paths, similar, read, away),
                AskMsg::Piece(text) => turn.piece(&text),
                AskMsg::Done(done) => {
                    turn.end();
                    turn.error = done.err();
                    self.ask_rx = None;
                }
            }
        }
        #[cfg(feature = "plugins")]
        self.plugin_poll();
        if let Some(Dialog::Settings(s)) = &mut self.dialog
            && let Some(changes) = s.poll()
            && let Some(Dialog::Settings(s)) = self.dialog.take()
        {
            self.settings_save(s, changes);
        }
        // A large PGN in a locked archive, read as it unpacks: its password asked for, then read again.
        if let Some(Dialog::Preview(v)) = &self.dialog
            && let Some(path) = v.locked()
        {
            self.dialog = None;
            let wrong = coxswain_core::archive::split(&path).is_some_and(|(a, _)| coxswain_core::archive::has_password(&a));
            let label = t!(if wrong { "archive.locked_again" } else { "archive.locked_label" });
            self.input(&t!("archive.locked_title"), label, String::new(), Prompt::Peek(path));
        }
        if let Some(Dialog::View { v, .. }) = &mut self.dialog {
            v.poll();
        }
        // A preview in blocks that asked for another file's (a game Find this position found
        // there): that one, in its place.
        if let Some(Dialog::Preview(v)) = &mut self.dialog
            && let Some((path, state)) = v.take_open()
        {
            self.open_preview_at(&path, &state);
        }
        // A busy preview in blocks ticks; one left alone stops. Under its menus too.
        match &mut self.dialog {
            Some(Dialog::Preview(v)) => v.poll(),
            Some(Dialog::Menu { back: Some(b), .. }) => {
                if let Dialog::Preview(v) = &mut **b {
                    v.poll();
                }
            }
            _ => {}
        }
        if let Some(Dialog::Edit { e, .. }) = &mut self.dialog {
            e.poll();
        }
        // The editor, and a preview whose change is being saved, are put aside while the jobs below
        // report: a box one opens waits for it.
        let editing = if matches!(self.dialog, Some(Dialog::Edit { .. })) || self.holding() && matches!(self.dialog, Some(Dialog::Preview(_))) { self.dialog.take() } else { None };
        // A fetch whose thread ended without a word (it panicked) frees F3 again.
        let fetched = match self.storage_rx.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(r)) => Some(r),
            Some(Err(mpsc::TryRecvError::Disconnected)) => Some(Err(std::io::Error::other(t!("storage.bad_answer")))),
            _ => None,
        };
        if let Some(r) = fetched {
            self.storage_rx = None;
            match r {
                Ok(copy) => {
                    self.status = None;
                    self.view_or_edit(Action::View, &copy);
                }
                Err(e) => self.status = Some(e.to_string()),
            }
        }
        if let Some(r) = self.props_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.props_rx = None;
            if self.status.as_deref() == Some(t!("app.reading_properties").as_str()) {
                self.status = None;
            }
            match r {
                Ok(p) => {
                    let title = p.path.file_name().map_or_else(|| p.path.display().to_string(), |n| n.to_string_lossy().into_owned());
                    let next = coxswain_core::disk_image::next_line(self.key_label(Action::Open), self.key_label(Action::Settings), self.key_label(Action::ActionMenu));
                    self.dialog = Some(Dialog::Message { title, text: ui::properties(&p, self.key_label(Action::Snapshots), &next) });
                }
                Err(e) => self.dialog = Some(failure(t!("action.properties"), &e)),
            }
        }
        while let Ok((dir, keep, r)) = self.list_rx.try_recv() {
            self.listed(dir, keep, r);
        }
        self.poll_job();
        self.poll_searchable();
        self.poll_searchable_plan();
        self.poll_export();
        self.poll_export_plan();
        self.poll_media();
        self.poll_media_plan();
        self.poll_long_files_plan();
        self.poll_ebook();
        self.poll_ebook_plan();
        #[cfg(feature = "plugins")]
        self.settle_plugins();
        #[cfg(feature = "plugins")]
        #[cfg(feature = "plugins")]
        self.poll_plugin_open();
        self.poll_work();
        self.poll_remote();
        self.poll_transcribe_plan();
        self.poll_viruses();
        self.poll_viruses_plan();
        if let Some(e) = editing
            && let Some(d) = self.dialog.replace(e)
        {
            self.waiting.push(d);
        }
        if self.dialog.is_none() && !self.waiting.is_empty() && !self.holding() {
            self.dialog = Some(self.waiting.remove(0));
        }
        self.follow_disk();
        while let Ok((dir, news)) = self.git_rx.try_recv() {
            for p in self.panels.iter_mut().filter(|p| p.dir == dir) {
                match &news {
                    Git::Status(st) => {
                        // Read again: the facts too, when they are this repository's (on `..`).
                        if p.facts.as_ref().is_some_and(|(d, _)| p.git.iter().chain(st.as_deref()).any(|g| g.root == *d)) {
                            p.facts = None;
                        }
                        (p.git, self.hint_stale) = (st.as_deref().cloned(), true);
                    }
                    Git::Last(last) => p.last = last.clone(),
                    Git::Zfs(f) => (p.zfs, self.hint_stale) = (f.as_deref().cloned(), true),
                    Git::Package(name) => p.package = name.clone(),
                    Git::Facts(at, line) => {
                        if p.facts.as_ref().is_some_and(|(d, _)| d == at) {
                            p.facts = Some((at.clone(), line.clone()));
                        }
                    }
                }
            }
        }
        // Find open: asked again when the index is ready. Only then, as each asking is a
        // round trip to the helper.
        if matches!(self.dialog, Some(Dialog::Search { .. })) {
            let state = self.index.state();
            if state != *last_state {
                *last_state = state;
                self.search_now();
            }
        }
        // Space comes back once View, Edit or Delete is done with its file.
        if self.dialog.is_none() && self.job.is_none() && self.run.is_none()
            && let Some((mut v, path)) = self.space_back.take()
        {
            if std::fs::symlink_metadata(&path).is_err() {
                v.gone(&path);
            }
            self.dialog = Some(Dialog::Space(v));
        }
        // Last, so a notice it shows is not written over in the same round.
        self.tell();
    }
}

/// The letter a key types, if it types one. Alt Gr letters (@ { \ € on German and Nordic
/// keyboards, ą ł on Polish) come from Windows terminals as Ctrl+Alt with the letter itself,
/// which is never one of the plain letters or digits a Ctrl+Alt shortcut uses.
fn typed(key: &Key) -> Option<char> {
    match key.code {
        KeyCode::Char(c) if !key.ctrl && !key.alt => Some(if key.shift { c.to_ascii_uppercase() } else { c }),
        KeyCode::Char(c) if key.ctrl && key.alt && !c.is_ascii_alphanumeric() && !c.is_control() => Some(c),
        _ => None,
    }
}

fn to_key(ev: KeyEvent) -> Option<Key> {
    if ev.kind == KeyEventKind::Release {
        return None;
    }
    let m = ev.modifiers;
    let (ctrl, alt, shift) = (m.contains(KeyModifiers::CONTROL), m.contains(KeyModifiers::ALT), m.contains(KeyModifiers::SHIFT));
    let code = match ev.code {
        CK::F(n) => KeyCode::F(n),
        CK::Char(c) => KeyCode::Char(c),
        CK::Enter => KeyCode::Enter,
        CK::Esc => KeyCode::Esc,
        CK::Tab => KeyCode::Tab,
        CK::BackTab => return Some(Key::new(KeyCode::Tab, ctrl, alt, true)),
        CK::Backspace => KeyCode::Backspace,
        CK::Delete => KeyCode::Delete,
        CK::Insert => KeyCode::Insert,
        CK::Home => KeyCode::Home,
        CK::End => KeyCode::End,
        CK::PageUp => KeyCode::PageUp,
        CK::PageDown => KeyCode::PageDown,
        CK::Up => KeyCode::Up,
        CK::Down => KeyCode::Down,
        CK::Left => KeyCode::Left,
        CK::Right => KeyCode::Right,
        CK::Menu => KeyCode::Menu,
        _ => return None,
    };
    Some(Key::new(code, ctrl, alt, shift))
}

/// Leave the TUI, run `f` on the plain terminal, and come back.
fn suspended(term: &mut DefaultTerminal, f: impl FnOnce()) -> std::io::Result<()> {
    use ratatui::crossterm::event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture};
    let mut out = std::io::stdout();
    // Bracketed paste where the terminal has it (not the old Windows console).
    let _ = execute!(out, DisableBracketedPaste);
    execute!(out, DisableMouseCapture, terminal::LeaveAlternateScreen, cursor::Show)?;
    terminal::disable_raw_mode()?;
    f();
    terminal::enable_raw_mode()?;
    execute!(out, terminal::EnterAlternateScreen, EnableMouseCapture)?;
    let _ = execute!(out, EnableBracketedPaste);
    term.clear()
}

fn run_shell(line: &Line, typed: bool, dir: &Path, wait: bool) {
    println!("{}", shell_banner(line, dir));
    let c = if typed { coxswain_core::tools::typed_line(&line.cmd) } else { line.command() };
    let sh = c.get_program().to_string_lossy().into_owned();
    if let Err(e) = run_in(c, dir, wait) {
        println!("coxswain: {}: {}", ui::printable(&sh), ui::printable(&e.to_string()));
    }
}

/// The `folder> line` printed before a command runs, its control characters as `?`: a file
/// or folder named with an escape sequence would otherwise talk to the terminal (#1813).
fn shell_banner(line: &Line, dir: &Path) -> String {
    format!("{}> {}", ui::printable(&dir.display().to_string()), ui::printable(&line.shown()))
}

/// `c` (a shell and its line), on the plain terminal. Ctrl+C there interrupts the whole
/// foreground process group, Coxswain included: it is ignored here meanwhile, and the child
/// gets it as usual.
fn run_in(mut c: std::process::Command, dir: &Path, wait: bool) -> std::io::Result<()> {
    c.current_dir(dir);
    #[cfg(unix)]
    let before = unsafe {
        use std::os::unix::process::CommandExt;
        c.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            Ok(())
        });
        (libc::signal(libc::SIGINT, libc::SIG_IGN), libc::signal(libc::SIGQUIT, libc::SIG_IGN))
    };
    let status = c.status();
    if wait && status.is_ok() {
        print!("\n{}", t!("tui.press_enter"));
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGINT, before.0);
        libc::signal(libc::SIGQUIT, before.1);
    }
    status.map(drop)
}

fn main_loop(term: &mut DefaultTerminal, app: &mut App) -> std::io::Result<()> {
    let mut state = app.index.state();
    // A command has run: Ctrl+O shows its output, or says there is none yet.
    let mut ran = false;
    // A file operation still running when asked to quit finishes first: cut short, it
    // would leave half a file behind. A second Quit lets it go (`Action::Quit`).
    while !app.quit || app.job.is_some() || app.searchable.is_some() || app.media.is_some() || app.ebook.is_some() || app.work.is_some() || app.export.is_some() || app.viruses.is_some() || app.remote.is_some() || app.saving.is_some() {
        // An error on the status line in plain words, its first line only; the whole of it
        // goes to helper.log.
        if let Some(s) = &app.status {
            let p = coxswain_core::fs::plain(s);
            if &p != s {
                app.status = Some(p);
            }
        }
        app.draw(term)?;
        match app.run.take() {
            Some(Run::Shell { line, typed, dir, wait }) => {
                suspended(term, || run_shell(&line, typed, &dir, wait))?;
                ran = true;
                // The setup guide, run from Find, changes the search settings.
                // An entry added to the user menu shows at once.
                if let Ok(cfg) = Config::load() {
                    app.cfg.search = cfg.search;
                    app.slow.0 = None;
                    app.cfg.user_menu = cfg.user_menu;
                }
                // A model downloaded from Settings shows there.
                if let Some(Dialog::Settings(s)) = &mut app.dialog {
                    s.models = None;
                }
                app.reload();
            }
            Some(Run::ShowOutput) => suspended(term, || {
                // A line under the output says what happened; any key returns to the panels
                // and takes the line away again.
                use ratatui::crossterm::style::{Attribute, Print, SetAttribute};
                let _ = terminal::enable_raw_mode();
                let mut out = std::io::stdout();
                if cursor::position().is_ok_and(|(x, _)| x > 0) {
                    let _ = execute!(out, Print("\r\n"));
                }
                let say = t!(if ran { "tui.panels_hidden" } else { "tui.panels_hidden_none" });
                let _ = execute!(out, SetAttribute(Attribute::Reverse), Print(say), SetAttribute(Attribute::Reset));
                // A read that fails (the terminal gone) ends the wait too, rather than spin.
                while event::read().is_ok_and(|e| !matches!(e, Event::Key(k) if k.kind == KeyEventKind::Press)) {}
                let _ = execute!(out, Print("\r"), terminal::Clear(terminal::ClearType::CurrentLine));
                let _ = terminal::disable_raw_mode();
            })?,
            None => {}
        }
        // Quicker while a search or an answer is out, so it shows as soon as it comes.
        let waiting = app.search_got != app.search_gen
            || app.ask_rx.is_some()
            || app.translating.is_some()
            || app.ask_check_rx.is_some()
            || matches!(&app.dialog, Some(Dialog::View { v, .. }) if v.busy())
            || matches!(&app.dialog, Some(Dialog::Edit { e, .. }) if e.busy())
            || matches!(&app.dialog, Some(Dialog::Compare(v)) if v.busy())
            || matches!(&app.dialog, Some(Dialog::Preview(v)) if v.busy())
            || app.saving.is_some();
        // At once while keys typed during a save are still to be done.
        if event::poll(Duration::from_millis(if !app.held.is_empty() && app.saving.is_none() { 0 } else if waiting { 30 } else { 200 }))? {
            let first = event::read()?;
            // An Esc read in one go with the key after it took that key's Esc too (crossterm):
            // the key is put back together rather than typed as its letters.
            let rest = match &first {
                Event::Key(k) if k.code == CK::Esc && k.kind == KeyEventKind::Press && k.modifiers.is_empty() => {
                    split_escape::after_esc(|| event::poll(Duration::ZERO).unwrap_or(false).then(event::read).and_then(Result::ok))
                }
                _ => Vec::new(),
            };
            for e in std::iter::once(first).chain(rest) {
                match e {
                    Event::Key(k) => app.on_key(k),
                    Event::Mouse(m) => app.on_mouse(m),
                    Event::Paste(text) => app.on_paste(&text),
                    _ => {}
                }
            }
        }
        app.tick(&mut state);
    }
    Ok(())
}

const USAGE: &str = "coxswain [LEFT] [RIGHT]      a folder, or a file to open its folder with the cursor on it
  --pick[=FILE] [--folder] [--multiple] [--save NAME] [--filter EXT,EXT] [--start DIR] [--title TEXT]
                  let another program choose files or folders, or a name to save under: the
                  paths go to FILE or to standard output, one per line; exit 0 when chosen,
                  1 when cancelled
  --settings[=AREA|OPTION]  start with Settings open (in the app: F12): search, previews,
                  modules, games, looks, behaviour, keys, privacy, or an option such as
                  show_hidden
  --dump-config   print the full default config (redirect it to the config file to customise)
  --config-path   print where the config file is read from
  --paths         print where everything is kept: config, state, index, search store, models
  --setup-search  set up search inside files, by meaning and Ask, step by step: finds the model
                  servers on this machine and what suits it
  --index-service on|off   start the search helper with your session, or stop doing so
  --reading pause [2h|90m|tomorrow]  the search helper reads nothing for that long, or until
                           --reading resume; for a benchmark, say
  --reading                whether background reading is paused, and until when
  --meaning on|off|delete  search by meaning: download the model and turn it on, turn it off,
                           or turn it off and delete the model
  --meaning ollama [MODEL] meaning read by Ollama here (bge-m3 unless named; pulled if missing)
  --meaning server URL MODEL  meaning read by a server with the OpenAI API (Lemonade, LM Studio)
  --meaning builtin [default|OWNER/REPO[@REVISION]]  the built-in model: the one the search
                           began with, or a model from Hugging Face (a BERT model with
                           model.safetensors and tokenizer.json), downloaded first; every
                           file's vectors are then made again, which is asked first
  --meaning cpu|auto       the built-in model on the CPU only, or on the Mac's GPU (Metal)
                           when it has one (auto, the default)
  --meaning again          read every file again, when what was read is kept but not searched:
                           the model changed under its name, or its server does not say
  --meaning bench [URL MODEL]  time the model on 64 passages and say what the files to go take;
                           with a server and model named, that server is tried instead
  --meaning ask MODEL|off  Ask in Find: the chat model on that server, or on the Chat server
                           of ask_url (Ollama here with the built-in
                           model) that answers questions from your files, or one
                           built in, downloaded once: any GGUF file on Hugging Face as
                           builtin:OWNER/REPO/FILE.gguf (builtin:OWNER/REPO lists its
                           files to pick from), or a suggestion: builtin:qwen3-1.7b,
                           builtin:qwen3-4b or builtin:qwen3-14b;
                           delete: the built-in ones deleted
  --models                 the built-in models on the disk: what each is for, its size and
                           folder, whether it is in use and loaded, when it was last used
  --models delete NAME|unused  delete one (by the name --models shows), or all not in use
  --models update NAME     a newer version of a model named from Hugging Face, downloaded
                           beside the one there, which stays until deleted
  --disk                   every place Coxswain keeps things: its size, where it is, what
                           clearing it costs; what it caused outside its folder too
  --disk clear NAME|rebuildable  clear one (by the name --disk shows: store, index, previews,
                           a model, tectonic, images), or everything that is built again
  --hints reset            show the hints on the command line again, each a few times
  --languages              the languages, by region, and how to help improve a new translation
  --whats-new [all]        what the versions since you last looked brought (all: every version)
  --version
  --help";

/// `--languages`: every language by region, the one in use and the new ones marked.
fn languages() {
    use coxswain_core::i18n::{self, LANGUAGES};
    let cfg = Config::load().unwrap_or_default();
    i18n::set_language(i18n::resolve(&cfg.language));
    let mut group = "";
    for l in LANGUAGES {
        if l.group != group {
            group = l.group;
            println!("{}", t!(group));
        }
        let current = if l.code == i18n::language() { format!("  ({})", t!("app.current")) } else { String::new() };
        let new = if l.new() { format!("  {}", t!("news.new")) } else { String::new() };
        println!("  {:<6} {}{new}{current}", l.code, l.name);
    }
    println!("\nlanguage = \"…\" in {}", Config::path().map(|p| p.display().to_string()).unwrap_or_else(|| "config.toml".into()));
    println!("{}\n{}", t!("settings.language_improve"), i18n::IMPROVE_URL);
}

/// `--whats-new [all]`: the changelog, from the versions not read yet (or this one), then read.
fn whats_new(all: bool) {
    use coxswain_core::notices;
    let unread = notices::unread(&coxswain_core::state::AppState::load());
    let shown = if all {
        notices::changes()
    } else if unread.is_empty() {
        notices::changes().into_iter().take(1).collect()
    } else {
        unread
    };
    for c in shown {
        println!("{}  {}\n  {}\n", c.version, c.date, notices::text(&c));
    }
    let _ = coxswain_core::state::AppState::edit(notices::read);
}

/// `--index-service on|off`: register the search helper with the system, or unregister it; the
/// helper running now makes way for the right one.
fn index_service(on: Option<&str>) {
    use coxswain_core::service;
    let done = match on {
        Some("on") => coxswain_core::tools::this_app().and_then(|exe| service::install(&exe)),
        Some("off") => service::uninstall(),
        _ => return println!("{}", if service::installed() { "on" } else { "off" }),
    };
    if let Err(e) = done {
        eprintln!("coxswain: {e}");
        std::process::exit(1)
    }
    Client::start(&Config::load_search()).restart_now();
}

/// `--reading [pause [TIME]|resume]`: background reading paused by hand, or gone on with. No helper
/// is started for it: one that starts finds the pause.
fn reading(rest: &[String]) {
    use coxswain_core::gentle::pause::{self, For};
    let until = match rest.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => return println!("{}", pause::now().map_or_else(|| t!("reading.goes_on"), pause::text)),
        ["resume"] => None,
        ["pause"] => Some(For::Resumed.until()),
        ["pause", "tomorrow"] => Some(For::Tomorrow.until()),
        ["pause", time] if pause::after(time).is_some() => pause::after(time),
        _ => fail(t!("cli.unknown_value", "value" => rest.join(" "), "option" => "--reading", "values" => "pause, pause 2h, pause 90m, pause tomorrow, resume"), 2),
    };
    if let Err(e) = pause::set(until) {
        fail(e, 1)
    }
    println!("{}", until.map_or_else(|| t!("reading.goes_on"), pause::text));
}

/// A command line option that could not be done: why, and the exit code.
fn fail(e: impl std::fmt::Display, code: i32) -> ! {
    eprintln!("coxswain: {e}");
    std::process::exit(code)
}

/// `coxswain --help`'s lines for plugins, printed after `USAGE` in a build with them (a preview:
/// no release turns the `plugins` feature on yet, #1206).
const PLUGIN_USAGE: &str = "  --plugin install PATH    install a plugin from its folder (plugin.toml and its entry file)
                           or from one .zip holding them: shows what it is and asks first;
                           replaces one installed only when you agree
  --plugin list            the plugins installed, and where
  --plugin remove ID       remove an installed plugin: its own folder only
  --plugin test PLUGIN FILE...  run a plugin (an installed id, a folder or a .zip) on files without the
                           UI: what it read each as, what came back, whether the contract
                           is kept, the fuel and memory used; exit 1 when one failed";

#[cfg(not(feature = "plugins"))]
fn plugin(_: &[String]) {
    fail(t!("plugin.off"), 2)
}

/// `--plugin install|list|remove|test`: plugins by hand (#1195, #1196), a preview.
#[cfg(feature = "plugins")]
fn plugin(rest: &[String]) {
    use coxswain_core::plugins::install::{self, Package};
    use coxswain_core::settings::{count, human};
    // Each text the manifest gives, isolated, so right-to-left letters cannot reorder what is
    // around them.
    let isolate = |s: &str| format!("\u{2068}{s}\u{2069}");
    let usage = || -> ! {
        eprintln!("{PLUGIN_USAGE}");
        std::process::exit(2)
    };
    let (what, args) = rest.split_first().map(|(w, a)| (w.as_str(), a)).unwrap_or(("", &[]));
    match (what, args) {
        ("install", [path]) => {
            let pkg = Package::read(Path::new(path)).unwrap_or_else(|e| fail(e, 1));
            pkg.load().unwrap_or_else(|e| fail(e, 1));
            let m = &pkg.manifest;
            let cfg = Config::load().unwrap_or_default();
            let asked = pkg.asked(&cfg.plugins);
            let width = asked.fields.iter().map(|f| f.1.chars().count()).max().unwrap_or(0);
            for (_, k, v, was) in &asked.fields {
                println!("{k:<width$}  {}", isolate(v));
                // What the installed version says, where this one says otherwise (#1509).
                if let Some(old) = was {
                    println!("{:<width$}  {}", "", t!("plugin.was", "old" => isolate(old)));
                }
            }
            for w in &asked.warnings {
                println!("! {w}");
            }
            let question = match &asked.old {
                Some(old) => t!("plugin.replace_ask", "id" => isolate(&m.id), "old" => old, "new" => m.version),
                None => t!("plugin.install_ask"),
            };
            print!("{question} [y/N] ");
            let _ = std::io::stdout().flush();
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            if !matches!(answer.trim(), "y" | "Y" | "j" | "J") {
                // Compiled when it was loaded above: not kept for a plugin not installed.
                pkg.forget_compiled();
                println!("{}", t!("plugin.cancelled"));
                std::process::exit(1);
            }
            match pkg.install(asked.old.is_some(), Config::path().as_deref()) {
                Ok(at) => println!("{}", t!("plugin.installed", "path" => at.display())),
                Err(e) => fail(e, 1),
            }
        }
        ("list", []) => {
            let all = install::list();
            if all.is_empty() {
                let at = install::folder().map(|p| p.display().to_string()).unwrap_or_default();
                return println!("{}", t!("plugin.none_installed", "path" => at));
            }
            let mut broken = false;
            for p in all {
                match p {
                    Ok((m, dir)) => println!("{} {}  {}  {}", m.id, m.version, isolate(&m.name), dir.display()),
                    Err(e) => {
                        broken = true;
                        eprintln!("coxswain: {e}");
                    }
                }
            }
            if broken {
                std::process::exit(1);
            }
        }
        ("remove", [id]) => match install::remove(id) {
            Ok(()) => {
                println!("{}", t!("plugin.removed", "id" => id));
                // Its choices in [plugins] go with it, as Settings → Plugins does it.
                if let Some(Err(e)) = Config::path().map(|p| coxswain_core::plugins::registry::forget(&p, id)) {
                    fail(e, 1);
                }
            }
            Err(e) => fail(e, 1),
        },
        ("test", [which, files @ ..]) if !files.is_empty() => {
            // An installed id first, then a folder or a .zip: a folder named like a plugin's id (the
            // plugin's own source, say) is given as `./name`.
            let (dir, installed) = match install::installed(which) {
                Some(Ok((_, dir))) => (dir, true),
                Some(Err(e)) => fail(e, 1),
                None if Path::new(which).exists() => (PathBuf::from(which), false),
                None => fail(t!("plugin.not_installed", "id" => which), 1),
            };
            let pkg = Package::read(&dir).unwrap_or_else(|e| fail(e, 1));
            if let Some(why) = install::not_here(&pkg.manifest) {
                fail(why, 1);
            }
            let plugin = pkg.load().unwrap_or_else(|e| fail(e, 1));
            println!("{} {}: {}", pkg.manifest.id, pkg.manifest.version, t!("plugin.test_here"));
            let program = pkg.manifest.kind == coxswain_core::plugins::manifest::Kind::Program;
            if program {
                println!("! {}", if coxswain_core::plugins::registry::sandbox_ready() { t!("plugin.test_sandboxed") } else { t!("plugin.test_program") });
            }
            let limits = coxswain_core::plugins::Limits::default();
            let mut failed = 0;
            for f in files {
                let tried = install::try_file(&pkg.manifest, &pkg.folder(&dir), &plugin, Path::new(f), &limits);
                match &tried.read {
                    Some(k) => println!("\n{f}: {}", t!("plugin.test_read", "kind" => k)),
                    None => println!("\n{f}:"),
                }
                for c in &tried.missing {
                    println!("  {}", t!("plugin.test_companion_missing", "name" => c));
                }
                for l in &tried.shown {
                    println!("  {}", coxswain_core::plugins::content::plain_error(l));
                }
                if tried.failed.is_empty() {
                    println!("  {}", t!("plugin.test_kept"));
                } else {
                    failed += 1;
                    println!("  {}", t!("plugin.test_broken", "max" => coxswain_core::plugins::content::MAX_PROBLEMS));
                    for b in &tried.failed {
                        println!("  - {}", coxswain_core::plugins::content::plain_error(b));
                    }
                }
                // A program has no fuel, and its memory is the system's to hold (`program::MEMORY`).
                if tried.read.is_some() && !program {
                    println!("  {}", t!("plugin.test_usage", "fuel" => count(tried.usage.fuel as usize), "fuel_limit" => count(limits.fuel as usize), "memory" => human(tried.usage.memory as u64), "memory_limit" => human(limits.memory as u64)));
                }
                // What the plugin wrote to stdout and stderr (WASI), the part the host kept: its
                // first lines, each marked so none can pass for one of ours.
                let out = &tried.usage.output;
                if !out.is_empty() {
                    let kept = out.len() as u64;
                    println!("  {}", t!("plugin.test_output", "bytes" => human(kept + tried.usage.output_dropped), "kept" => human(kept)));
                    const LINES: usize = 100;
                    let text = String::from_utf8_lossy(out);
                    let lines: Vec<&str> = text.lines().collect();
                    for l in lines.iter().take(LINES) {
                        println!("    | {}", coxswain_core::plugins::content::plain_error(l));
                    }
                    if lines.len() > LINES {
                        println!("    | … +{}", lines.len() - LINES);
                    }
                }
            }
            println!();
            // A package's compiled code is kept only while it is installed.
            if !installed {
                pkg.forget_compiled();
            }
            if failed > 0 {
                fail(t!("plugin.test_failed", "failed" => failed, "files" => files.len()), 1);
            }
            println!("{}", t!("plugin.test_passed", "files" => files.len()));
        }
        _ => usage(),
    }
}

/// A download, with how far it is on one line.
fn download<T>(get: &dyn Fn(&coxswain_core::meaning::Progress) -> T) -> T {
    let p = std::sync::Arc::new(coxswain_core::meaning::Progress::default());
    let q = p.clone();
    let shown = std::thread::spawn(move || {
        use std::sync::atomic::Ordering;
        while q.total.load(Ordering::Relaxed) == 0 || q.done.load(Ordering::Relaxed) < q.total.load(Ordering::Relaxed) {
            let (done, total) = (q.done.load(Ordering::Relaxed), q.total.load(Ordering::Relaxed).max(1));
            eprint!("\r{}", t!("setup.downloading", "percent" => done * 100 / total));
            if q.cancel.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        eprintln!();
    });
    let done = get(&p);
    p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = shown.join();
    done
}

/// `--meaning on|off|delete`: search by meaning, as Settings in the desktop app does it.
fn meaning(what: Option<&str>, rest: &[String]) {
    use coxswain_core::meaning;
    let fail = |e: String| -> ! { fail(e, 1) };
    let save = |key: &str, value: &str| drop(Config::save_value(&["search", key], value.into()).unwrap_or_else(|e| fail(e)));
    // Another model for the vectors reads every file's meaning again: said, and asked, first.
    let confirm = |change: &dyn Fn(&mut coxswain_core::config::SearchConfig)| {
        let old = Config::load_search();
        let mut new = old.clone();
        change(&mut new);
        if let Some(c) = meaning::change_notice(&old, &new, coxswain_core::helper::vectors_kept()) {
            eprint!("{} {} ", c.why, t!("tui.meaning_change_ask"));
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            if !matches!(answer.trim(), "y" | "Y") {
                std::process::exit(0);
            }
        }
    };
    // What a named model's download takes, said and asked before anything is fetched.
    let agree = |notice: Option<String>| {
        let Some(notice) = notice else { return };
        eprint!("{notice} [y/N] ");
        let mut answer = String::new();
        let read = std::io::stdin().read_line(&mut answer);
        if !matches!(answer.trim(), "y" | "Y") {
            // Nobody to answer (a script): not done, so not a success.
            std::process::exit(if matches!(read, Ok(0) | Err(_)) { 1 } else { 0 });
        }
    };
    match what {
        // Ollama on this machine makes the vectors; the model is pulled when it is not there.
        Some("ollama") => {
            let model = rest.first().map_or("bge-m3", String::as_str);
            confirm(&|c| (c.meaning, c.meaning_engine, c.meaning_url, c.meaning_model) = (true, "ollama".into(), String::new(), model.into()));
            let have = meaning::server_models(false, "", None).unwrap_or_else(|e| fail(e));
            if !have.iter().any(|m| m == model || m.split(':').next() == Some(model)) {
                eprintln!("{}", t!("tui.meaning_pulling", "model" => model));
                meaning::ollama_pull("", model, &meaning::Progress::default()).unwrap_or_else(|e| fail(e.to_string()));
            }
            save("meaning_engine", "ollama");
            save("meaning_url", "");
            save("meaning_model", model);
            Config::save_value(&["search", "meaning"], true.into()).unwrap_or_else(|e| fail(e));
        }
        // Any server with the OpenAI API: `--meaning server http://my-server:8000/api/v1 <model>`.
        Some("server") => {
            let (Some(url), Some(model)) = (rest.first(), rest.get(1)) else { fail(t!("tui.meaning_server_usage")) };
            confirm(&|c| (c.meaning, c.meaning_engine, c.meaning_url, c.meaning_model) = (true, "openai".into(), url.clone(), model.clone()));
            let key = meaning::key_of(&Config::load_search());
            meaning::server_models(true, url, key.as_deref()).unwrap_or_else(|e| fail(e));
            save("meaning_engine", "openai");
            save("meaning_url", url);
            save("meaning_model", model);
            Config::save_value(&["search", "meaning"], true.into()).unwrap_or_else(|e| fail(e));
        }
        // Where the built-in model runs: the Mac's GPU when it can (auto), or the CPU only.
        Some(device @ ("cpu" | "auto")) => save("meaning_device", device),
        // `builtin [default|OWNER/REPO[@REVISION]]`: the built-in model, the one the search began
        // with, or a model from Hugging Face. A named one is downloaded first (that changes
        // nothing), then the change is asked about, since every file's vectors are made again.
        Some("builtin") => {
            let key = match rest.first().map(String::as_str) {
                // One that is not on this machine is asked about and fetched before anything is saved.
                None => {
                    let mut cfg = Config::load_search();
                    cfg.meaning_engine = "builtin".into();
                    if !cfg.meaning_builtin.trim().is_empty() && !meaning::installed_for(&cfg) {
                        agree(coxswain_core::hub_models::embedding_again_notice(&cfg.meaning_builtin).unwrap_or_else(|e| fail(e)));
                        download(&|p| meaning::download_for(&cfg, p)).unwrap_or_else(|e| fail(e.to_string()));
                    }
                    cfg.meaning_builtin
                }
                Some("default") => String::new(),
                Some(name) => {
                    agree(coxswain_core::hub_models::embedding_download_notice(name).unwrap_or_else(|e| fail(e)));
                    download(&|p| coxswain_core::hub_models::embedding_key(name, p)).unwrap_or_else(|e| fail(e))
                }
            };
            confirm(&|c| (c.meaning_engine, c.meaning_builtin) = ("builtin".into(), key.clone()));
            save("meaning_engine", "builtin");
            save("meaning_builtin", &key);
            if !key.is_empty() {
                println!("{}", t!("tui.meaning_named_done", "model" => key.as_str()));
            }
            return meaning(Some("on"), &[]);
        }
        // The model is downloaded for the built-in engine; a server needs none.
        Some("on") => {
            confirm(&|c| c.meaning = true);
            let cfg = Config::load_search();
            if cfg.meaning_engine == "builtin" && !meaning::installed_for(&cfg) {
                if !cfg.meaning_builtin.trim().is_empty() {
                    agree(coxswain_core::hub_models::embedding_again_notice(&cfg.meaning_builtin).unwrap_or_else(|e| fail(e)));
                }
                download(&|p| meaning::download_for(&cfg, p)).unwrap_or_else(|e| fail(e.to_string()));
            }
            Config::save_value(&["search", "meaning"], true.into()).unwrap_or_else(|e| fail(e));
        }
        Some("off") => drop(Config::save_value(&["search", "meaning"], false.into()).unwrap_or_else(|e| fail(e))),
        // The model's speed on a few passages, and what the files to go take at it; another
        // server is tried without a change: `--meaning bench http://my-server:8000/api/v1 <model>`.
        Some("bench") => {
            let saved = Config::load_search();
            let mut cfg = saved.clone();
            if let (Some(url), Some(model)) = (rest.first(), rest.get(1)) {
                (cfg.meaning_engine, cfg.meaning_url, cfg.meaning_model) = ("openai".into(), url.clone(), model.clone());
            }
            let status = Client::start(&saved).status_now();
            println!("{}", meaning::bench_report(&cfg, Some(&status)).unwrap_or_else(|e| fail(e)));
        }
        // What was read is kept and not searched: every file read again with the model in use.
        Some("again") => {
            let client = Client::start(&Config::load_search());
            let held = client.status_now().meaning_held.is_some();
            if held {
                client.read_again().unwrap_or_else(|e| fail(e));
            }
            return println!("{}", if held { t!("tui.meaning_again") } else { t!("tui.meaning_again_none") });
        }
        // As `--models delete` has it: what follows is said first when it is in use.
        Some("delete") => {
            let cfg = Config::load_search();
            let folder = meaning::folder_for(&cfg);
            // Not there, or a part of a download: nothing works with it, so nothing to ask.
            if !meaning::installed_for(&cfg) {
                if cfg.meaning_engine == "builtin" {
                    Config::save_value(&["search", "meaning"], false.into()).unwrap_or_else(|e| fail(e));
                }
                if !folder.as_deref().is_some_and(Path::exists) {
                    return Client::start(&Config::load_search()).restart_now();
                }
            }
            let id = folder.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return models(&["delete".to_string(), id]);
        }
        // Ask: a built-in chat model, or one on the server (Ollama on this machine when the
        // vectors are built in).
        Some("ask") => {
            let Some(model) = rest.first() else { fail(t!("tui.ask_usage")) };
            if model == "off" {
                return save("ask_model", "");
            }
            // The built-in chat models go from the disk, and Ask with them if it used one.
            if model == "delete" {
                let cfg = Config::load_search();
                let instead = coxswain_core::models::instead_of_chat(&cfg);
                if let Some(i) = &instead {
                    if !setup::yes(&format!("{} {}", t!("models.confirm_chat"), i.before)) {
                        return;
                    }
                    coxswain_core::settings::save(&i.changes).unwrap_or_else(|e| fail(e));
                }
                let helper = Client::start(&cfg);
                for m in coxswain_core::chat::MODELS.iter().cloned().chain(coxswain_core::chat::named()) {
                    m.remove(&helper).unwrap_or_else(|e| fail(e.to_string()));
                }
                if instead.is_some() {
                    helper.restart_now();
                }
                return;
            }
            // A Hugging Face repository without a file: its GGUF files listed, one picked.
            let picked;
            let model = match coxswain_core::chat_hub::Name::parse(model) {
                Ok(n) if n.file.is_none() && model.starts_with(coxswain_core::chat::PREFIX) => {
                    picked = pick_gguf(&n.repo);
                    &picked
                }
                Err(why) if model.starts_with(coxswain_core::chat::PREFIX) && coxswain_core::chat::of(model).is_none() => fail(why),
                _ => model,
            };
            // A built-in one is downloaded here, once.
            if let Some(m) = coxswain_core::chat::of(model) {
                if !m.installed() {
                    download(&|p| m.download(p)).unwrap_or_else(|e| fail(e.to_string()));
                }
                return save("ask_model", &m.key());
            }
            let search = Config::load_search();
            // The chat server: `ask_url`'s when one is set, else the one that makes the vectors.
            let view = meaning::chat_view(&search);
            let openai = view.meaning_engine == "openai";
            let url = if view.meaning_engine == "builtin" { "" } else { view.meaning_url.as_str() };
            let have = meaning::server_models(openai, url, meaning::key_of(&view).as_deref()).unwrap_or_else(|e| fail(e));
            if !have.iter().any(|m| m == model || m.split(':').next() == Some(model)) {
                if openai {
                    fail(t!("tui.ask_no_model", "model" => model));
                }
                eprintln!("{}", t!("tui.meaning_pulling", "model" => model));
                meaning::ollama_pull(url, model, &meaning::Progress::default()).unwrap_or_else(|e| fail(e.to_string()));
            }
            // An embedding model, or one the server will not run, is refused before it is saved.
            if let Some(why) = meaning::chat_problem(&coxswain_core::config::SearchConfig { ask_model: model.clone(), ..search }, true) {
                fail(why);
            }
            return save("ask_model", model);
        }
        _ => {
            let search = Config::load_search();
            let on = search.meaning && (search.meaning_engine != "builtin" || meaning::installed_for(&search));
            println!("{}", if on { "on" } else { "off" });
            // The built-in model: on the GPU (Metal) or on the CPU, and why. What was read, when it
            // is kept and not searched.
            let status = Client::start(&search).status_now();
            if let Some(runs) = status.meaning_runs.as_ref().filter(|_| on) {
                println!("{}", t!("settings.meaning_runs", "where" => runs.text()));
            }
            if let Some(held) = status.held_text().filter(|_| on) {
                println!("{held}\n{}: coxswain --meaning again", t!("settings.step.read_again"));
            }
            return;
        }
    }
    Client::start(&Config::load_search()).restart_now();
}

/// The GGUF files of the Hugging Face repository `repo` the built-in models can take, listed
/// with their sizes; the one picked by its number, as `ask_model`.
fn pick_gguf(repo: &str) -> String {
    let files = coxswain_core::chat_hub::gguf_files(repo).unwrap_or_else(|e| fail(e, 1));
    println!("{}", t!("tui.hub_files", "repo" => repo, "host" => coxswain_core::meaning::hub_host_of(&Config::load_search())));
    for (i, f) in files.iter().enumerate() {
        println!("{:>3}  {}  {}", i + 1, f.name, coxswain_core::settings::human(f.size));
    }
    print!("{} ", t!("tui.hub_pick", "n" => files.len()));
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    let Some(f) = answer.trim().parse::<usize>().ok().and_then(|n| files.get(n.wrapping_sub(1))) else { std::process::exit(1) };
    format!("{}{repo}/{}", coxswain_core::chat::PREFIX, f.name)
}

/// The options, and the values each takes after it (none: it takes none, or any words).
const OPTIONS: &[(&str, &[&str])] = &[
    ("--help", &[]),
    ("-h", &[]),
    ("--version", &[]),
    ("-V", &[]),
    ("--dump-config", &[]),
    ("--config-path", &[]),
    ("--paths", &[]),
    ("--languages", &[]),
    ("--hints", &["reset"]),
    ("--whats-new", &["all"]),
    ("--index-service", &["on", "off"]),
    ("--reading", &["pause", "resume"]),
    ("--setup-search", &[]),
    ("--meaning", &["on", "off", "delete", "ollama", "server", "builtin", "cpu", "auto", "again", "ask", "bench"]),
    ("--models", &["delete", "update"]),
    ("--disk", &["clear"]),
    ("--settings", &[]),
    ("--pick", &[]),
    ("--plugin", &["install", "list", "remove", "test"]),
];

/// The edits that turn `a` into `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let here = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != b[j])).min(row[j] + 1).min(here + 1);
            prev = here;
        }
    }
    row[b.len()]
}

/// Why the command line cannot be run: an option or a value not known (with the closest known
/// option), or a folder that is not there. `args` without `--settings`; `cwd` for relative paths.
fn check_args(args: &[String], cwd: &Path) -> Result<(), String> {
    let close = |given: &str, known: &[&str]| known.iter().map(|k| (distance(given, k), *k)).filter(|(d, k)| *d <= 3.max(given.len() / 3) || k.starts_with(given)).min().map(|(_, k)| k.to_string());
    let Some(first) = args.first().filter(|a| *a != helper::ARG) else { return Ok(()) };
    if first.starts_with('-') {
        let name = first.split('=').next().unwrap_or(first);
        let Some((_, values)) = OPTIONS.iter().find(|(o, _)| *o == name && name == first) else {
            let mut said = format!("coxswain: {}", t!("cli.unknown_option", "option" => first));
            if let Some(near) = close(name, &OPTIONS.iter().map(|(o, _)| *o).collect::<Vec<_>>()) {
                said += &format!("\n{}", t!("cli.did_you_mean", "option" => near));
            }
            return Err(format!("{said}\n{}", t!("cli.help_lists")));
        };
        let value = args.get(1).map(String::as_str);
        // `--hints` takes its value; the others may stand alone.
        if first == "--hints" && value.is_none() {
            return Err(format!("coxswain: {}", t!("cli.needs_value", "option" => first, "values" => values.join(", "))));
        }
        if value.is_some_and(|v| !values.is_empty() && !values.contains(&v)) {
            let mut said = format!("coxswain: {}", t!("cli.unknown_value", "value" => value.unwrap_or(""), "option" => first, "values" => values.join(", ")));
            if let Some(near) = value.and_then(|v| close(v, values)) {
                said += &format!("\n{}", t!("cli.did_you_mean", "option" => format!("{first} {near}")));
            }
            return Err(said);
        }
        return Ok(());
    }
    for a in args.iter().take(2) {
        // An option is read first only: after a folder, it is said where it goes.
        if a.starts_with('-') {
            check_args(std::slice::from_ref(a), cwd)?;
            return Err(format!("coxswain: {}\n{}", t!("cli.unknown_option", "option" => a), t!("cli.did_you_mean", "option" => format!("coxswain {a}"))));
        }
        if !resolve(cwd, a).exists() {
            return Err(format!("coxswain: {}", t!("cli.no_folder", "path" => a)));
        }
    }
    Ok(())
}

/// `--models [delete NAME|unused|update NAME]`: the built-in models on the disk, or one deleted
/// (asked first when it is in use: what comes instead is said), or all not in use, or a newer
/// version of a named one downloaded.
fn models(rest: &[String]) {
    use coxswain_core::models::{self, For};
    let cfg = Config::load().unwrap_or_else(|e| fail(e, 2));
    let client = Client::start(&cfg.search);
    client.status_now();
    let entries = models::list(&cfg.search, &client.loaded());
    let human = coxswain_core::settings::human;
    match (rest.first().map(String::as_str), rest.get(1)) {
        (None, _) => {
            if entries.is_empty() {
                println!("{}", t!("models.none"));
            }
            for e in &entries {
                let name = if e.what == For::Leftover { format!("{} ({})", e.name, e.id) } else { e.name.clone() };
                println!("{:<24} {name}\n  {}\n  {}", e.id, e.line(), e.folder.display());
            }
            let unused = models::unused_bytes(&entries);
            if unused > 0 {
                println!("\n{}: coxswain --models delete unused", t!("models.delete_unused", "size" => human(unused)));
            }
        }
        (Some("delete"), Some(name)) if name == "unused" => {
            let gone: Vec<_> = entries.iter().filter(|e| !e.in_use).collect();
            for e in &gone {
                models::delete(e, &client).unwrap_or_else(|err| fail(format!("{}: {err}", e.folder.display()), 1));
            }
            println!("{}", t!("models.deleted_all", "n" => gone.len(), "size" => human(gone.iter().map(|e| e.bytes).sum())));
        }
        (Some("delete"), Some(name)) => {
            let Some(e) = models::find(&entries, name) else { fail(t!("models.no_such", "name" => name), 1) };
            // What follows is said before anything is deleted or saved.
            if e.ask_first("").is_some_and(|why| !setup::yes(&why)) {
                return;
            }
            let instead = models::instead(&cfg.search, e);
            if let Some(i) = &instead {
                coxswain_core::settings::save(&i.changes).unwrap_or_else(|err| fail(err, 1));
            }
            models::delete(e, &client).unwrap_or_else(|err| fail(format!("{}: {err}", e.folder.display()), 1));
            println!("{}", t!("models.deleted", "model" => e.name.as_str(), "size" => human(e.bytes)));
            if let Some(i) = instead {
                println!("{}", i.after);
                client.restart_now();
            }
        }
        (Some("update"), Some(name)) => {
            let Some(e) = models::find(&entries, name) else { fail(t!("models.no_such", "name" => name), 1) };
            let said = download(&|p| models::update(e, p)).unwrap_or_else(|err| fail(err, 1));
            println!("{said}");
            client.restart_now();
        }
        _ => fail(t!("cli.unknown_value", "value" => rest.join(" "), "option" => "--models", "values" => "delete NAME, delete unused, update NAME"), 2),
    }
}

/// `--disk [clear NAME|rebuildable]`: every place Coxswain keeps things, or one cleared (what is
/// outside its folder is listed and asked about first; a model goes as `--models delete` has
/// it), or everything that is built again by itself.
fn disk(rest: &[String]) {
    use coxswain_core::disk::{self, Kind};
    let cfg = Config::load().unwrap_or_else(|e| fail(e, 2));
    let client = Client::start(&cfg.search);
    client.status_now();
    let items = disk::items(&cfg, &client.loaded(), true);
    let name = match (rest.first().map(String::as_str), rest.get(1)) {
        (None, _) => return print!("{}", disk::table(&items)),
        (Some("clear"), Some(name)) if rest.len() == 2 => name,
        _ => fail(t!("cli.unknown_value", "value" => rest.join(" "), "option" => "--disk", "values" => "clear NAME, clear rebuildable"), 2),
    };
    if name == disk::REBUILDABLE {
        let (freed, failed) = disk::clear_all(&items, false, false, &cfg, &client);
        println!("{}", t!("disk.cleared_all", "size" => coxswain_core::settings::human(freed)));
        if !failed.is_empty() {
            fail(failed.join("\n"), 1);
        }
        return;
    }
    let found = disk::find(&items, name);
    if found.is_empty() {
        let names: Vec<&str> = items.iter().map(|i| i.id.trim_start_matches("image:")).chain([disk::ALL_IMAGES, disk::REBUILDABLE]).collect();
        fail(t!("cli.unknown_value", "value" => name.as_str(), "option" => "--disk clear", "values" => names.join(", ")), 2);
    }
    if found[0].kind == Kind::Model {
        return models(&["delete".to_string(), found[0].id.clone()]);
    }
    // Outside its folder, or the user's own files: the exact list first, and a yes.
    if found.iter().any(|i| matches!(i.kind, Kind::Outside | Kind::Yours) && i.clear) {
        println!("{}", t!("disk.confirm"));
        for i in &found {
            println!("  {}  {}", i.paths.first().map(|p| p.display().to_string()).unwrap_or_else(|| i.name.clone()), coxswain_core::settings::human(i.bytes));
        }
        print!("[y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        if !matches!(answer.trim(), "y" | "Y" | "j" | "J") {
            return;
        }
    }
    for i in found {
        match disk::clear(i, &cfg, &client) {
            Ok(n) => println!("{}", disk::cleared(&i.name, n)),
            Err(e) => fail(format!("{}: {e}", i.name), 1),
        }
    }
}

/// Pick mode: when standard output is not a terminal (`x=$(coxswain --pick)`), the terminal
/// itself (`/dev/tty`, `CONOUT$`) becomes standard output for the panels, and the stream the
/// paths are written to is the original one. Fails when there is no terminal to ask in.
fn take_terminal() -> std::io::Result<Box<dyn std::io::Write>> {
    if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return Ok(Box::new(std::io::stdout()));
    }
    let tty = std::fs::OpenOptions::new().read(true).write(true).open(if cfg!(windows) { "CONOUT$" } else { "/dev/tty" })?;
    Ok(Box::new(coxswain_core::pick::take_stdout(tty)?))
}

/// The program, under both its names (`coxswain` and `cox`).
pub fn main() {
    // A run started only to compile a plugin (#1201) does that and nothing else.
    #[cfg(feature = "plugins")]
    coxswain_core::plugins::start();
    // A run started only to run an SQL query (#1563) does that and nothing else.
    coxswain_core::sql::start();
    coxswain_core::sizes::deep_stacks();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `--settings[=area|option] [LEFT] [RIGHT]`: start with Settings open, there.
    let open_settings = args.first().and_then(|a| a.strip_prefix("--settings")).filter(|r| r.is_empty() || r.starts_with('=')).map(|r| r.trim_start_matches('=').to_string());
    if open_settings.is_some() {
        args.remove(0);
    }
    // `--pick[=FILE] [--folder] [--multiple] [--filter EXT,…] [--start DIR] [--title TEXT]`.
    let pick = args.first().and_then(|a| a.strip_prefix("--pick")).filter(|r| r.is_empty() || r.starts_with('=')).map(|r| r.trim_start_matches('=').to_string());
    let pick = pick.map(|out| {
        let rest = args.split_off(1);
        args.clear();
        coxswain_core::i18n::set_language(coxswain_core::i18n::resolve(&Config::load().map(|c| c.language).unwrap_or_default()));
        let req = coxswain_core::pick::Request::parse(Some(out.as_str()), &rest).and_then(|r| {
            let bad_start = r.start.as_ref().filter(|s| !s.is_dir());
            match bad_start {
                Some(s) => Err(t!("cli.no_folder", "path" => s.display())),
                None => Ok(r),
            }
        });
        let req = req.unwrap_or_else(|e| {
            eprintln!("coxswain: {e}");
            std::process::exit(2)
        });
        coxswain_core::pick::keep_own_files();
        req
    });
    // The panels are drawn on the terminal, standard output stays for the paths (as fzf does).
    let mut pick_out = pick.as_ref().map(|r| {
        take_terminal().unwrap_or_else(|e| {
            // With a file to write to, a missing terminal is not fatal here (the app draws on stdout).
            if r.out.is_none() {
                eprintln!("coxswain: {}", t!("pick.no_terminal", "error" => e));
                std::process::exit(2)
            }
            Box::new(std::io::stdout())
        })
    });
    // An option or a folder that is not known is said, and nothing starts.
    if args.first().map(String::as_str) != Some(helper::ARG) {
        coxswain_core::i18n::set_language(coxswain_core::i18n::resolve(&Config::load().map(|c| c.language).unwrap_or_default()));
        if let Err(e) = check_args(&args, &std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))) {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
    match args.first().map(String::as_str) {
        // Started by an app, not by hand: hold the file name index for all of them.
        Some(helper::ARG) => return drop(helper::serve()),
        Some("--help" | "-h") => {
            println!("{USAGE}");
            // Plugins are a preview, in a build with them only (#863).
            if cfg!(feature = "plugins") {
                println!("{PLUGIN_USAGE}");
            }
            return;
        }
        Some("--version" | "-V") => return println!("coxswain {}", coxswain_core::update::VERSION),
        Some("--dump-config") => return print!("{}", Config::default().to_toml()),
        Some("--config-path") => return println!("{}", Config::path().map(|p| p.display().to_string()).unwrap_or_default()),
        Some("--paths") => {
            for (what, path) in Config::paths() {
                println!("{what:<13} {}", path.map(|p| p.display().to_string()).unwrap_or_default());
            }
            return;
        }
        Some("--languages") => return languages(),
        Some("--hints") if args.get(1).map(String::as_str) == Some("reset") => {
            return match coxswain_core::menu::reset() {
                Ok(()) => println!("{}", t!("settings.hints_reset_done")),
                Err(e) => {
                    eprintln!("coxswain: {e}");
                    std::process::exit(1)
                }
            };
        }
        Some("--whats-new") => return whats_new(args.get(1).map(String::as_str) == Some("all")),
        Some("--index-service") => return index_service(args.get(1).map(String::as_str)),
        Some("--reading") => return reading(&args[1..]),
        Some("--setup-search") => return setup::run(),
        Some("--meaning") => return meaning(args.get(1).map(String::as_str), &args[2.min(args.len())..]),
        Some("--models") => return models(&args[1..]),
        Some("--disk") => return disk(&args[1..]),
        Some("--plugin") => return plugin(&args[1..]),
        _ => {}
    }
    coxswain_core::fs::lock_down();
    // A config.toml of 1.x gets the names of 2.0, once.
    if let Err(e) = coxswain_core::migrate::on_start() {
        eprintln!("coxswain: {e}");
    }
    let cfg = Config::load().unwrap_or_else(|e| {
        eprintln!("coxswain: {e}");
        std::process::exit(2)
    });
    // After the settings, whose load reads and (on macOS) wipes the secrets they name by a
    // variable before Coxswain starts a thread of its own: what a write of an archive cut short by a crash
    // left beside it.
    std::thread::spawn(coxswain_core::spill::at_start);
    coxswain_core::i18n::set_language(coxswain_core::i18n::resolve(&cfg.language));
    coxswain_core::disk_image::set_open(cfg.archive.disk_images);
    coxswain_core::storage::configure(&cfg.storage);
    coxswain_core::modules::set_off(&cfg.modules.off);
    #[cfg(feature = "plugins")]
    coxswain_core::plugins::registry::set(&cfg.plugins);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let dir = |i: usize| {
        let d = args.get(i).map(|a| resolve(&cwd, a)).unwrap_or_else(|| cwd.clone());
        coxswain_core::fs::canonical(&d).unwrap_or(d)
    };
    let start = pick.as_ref().and_then(|p| p.start.clone());
    let (left, right) = start.map_or_else(|| (dir(0), dir(1)), |s| {
        let d = coxswain_core::fs::canonical(&resolve(&cwd, &s.to_string_lossy())).unwrap_or(s);
        (d.clone(), d)
    });
    let mut app = App::new(cfg, left, right).unwrap_or_else(|e| {
        eprintln!("coxswain: {e}");
        std::process::exit(2)
    });
    // A mistake in config.toml: said first, with the way to its line.
    app.pick = pick;
    if app.pick.is_none() {
        app.restore_tabs();
    }
    let refused = coxswain_core::notices::refused(&app.cfg);
    if let Some(line) = refused.first().and_then(|n| n.config_line) {
        let text = refused.into_iter().map(|n| n.text).collect::<Vec<_>>().join("\n");
        app.dialog = Some(Dialog::Refused { text, line });
    } else if let Some(section) = open_settings {
        app.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(&app, &section))));
    } else if app.pick.is_none() && coxswain_core::state::AppState::load().guide_due() {
        app.dialog = Some(Dialog::Guide(Box::default()));
    }
    // Before the first preview: a Parquet preview catches the panics of a damaged file and keeps
    // them from the hook set before its first read (preview::parquet_rows), so these must be set.
    let mut term = ratatui::init();
    // ratatui's panic hook restores the screen but not the mouse: turn it off first, or the
    // shell gets mouse escapes after a panic.
    let restore = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        let _ = execute!(std::io::stdout(), ratatui::crossterm::event::DisableMouseCapture, ratatui::crossterm::event::DisableBracketedPaste);
        restore(i)
    }));
    let _ = execute!(std::io::stdout(), ratatui::crossterm::event::EnableMouseCapture);
    let _ = execute!(std::io::stdout(), ratatui::crossterm::event::EnableBracketedPaste);
    pictures::live();
    if app.pick.is_none() {
        coxswain_core::images::watch_in_terminal();
    }
    let res = main_loop(&mut term, &mut app);
    // Where each tab ended up, for the next start.
    app.save_tabs();
    let _ = execute!(std::io::stdout(), ratatui::crossterm::event::DisableBracketedPaste);
    let _ = execute!(std::io::stdout(), ratatui::crossterm::event::DisableMouseCapture);
    ratatui::restore();
    // A restart a Settings change asked for just before quitting still reaches the helper.
    app.index.flush();
    coxswain_core::archive::clean_up();
    coxswain_core::spill::at_exit();
    if let Err(e) = res {
        eprintln!("coxswain: {e}");
    }
    // Pick mode: the paths chosen are written and the exit code is 0; cancelled, 1.
    if let (Some(req), Some(out)) = (&app.pick, pick_out.as_mut()) {
        let Some(paths) = &app.picked else { std::process::exit(1) };
        if let Err(e) = req.write(paths, out) {
            eprintln!("coxswain: {e}");
            std::process::exit(2);
        }
    }
}

/// The panels whose git line a change to these paths can alter: one with a change inside
/// its repository (its folder, the other panel's folder in it, its `.git`), or, outside a
/// repository, in its own folder (a `.git` made there).
fn git_sides(panels: &[Panel; 2], paths: &[PathBuf]) -> Vec<usize> {
    (0..2)
        .filter(|&s| {
            let p = &panels[s];
            let dir = &p.dir;
            // macOS names what changed by its real path (`/private/var` for `/var`).
            let real = std::fs::canonicalize(dir).ok();
            let root = p.git.as_ref().map(|g| g.root.as_path());
            let real_root = root.and_then(|r| std::fs::canonicalize(r).ok());
            paths.iter().any(|c| {
                [Some(dir.as_path()), real.as_deref(), root, real_root.as_deref()].into_iter().flatten().any(|d| c.starts_with(d))
            })
        })
        .collect()
}

/// The games preview's state for a Find hit: its game by number when Find looked through the
/// database game by game, else the game its snippet is in, looked for (`hit:`). The number goes
/// apart from the snippet, so a snippet that starts with a number is never taken for one.
fn hit_state(snippet: String, game: Option<u32>) -> String {
    match game {
        Some(n) => format!("{n} 0"),
        None => format!("hit:{snippet}"),
    }
}

/// A folder of a test's own, empty: panels on the shared temp folder would measure, and an
/// index would walk, everything other programs keep there.
#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("coxswain-test-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The app's own index for a test (no helper): over an empty folder, not the whole disk, and
/// kept in no cache file.
#[cfg(test)]
pub(crate) fn test_index(cfg: &Config) -> Arc<Client> {
    let search = coxswain_core::config::SearchConfig { roots: vec![test_dir("index")], watch: false, ..cfg.search.clone() };
    Client::with(None, &search, |_| {})
}

/// Wait until the git reads `app` started are over: until then git works in the panels' folders,
/// which Windows does not let anyone delete.
#[cfg(test)]
fn git_read(app: &App) {
    let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(10));
    while !app.git_busy.lock().unwrap().is_empty() {
        assert!(Instant::now() < end, "the app's own git reads never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1462: a snippet whose text starts with "game:" is a snippet, never a game's number.
    #[test]
    fn a_find_hit_snippet_is_never_read_as_a_game_number() {
        assert_eq!(hit_state("game: Fischer".into(), None), "hit:game: Fischer");
        assert_eq!(hit_state("game:7".into(), None), "hit:game:7");
        assert_eq!(hit_state("anything".into(), Some(48210)), "48210 0");
    }

    /// A small tree for the tab tests: `a` with files `1` and `2`, and `b`.
    fn tab_tree(name: &str) -> PathBuf {
        let d = crate::test_dir(name);
        for sub in ["a", "b"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        std::fs::write(d.join("a/1"), "x").unwrap();
        std::fs::write(d.join("a/2"), "y").unwrap();
        std::fs::write(d.join("b/3"), "z").unwrap();
        d
    }

    /// The tab tests write the one state.json of the test home: one at a time.
    static TABS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Wait until each panel's listing has come (a folder is listed on a thread when slow).
    fn listed(app: &mut App) {
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(20));
        while app.panels.iter().any(|p| p.entries.is_empty() || p.entries.iter().all(|e| e.is_parent())) && Instant::now() < end {
            if let Ok((d, k, r)) = app.list_rx.recv_timeout(Duration::from_millis(50)) {
                app.listed(d, k, r);
            }
        }
    }

    /// One tab a side is today's panel: no tab line, nothing kept. A second tab gets the line,
    /// keeps its own folder, cursor, marks, order and history, and the first comes back as it was.
    #[test]
    fn tabs_keep_their_own_folder_cursor_marks_and_history() {
        let _one = TABS.lock().unwrap_or_else(|e| e.into_inner());
        let d = tab_tree("tabs-own");
        let mut app = App::new(Config::default(), d.join("a"), d.join("b")).unwrap();
        listed(&mut app);
        app.act(Action::CloseTab);
        assert_eq!(app.status, Some(t!("tabs.last")));
        app.act(Action::MoveTabOther);
        assert_eq!(app.tabs[0].len(), 1, "the last tab stays");
        let draw = |app: &mut App| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
            term.draw(|f| ui::draw(f, app)).unwrap();
            let b = term.backend().buffer();
            (0..20).map(|y| (0..80).map(|x| b[(x, y)].symbol()).collect::<String>() + "\n").collect::<String>()
        };
        assert!(!draw(&mut app).contains(" 1 a "), "no tab line with one tab");
        assert!(app.tab_hits[0].is_none());
        // Cursor on `2`, marked, sorted by size; then a new tab.
        app.panels[0].select(&d.join("a").join("2"));
        let i = app.panels[0].cursor;
        app.panels[0].toggle_mark(i);
        app.panels[0].sort_by(SortKey::Size);
        app.act(Action::NewTab);
        listed(&mut app);
        assert_eq!((app.tabs[0].len(), app.tabs[0].active), (2, 1));
        assert_eq!(app.panels[0].dir, d.join("a"));
        assert_eq!(app.panels[0].current().map(|e| e.name), Some("2".into()), "a new tab starts on the same entry");
        assert!(app.panels[0].marked.is_empty(), "with no marks of its own");
        let screen = draw(&mut app);
        assert!(screen.contains(" 1 a ") && screen.contains(" 2 a "), "{screen}");
        // Elsewhere in the new tab, with a step back.
        app.cd(0, d.join("b"));
        listed(&mut app);
        app.act(Action::PrevTab);
        listed(&mut app);
        let p = &app.panels[0];
        assert_eq!((p.dir.clone(), p.current().map(|e| e.name), p.marked.len(), p.sort), (d.join("a"), Some("2".into()), 1, SortKey::Size));
        app.act(Action::NextTab);
        listed(&mut app);
        assert_eq!(app.panels[0].dir, d.join("b"));
        app.act(Action::Back);
        listed(&mut app);
        assert_eq!(app.panels[0].dir, d.join("a"));
        app.act(Action::Forward);
        listed(&mut app);
        assert_eq!(app.panels[0].dir, d.join("b"));
        // Round from the last to the first.
        app.act(Action::NextTab);
        assert_eq!(app.tabs[0].active, 0);
        // While a command is typed, Ctrl+W takes its last word, never the tab.
        app.cmdline = "ls -l some ".into();
        app.key_now(Key::new(KeyCode::Char('w'), true, false, false));
        assert_eq!((app.cmdline.as_str(), app.tabs[0].len()), ("ls -l ", 2));
        app.cmdline.clear();
        app.key_now(Key::new(KeyCode::Char('w'), true, false, false));
        assert_eq!(app.tabs[0].len(), 1);
        // The terminal app names the keys terminals pass on.
        assert_eq!(app.key_label(Action::NextTab), "Alt+PageDown");
    }

    /// Moving: along the tab line, to the other panel (shown there, with the focus), and a
    /// click on the tab line; Swap panels takes the tabs along.
    #[test]
    fn tabs_move_along_and_across() {
        let _one = TABS.lock().unwrap_or_else(|e| e.into_inner());
        let d = tab_tree("tabs-move");
        let mut app = App::new(Config::default(), d.join("a"), d.join("b")).unwrap();
        listed(&mut app);
        app.act(Action::NewTab);
        app.cd(0, d.clone());
        listed(&mut app);
        let dirs = |app: &App, s| app.tab_dirs(s).0.iter().map(|p| p.to_path_buf()).collect::<Vec<_>>();
        app.act(Action::MoveTabLeft);
        assert_eq!((dirs(&app, 0), app.tabs[0].active), (vec![d.clone(), d.join("a")], 0));
        app.act(Action::MoveTabLeft);
        assert_eq!(app.tabs[0].active, 0, "not round the end");
        app.act(Action::MoveTabOther);
        listed(&mut app);
        assert_eq!((app.active, dirs(&app, 1), app.tabs[1].active), (1, vec![d.join("b"), d.clone()], 1));
        assert_eq!((dirs(&app, 0), app.panels[0].dir.clone()), (vec![d.join("a")], d.join("a")));
        app.act(Action::SwapPanels);
        assert_eq!((dirs(&app, 0), dirs(&app, 1)), (vec![d.join("b"), d.clone()], vec![d.join("a")]));
        // A click on the first tab of the left panel's line.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        let (row, spans) = app.tab_hits[0].clone().unwrap();
        app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: spans[0].0, row: row.y, modifiers: KeyModifiers::NONE });
        listed(&mut app);
        assert_eq!((app.active, app.tabs[0].active, app.panels[0].dir.clone()), (0, 0, d.join("b")));
    }

    /// The tabs are kept in state.json while a side has more than one, and come back around
    /// the folder the next start is in.
    #[test]
    fn tabs_come_back_after_a_restart() {
        let _one = TABS.lock().unwrap_or_else(|e| e.into_inner());
        let d = tab_tree("tabs-kept");
        // A second window, open at the same time, that never gets a second tab.
        let mut single = App::new(Config::default(), d.join("b"), d.join("b")).unwrap();
        let mut app = App::new(Config::default(), d.join("a"), d.join("a")).unwrap();
        listed(&mut app);
        app.act(Action::NewTab);
        app.cd(0, d.join("b"));
        listed(&mut app);
        app.save_tabs();
        single.save_tabs();
        let kept = coxswain_core::state::AppState::load().terminal_tabs.expect("kept");
        assert_eq!(kept.sides[0].tabs.iter().map(|t| t.dir.clone()).collect::<Vec<_>>(), vec![d.join("a"), d.join("b")]);
        // Started in `d`: it takes the place of the tab shown (b); a stays.
        let mut next = App::new(Config::default(), d.clone(), d.clone()).unwrap();
        next.restore_tabs();
        assert_eq!((next.tab_dirs(0).0, next.tabs[0].active), (vec![d.join("a").as_path(), d.as_path()], 1));
        assert_eq!(next.tabs[1].len(), 1);
        next.act(Action::PrevTab);
        listed(&mut next);
        assert_eq!(next.panels[0].dir, d.join("a"));
        // Back to one tab: nothing kept.
        next.act(Action::CloseTab);
        next.save_tabs();
        assert_eq!(coxswain_core::state::AppState::load().terminal_tabs, None);
        // A picker keeps nothing.
        next.pick = Some(coxswain_core::pick::Request::default());
        next.act(Action::NewTab);
        assert_eq!(coxswain_core::state::AppState::load().terminal_tabs, None);
    }

    /// The app's tests keep their config, state and caches in a home of their own in the
    /// temporary folder (`coxswain-core`'s `test-home`), never the developer's own.
    #[test]
    fn tests_never_reach_the_real_home() {
        let mut all = coxswain_core::config::Config::paths();
        all.push(("home", coxswain_core::dirs::home_dir()));
        for (what, path) in all {
            let path = path.unwrap_or_else(|| panic!("{what}: none"));
            assert!(path.starts_with(std::env::temp_dir()), "{what}: {}", path.display());
        }
    }

    /// F1's key lines in a preview run the key as the preview's own (`PreviewRun::Own`), never
    /// through the buttons: with a game's board focused, S Sort is not Save.
    #[test]
    fn this_previews_key_lines_never_press_a_button() {
        let item = App::key_item("S", "Sort".into(), None);
        assert!(matches!(item.run, MenuRun::Preview(PreviewRun::Own(k)) if k == Key::new(KeyCode::Char('s'), false, false, false)));
        assert!(matches!(App::key_item("↑ ↓ ← →", "Move".into(), None).run, MenuRun::Say(_)));
    }

    /// Alt Gr letters arrive as Ctrl+Alt from Windows terminals and are typed; Ctrl+Alt with a
    /// plain letter stays a shortcut.
    #[test]
    fn alt_gr_letters_are_typed() {
        let k = |c, ctrl, alt| Key::new(KeyCode::Char(c), ctrl, alt, false);
        assert_eq!(typed(&k('@', true, true)), Some('@'));
        assert_eq!(typed(&k('ą', true, true)), Some('ą'));
        assert_eq!(typed(&k('a', true, true)), None);
        assert_eq!(typed(&k('@', true, false)), None);
        assert_eq!(typed(&k('x', false, false)), Some('x'));
    }

    /// A picker only chooses: deleting, a command on the line and a menu's user command are refused.
    #[test]
    fn a_picker_refuses_what_changes_files() {
        let d = crate::test_dir("pick-refuses");
        std::fs::write(d.join("keep.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), d.clone(), d.clone()).unwrap();
        app.pick = Some(coxswain_core::pick::Request::default());
        for a in [Action::Delete, Action::DeleteForever, Action::Move, Action::Rename, Action::NewFolder, Action::Edit] {
            app.status = None;
            app.act(a);
            assert_eq!(app.status, Some(t!("pick.refused")), "{a:?}");
            assert!(app.dialog.is_none(), "{a:?}");
        }
        app.cmdline = "touch made".into();
        app.run_cmdline();
        assert!(d.join("keep.txt").exists() && !d.join("made").exists() && app.run.is_none());
        // Space's Delete (F8 on its biggest file) is refused too, Space staying open.
        let mut v = space::Viewer::new(d.clone(), ["F3", "F4", "F8", "Ctrl+R"].map(String::from));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(20));
        loop {
            term.draw(|f| v.draw(f, &coxswain_core::config::Theme::default())).unwrap();
            if term.backend().buffer().content.iter().map(|c| c.symbol()).collect::<String>().contains("keep.txt") {
                break;
            }
            assert!(Instant::now() < end, "Space never read the folder");
            std::thread::sleep(Duration::from_millis(5));
        }
        app.dialog = Some(Dialog::Space(Box::new(v)));
        app.status = None;
        app.dialog_key(Key::new(KeyCode::F(8), false, false, false));
        assert_eq!(app.status, Some(t!("pick.refused")));
        assert!(matches!(app.dialog, Some(Dialog::Space(_))) && d.join("keep.txt").exists());
    }

    /// The question whether icons show is asked where it is seen, and counts as seen only once
    /// it was drawn: not in pick mode, not over a line being typed or a quick search. Its own
    /// words keep their place there.
    #[test]
    fn a_notice_counts_as_seen_only_once_it_was_drawn() {
        use coxswain_core::state::AppState;
        let d = crate::test_dir("notice-drawn");
        let mut app = app(d.clone(), d);
        app.cfg.glyphs_unset = true;
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(20));
        while app.index.status().state != State::Ready {
            assert!(Instant::now() < end, "the index never got ready");
            std::thread::sleep(Duration::from_millis(20));
        }
        // The tests' home outlives a run: what an earlier one saw is asked again.
        let _ = AppState::edit(|st| st.notices_dismissed.retain(|d| d != "icons-check"));
        let seen = || AppState::load().notices_dismissed.contains(&"icons-check".to_string());
        // A turn of the main loop's `tell` and drawing: the screen's text.
        let turn = |app: &mut App| {
            app.told = Instant::now().checked_sub(Duration::from_secs(6)).unwrap();
            app.tell();
            let told = app.status.is_some();
            assert!(!seen(), "seen before it was drawn");
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 24)).unwrap();
            app.draw(&mut term).unwrap();
            let shown = term.backend().buffer().content.iter().map(|c| c.symbol()).collect::<String>().contains('\u{f15b}');
            (told, shown)
        };
        app.pick = Some(coxswain_core::pick::Request::default());
        assert_eq!((turn(&mut app), seen()), ((false, false), false), "pick mode");
        app.pick = None;
        app.cmdline = "ls".into();
        assert_eq!((turn(&mut app), seen()), ((false, false), false), "a line being typed");
        app.cmdline.clear();
        app.cmd_open = true;
        assert_eq!((turn(&mut app), seen()), ((false, false), false), "the command line open");
        app.cmd_open = false;
        app.quick = Some("a".into());
        assert_eq!((turn(&mut app), seen()), ((false, false), false), "quick search");
        app.quick = None;
        assert_eq!((turn(&mut app), seen()), ((true, true), true), "asked, once");
        app.status = None;
        app.told = Instant::now().checked_sub(Duration::from_secs(6)).unwrap();
        app.tell();
        assert_ne!(app.notice.as_deref(), Some("icons-check"));
    }

    /// `--save`: Enter asks for the name; a file that is there is chosen only after a yes, and
    /// nothing is written to it. Alt+E lifts the filter.
    #[test]
    fn a_picker_asks_before_a_save_replaces_a_file() {
        let d = crate::test_dir("pick-save");
        std::fs::write(d.join("old.pgn"), "x").unwrap();
        let mut app = App::new(Config::default(), d.clone(), d.clone()).unwrap();
        app.pick = Some(coxswain_core::pick::Request { save: Some("old.pgn".into()), filter: vec!["pgn".into()], ..Default::default() });
        let enter = Key::new(KeyCode::Enter, false, false, false);
        app.key_typed(enter);
        assert!(matches!(&app.dialog, Some(Dialog::Input { value, prompt: Prompt::SaveAs, .. }) if value == "old.pgn"));
        app.key_typed(enter);
        assert!(matches!(app.dialog, Some(Dialog::Overwrite { .. })) && app.picked.is_none() && !app.quit);
        app.key_typed(Key::new(KeyCode::Esc, false, false, false));
        assert!(app.dialog.is_none() && app.picked.is_none() && !app.quit, "No keeps the file and the picker");
        app.key_typed(enter);
        app.key_typed(enter);
        app.key_typed(Key::new(KeyCode::Char('y'), false, false, false));
        assert_eq!(app.picked, Some(vec![d.join("old.pgn")]));
        assert!(app.quit);
        assert_eq!(std::fs::read_to_string(d.join("old.pgn")).unwrap(), "x");
        app.key_typed(Key::new(KeyCode::Char('e'), false, true, false));
        assert!(app.pick.as_ref().is_some_and(|r| r.show_all) && app.quick.is_none(), "{:?}", app.status);
    }

    /// An option or a value not known, or a folder not there, is said, never taken for a folder.
    #[test]
    fn unknown_options_and_folders_are_said() {
        let cwd = crate::test_dir("panels");
        let check = |a: &[&str]| check_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &cwd);
        let e = check(&["--model"]).unwrap_err();
        assert!(e.contains("--model") && e.contains("--models?") && e.contains("--help"), "{e}");
        assert!(check(&["--frobnicate"]).unwrap_err().contains("--frobnicate"));
        assert!(check(&["--meaning", "of"]).unwrap_err().contains("--meaning off"));
        assert!(check(&["--hints"]).is_err() && check(&["--hints", "reset"]).is_ok());
        assert!(check(&["--meaning", "server", "http://x:8000/v1", "m"]).is_ok() && check(&["--meaning"]).is_ok());
        assert!(check(&["--models"]).is_ok() && check(&["--models", "delete", "unused"]).is_ok() && check(&["--models", "x"]).is_err());
        assert!(check(&["--disk"]).is_ok() && check(&["--disk", "clear", "index"]).is_ok() && check(&["--disk", "clean"]).unwrap_err().contains("--disk clear"));
        assert!(check(&["no-such-folder-here"]).unwrap_err().contains("no-such-folder-here"));
        assert!(check(&[".", "--paths"]).is_err(), "an option after a folder is not taken for one");
        assert!(check(&[".", "."]).is_ok() && check(&[]).is_ok() && check(&[helper::ARG]).is_ok());
    }

    #[test]
    fn a_file_argument_opens_its_folder_on_the_file() {
        let d = std::env::temp_dir().join(format!("coxswain-test-panel-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let p = Panel::new(d.join("b.txt"), false);
        assert_eq!(p.dir, d);
        assert_eq!(p.current().map(|e| e.name).as_deref(), Some("b.txt"));
        assert_eq!(Panel::new(d.clone(), false).dir, d);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_typed_command_line_keeps_the_editing_keys() {
        let k = |code, ctrl, shift| Key::new(code, ctrl, false, shift);
        assert_eq!(line_key(k(KeyCode::Delete, false, false), None), Some(LineKey::Keep));
        assert_eq!(line_key(k(KeyCode::Delete, false, true), None), Some(LineKey::Keep));
        assert_eq!(line_key(k(KeyCode::Enter, false, false), None), Some(LineKey::Run));
        // Ctrl+Enter puts the path on the line; it does not run it.
        assert_eq!(line_key(k(KeyCode::Enter, true, false), None), None);
        assert_eq!(line_key(k(KeyCode::Char('a'), false, false), Some('a')), Some(LineKey::Type('a')));
        assert_eq!(line_key(k(KeyCode::F(5), false, false), None), None);
    }

    /// Held by each test that opens a file inside an archive or a history: the app keeps one such
    /// copy per run, and a run is this whole process, so another's next look would take it away.
    pub(crate) fn peeking() -> std::sync::MutexGuard<'static, ()> {
        static PEEKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        PEEKING.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An app on two folders, with its own index (no helper) and no update check.
    thread_local! {
        /// How long a test's app waits for a folder to be listed (`App::list_wait`), from the
        /// start: long, as tests list small folders and look at them at once, on machines
        /// that can be slow.
        pub(super) static LIST_WAIT: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::from_secs(10)) };
        /// What holds a test's listing threads from the start (`App::list_hold`).
        pub(super) static LIST_HOLD: std::cell::RefCell<Option<Arc<std::sync::RwLock<()>>>> = const { std::cell::RefCell::new(None) };
    }

    fn app(left: PathBuf, right: PathBuf) -> App {
        let cfg = Config { check_updates: false, ..Config::default() };
        let index = crate::test_index(&cfg);
        App::with_index(cfg, left, right, index).unwrap()
    }

    /// A tip is a line of the status line: no dialog, and every key typed goes where it always
    /// goes (one opened by itself took them: `docker ps` silenced it and left `ocker ps`).
    #[test]
    fn a_feature_tip_takes_no_key_and_waits_for_whatever_is_under_way() {
        use ratatui::crossterm::event::{KeyCode as CK, KeyModifiers};
        let d = crate::test_dir("tip");
        let mut app = app(d.clone(), d.clone());
        for line in ["docker ps", "nano x"] {
            tip_due();
            app.tip();
            assert!(app.dialog.is_none());
            let said = app.status.clone().expect("a tip");
            assert!(said.contains(&t!("tip.more", "key" => "F12")), "{said}");
            // In full in the overview, to be silenced or switched off there.
            app.act(Action::Settings);
            let Some(Dialog::Settings(s)) = &app.dialog else { panic!() };
            assert!(settings::rows(&app, s).iter().any(|r| matches!(r, settings::Row::Tip(t) if said.contains(&t.line))));
            app.dialog = None;
            app.status = Some(said);
            for c in line.chars() {
                app.on_key(KeyEvent::new(CK::Char(c), KeyModifiers::NONE));
            }
            assert_eq!((app.cmdline.as_str(), &app.status, app.cfg.tips), (line, &None, true));
            assert!(app.working(), "a command half typed");
            app.cmdline.clear();
        }
        assert!(coxswain_core::tips::silenced(&coxswain_core::state::AppState::load()).is_empty());
        assert!(!app.working());
        app.tip();
        assert_eq!(app.status, None, "one a day");
        git_read(&app);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Where it cannot be noted as shown it is not shown: it came again every twenty seconds.
    #[test]
    fn a_feature_tip_that_cannot_be_stored_is_not_shown() {
        let d = crate::test_dir("tip-unsaved");
        let mut app = app(d.clone(), d.clone());
        let mut st = coxswain_core::state::AppState { guide_seen: true, ..Default::default() };
        let tip = coxswain_core::tips::next(&app.cfg, &mut st, false, 1_000_000);
        assert!(tip.is_some());
        app.say_tip(tip.clone(), Err(std::io::ErrorKind::PermissionDenied.into()));
        assert_eq!(app.status, None);
        app.say_tip(tip, Ok(()));
        assert!(app.status.is_some());
        git_read(&app);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A first run done, and no tip shown yet.
    fn tip_due() {
        coxswain_core::state::AppState::edit(|st| {
            st.guide_seen = true;
            st.hints_shown.clear();
        })
        .1
        .unwrap();
    }

    /// After a run that made one side like the other, the compare that starts again keeps the
    /// run's result (Copied …) on the status line, in front of its own summary.
    #[test]
    #[cfg(unix)]
    fn a_sync_run_keeps_its_result_on_the_status_line() {
        use coxswain_core::compare::{folders::Mode, sync};
        let d = std::env::temp_dir().join(format!("coxswain-test-sync-said-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (l, r) = (d.join("l"), d.join("r"));
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(l.join("new.txt"), "x").unwrap();
        let mut app = app(l.clone(), r.clone());
        app.folders_start(Mode::Quick);
        let (stop, progress) = (std::sync::atomic::AtomicBool::new(false), sync::Progress::default());
        let plan = sync::plan(&l, &r, Mode::Quick, false, &stop, &progress).unwrap();
        let done = sync::apply(&plan, &stop, &progress).unwrap();
        let said = done.summary();
        app.sync_done(Ok(done));
        let c = app.panels[0].cmp.clone().unwrap();
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(20));
        while !c.f.found().done {
            assert!(Instant::now() < end, "the compare never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
        app.poll_folders();
        let status = app.status.clone().unwrap_or_default();
        assert!(status.starts_with(&said) && status.ends_with(&c.f.found().summary()), "{status}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Differences only (Ctrl+F2, 2) keeps the compare's summary on the status line: the key
    /// that chose it took the line away, and a hint stood there instead.
    #[test]
    fn differences_only_keeps_the_summary() {
        let d = std::env::temp_dir().join(format!("coxswain-test-diff-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (l, r) = (d.join("l"), d.join("r"));
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(l.join("only.txt"), "x").unwrap();
        std::fs::write(l.join("same.txt"), "s").unwrap();
        std::fs::write(r.join("same.txt"), "s").unwrap();
        let mut app = app(l, r);
        app.folders_start(coxswain_core::compare::folders::Mode::Quick);
        let c = app.panels[0].cmp.clone().unwrap();
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(20));
        while !c.f.found().done {
            assert!(Instant::now() < end, "the compare never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
        let summary = c.f.found().summary();
        app.status = None;
        app.folders_run(FoldersRun::DiffOnly);
        assert_eq!(app.status.as_deref(), Some(summary.as_str()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A Find hit in a large SGF file: its game is looked for on a thread, so opening the file
    /// returns at once and the UI keeps answering (it read the whole file first, up to 1 GiB);
    /// "Finding the game" shows meanwhile, the game opens when found, and Esc stops the looking.
    /// No clock: what proves the looking is off the UI thread is that the first turn of the UI
    /// loop after opening is still looking, and that the game shows only after more than one
    /// turn (opening or a turn that waited for it would show it at the first).
    #[test]
    #[cfg(feature = "games")]
    fn a_hit_in_a_large_sgf_file_is_found_off_the_ui_thread() {
        use std::io::Write;
        let d = std::env::temp_dir().join(format!("coxswain-test-sgf-hit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("big.sgf");
        // As many games as are listed, each with a long comment: some 40 MB; the hit is the last.
        let n = coxswain_core::go::MAX_GAMES;
        let note = "a long comment on the opening ".repeat(12);
        let mut f = std::io::BufWriter::new(std::fs::File::create(&p).unwrap());
        for i in 0..n {
            writeln!(f, "(;SZ[19]PB[Black{i}]PW[White{i}]RE[B+R];B[pd]C[{note}];W[dp];B[pp];W[dd])").unwrap();
        }
        drop(f);
        let (o, c) = coxswain_core::store::MARK;
        let snippet = format!("{o}Black{}{c} – White{}", n - 1, n - 1);
        let mut app = app(d.clone(), d.clone());
        let mut state = app.index.state();
        // Looking: the table with its Stop button; found: the game, with Place stones.
        let has = |app: &App, id: &str| {
            let Some(Dialog::Preview(v)) = &app.dialog else { panic!("no Go preview: {:?}", app.status) };
            v.buttons().iter().any(|b| b.2 == id)
        };
        // Opened: still looking after a turn, then the looking stopped by Stop (Esc).
        app.chess(&p, Some(hit_state(snippet.clone(), None)));
        app.tick(&mut state);
        assert!(!has(&app, "place"), "the game was found before the UI turned");
        // The session's first view may come a turn later (its calls are off the UI thread).
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(30));
        while !has(&app, "stop") {
            assert!(!has(&app, "place") && Instant::now() < end, "no Stop while the game was looked for");
            app.tick(&mut state);
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(Dialog::Preview(v)) = &mut app.dialog {
            v.press("stop");
        }
        // Its answer comes a turn later when the session is slow to reply (#1553): it is queued
        // behind any call out, never dropped. Turned until it has come; a lost press lets the game be found, which fails below.
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(30));
        while has(&app, "stop") {
            assert!(Instant::now() < end, "Stop was never answered");
            app.tick(&mut state);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!has(&app, "place"), "Stop stops the looking; the table stays");
        app.dialog = None;
        // Opened again and left to find it: the UI loop keeps turning meanwhile.
        app.chess(&p, Some(hit_state(snippet, None)));
        let mut turns = 0;
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(120));
        loop {
            app.tick(&mut state);
            turns += 1;
            if has(&app, "place") {
                break;
            }
            assert!(Instant::now() < end, "the game was never found");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(turns > 1, "found before the first turn: the file is too small to show anything");
        // Opening it reads nothing of the file on the UI thread (it once read all of it before
        // the looking started). No clock: the file is a pipe held open but never written, so
        // any read of it waits; opening returns all the same and is still looking. Should it
        // read (and wait), the pipe is closed after a long while, so it fails, not hangs.
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let pipe = d.join("pipe.sgf");
            let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            // Open for reading and writing: opening the pipe never waits, reading it does.
            let held = std::fs::OpenOptions::new().read(true).write(true).open(&pipe).unwrap();
            let (tx, rx) = mpsc::channel::<()>();
            let wait = coxswain_core::test_limit(Duration::from_secs(10));
            let closer = std::thread::spawn(move || {
                let stuck = rx.recv_timeout(wait).is_err();
                drop(held);
                stuck
            });
            app.chess(&pipe, Some(hit_state(format!("{o}Black{}{c} – White{}", n - 1, n - 1), None)));
            let _ = tx.send(());
            assert!(!closer.join().unwrap(), "opening read the file on the UI thread");
            // The reader seeks in what it reads, so a pipe is refused off the UI thread: nothing
            // found, and nothing waits on it.
            // Stopped; any thread still on the pipe sees its end.
            app.dialog = None;
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A box a background job opens while the editor is open waits for the editor to close:
    /// the editor and its unsaved text stay.
    #[test]
    fn a_job_ending_never_puts_the_editor_away() {
        let d = std::env::temp_dir().join(format!("coxswain-test-edit-waits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("f.txt"), "x\n").unwrap();
        let mut app = app(d.clone(), d.clone());
        app.edit_here(&d.join("f.txt"), None, None);
        let Some(Dialog::Edit { e, .. }) = &mut app.dialog else { panic!("no editor") };
        e.buf.insert("typed ");
        let (tx, rx) = mpsc::channel();
        app.props_rx = Some(rx);
        tx.send(Err("failed".into())).unwrap();
        let mut state = app.index.state();
        app.tick(&mut state);
        assert!(matches!(&app.dialog, Some(Dialog::Edit { e, .. }) if e.buf.dirty()));
        app.dialog = None;
        app.tick(&mut state);
        assert!(app.dialog.is_some() && !matches!(app.dialog, Some(Dialog::Edit { .. })));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// F2 Rename shows a newline in a name as ␊ and keeps it; text left as shown renames
    /// nothing. A copy of which one item fails says how many went through.
    #[cfg(unix)]
    #[test]
    fn rename_keeps_control_characters_and_failures_are_counted() {
        let d = std::env::temp_dir().join(format!("coxswain-test-rename-controls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("to")).unwrap();
        let odd = d.join("a\nb.txt");
        std::fs::write(&odd, "x").unwrap();
        let mut app = app(d.clone(), d.clone());
        let wait = |app: &mut App| {
            let t = Instant::now();
            while app.job.is_some() {
                assert!(t.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "the job never ended");
                std::thread::sleep(Duration::from_millis(5));
                app.poll_job();
            }
        };
        app.submit(Prompt::Rename(odd.clone()), "a␊b.txt".into());
        assert!(app.job.is_none() && odd.exists(), "unchanged: nothing renamed");
        app.submit(Prompt::Rename(odd.clone()), "c␊b.txt".into());
        wait(&mut app);
        assert!(d.join("c\nb.txt").exists() && !odd.exists());
        app.transfer(Transfer::Copy, vec![d.join("c\nb.txt"), d.join("gone.txt")], d.join("to"), None, None);
        wait(&mut app);
        let Some(Dialog::Message { title, .. }) = &app.dialog else { panic!("no failure shown: {:?}", app.status) };
        assert_eq!(title, &coxswain_core::undo::failure_title(coxswain_core::undo::Op::Copy, "", 2, 1));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file whose name is no valid text is run, viewed and edited as itself, never as the one
    /// it is shown as; the command line, which is text, does not take it (#2000).
    // (macOS refuses such a file name.)
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_name_that_is_no_text_never_reaches_a_look_alike() {
        use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
        let d = std::env::temp_dir().join(format!("coxswain-test-look-alike-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (bad, alike) = (d.join(std::ffi::OsStr::from_bytes(b"a\xffb")), d.join("a\u{fffd}b"));
        let ran = |app: &mut App| {
            let Some(Run::Shell { line, dir, .. }) = app.run.take() else { panic!("nothing to run: {:?}", app.status) };
            assert!(line.command().current_dir(dir).status().unwrap().success());
        };
        let start = |mode| {
            for (p, says) in [(&bad, "bad"), (&alike, "alike")] {
                std::fs::write(p, format!("#!/bin/sh\ntouch ran-{says}\n")).unwrap();
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
            }
            let mut app = app(d.clone(), d.clone());
            (app.cfg.editor, app.cfg.viewer) = (Some("rm".into()), Some("rm".into()));
            app.panels[0].cursor = app.panels[0].entries.iter().position(|e| e.path_in(&d) == bad.as_path()).unwrap();
            app
        };
        for act in ["view", "edit", "edit_at", "source"] {
            let mut app = start(0o644);
            match act {
                "view" => app.view_or_edit(Action::View, &bad),
                "edit" => app.view_or_edit(Action::Edit, &bad),
                "edit_at" => app.edit_at(&bad, 3),
                _ => app.source(&bad, Dialog::Message { title: String::new(), text: String::new() }),
            }
            ran(&mut app);
            assert!(!bad.exists() && alike.exists(), "{act}");
        }
        let mut app = start(0o755);
        app.open();
        ran(&mut app);
        assert!(d.join("ran-bad").exists() && !d.join("ran-alike").exists());
        app.act(Action::CopyPath);
        assert_eq!((app.cmdline.as_str(), app.status.as_deref()), ("", Some(&t!("err.odd_path")[..])));
        // In a folder with such a name, only the file's own name counts: the line runs there.
        let sub = d.join(std::ffi::OsStr::from_bytes(b"d\xff"));
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("x.txt"), "").unwrap();
        let mut app = self::app(sub.clone(), sub);
        app.panels[0].cursor = app.panels[0].entries.iter().position(|e| e.name == "x.txt").unwrap();
        app.act(Action::CopyPath);
        assert_eq!(app.cmdline, "x.txt ");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Wherever the cursor is put back it goes on the very entry, never on one that reads the
    /// same: the next F8 would take the other file (#2000).
    // (macOS refuses such a file name.)
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_cursor_never_comes_back_on_a_look_alike() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let _one = TABS.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("coxswain-test-cursor-alike-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // Both ways round: whichever is listed first, one of the two would be taken for the other.
        let pair = [d.join(OsStr::from_bytes(b"a\xffb")), d.join("a\u{fffd}b")];
        let dirs = [d.join(OsStr::from_bytes(b"d\xff")), d.join("d\u{fffd}")];
        for (i, one) in pair.iter().enumerate() {
            let other = &pair[1 - i];
            for p in &dirs {
                std::fs::create_dir_all(p).unwrap();
                std::fs::write(p.join("in"), "x").unwrap();
            }
            for p in &pair {
                std::fs::write(p, "x").unwrap();
            }
            let mut app = App::new(Config::default(), d.clone(), d.clone()).unwrap();
            listed(&mut app);
            let at = |app: &App| app.panel().current().unwrap().path;
            let put = |app: &mut App| {
                let p = &mut app.panels[0];
                p.cursor = p.entries.iter().position(|e| e.path_in(&d) == one.as_path()).unwrap();
            };
            put(&mut app);
            app.reload();
            listed(&mut app);
            assert_eq!(&at(&app), one, "read again");
            app.panels[0].sort_by(SortKey::Size);
            app.panels[0].resort();
            assert_eq!(&at(&app), one, "sorted");
            app.act(Action::NewTab);
            listed(&mut app);
            assert_eq!(&at(&app), one, "a new tab");
            app.act(Action::PrevTab);
            listed(&mut app);
            assert_eq!(&at(&app), one, "back in the first");
            // Up out of a folder; a hit; a file the app is started on.
            app.cd(0, dirs[i].clone());
            listed(&mut app);
            app.cd(0, d.clone());
            listed(&mut app);
            assert_eq!(at(&app), dirs[i], "up out of a folder");
            app.reveal(one);
            assert_eq!(&at(&app), one, "a hit");
            assert_eq!(&Panel::new(one.clone(), false).current().unwrap().path, one, "started on it");
            // What an operation names.
            app.load(0, Some(one.clone()));
            listed(&mut app);
            assert_eq!(&at(&app), one, "named by an operation");
            // Renamed away and undone: the cursor on what came back.
            let ended = |app: &mut App| {
                let t = Instant::now();
                while app.job.is_some() {
                    assert!(t.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "the job never ended");
                    std::thread::sleep(Duration::from_millis(5));
                    app.poll_job();
                }
                listed(app);
            };
            app.submit(Prompt::Rename(one.clone()), "z".into());
            ended(&mut app);
            assert_eq!(at(&app), d.join("z"), "the new name: {:?}", app.status);
            app.undo_last();
            ended(&mut app);
            assert_eq!(&at(&app), one, "undone: {:?}", app.status);
            // Gone: the cursor goes on no look-alike for its name's sake.
            app.panels[0].cursor = 0;
            std::fs::remove_file(one).unwrap();
            app.load(0, Some(one.clone()));
            listed(&mut app);
            assert!(app.panels[0].entries.iter().any(|e| e.path_in(&d) == other.as_path()) && &at(&app) != other, "gone");
        }
        // `--save` starts from no name that is another file's.
        std::fs::write(&pair[0], "x").unwrap();
        let mut app = App::new(Config::default(), pair[0].clone(), d.clone()).unwrap();
        listed(&mut app);
        assert_eq!(app.panel().current().unwrap().path, pair[0]);
        app.pick = Some(coxswain_core::pick::Request { save: Some("new.txt".into()), ..Default::default() });
        app.pick_save_name();
        assert!(matches!(&app.dialog, Some(Dialog::Input { value, .. }) if value == "new.txt"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Where the names shown are not the paths' last parts (snapshots, a package's files, commits
    /// with one subject), or two paths end alike, the cursor stays on its own entry too.
    #[test]
    fn the_cursor_stays_among_entries_with_one_name() {
        let row = |name: &str, path: &str| Entry { name: name.into(), path: path.into(), ..Default::default() };
        let mut p = Panel::blank("/w/list".into());
        for rows in [
            vec![row("new", "/t/.zfs/snapshot/new/docs"), row("old", "/t/.zfs/snapshot/old/docs")],
            vec![row("/usr/a/Makefile", "/usr/a/Makefile"), row("/usr/b/Makefile", "/usr/b/Makefile")],
            vec![row("wip", "/w/list/11"), row("wip", "/w/list/22")],
        ] {
            p.entries = [row("..", "/usr/b/Makefile")].into_iter().chain(rows).collect();
            for i in 1..3 {
                p.cursor = i;
                let keep = p.current_path().unwrap();
                p.cursor = 0;
                p.select(&keep);
                assert_eq!(p.cursor, i, "{keep:?}");
            }
        }
    }

    /// Two branches on one commit swap their paths when another comes between them: the cursor
    /// stays on its branch by the name, and comes back on it out of its files.
    #[test]
    fn the_cursor_stays_on_its_branch() {
        let list = history::path_of(Path::new("/w/repo"), history::View::Branches);
        let row = |name: &str, id: &str| Entry { name: name.into(), path: list.join(id), ..Default::default() };
        let mut p = Panel::blank(list.clone());
        p.entries = vec![row("fix/z", "abcdef")];
        let keep = p.current_path().unwrap();
        p.entries = vec![row("fix/a", "abcdef"), row("fix/z", "abcdef0")];
        p.select(&keep);
        assert_eq!(p.current().unwrap().name, "fix/z");
        p.cursor = 0;
        p.select(&list.join("abcdef0"));
        assert_eq!(p.current().unwrap().name, "fix/z");
    }

    /// A user-menu entry that asks runs only once its whole command has been on screen: on a
    /// screen too small for it, Enter runs nothing and says why (#1871).
    #[test]
    fn an_asked_user_entry_runs_only_once_all_of_it_was_shown() {
        let d = std::env::temp_dir().join(format!("coxswain-test-runuser-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut app = app(d.clone(), d.clone());
        let line = Line { cmd: "xargs vim \"${COXSWAIN_1}\"".into(), env: vec![("COXSWAIN_1".into(), format!("{}tail", "x".repeat(300)).into())], ask: true };
        let text = format!("{}\n\n{}", t!("usermenu.ask"), coxswain_core::menu_rule::shown(&line));
        app.dialog = Some(Dialog::RunUser { title: "T".into(), text, line, dir: d.clone(), wait: false, fits: false });
        let draw = |app: &mut App, h| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, h)).unwrap();
            term.draw(|f| ui::draw(f, app)).unwrap();
            let b = term.backend().buffer();
            (0..h).map(|y| (0..60).map(|x| b[(x, y)].symbol()).collect::<String>() + "\n").collect::<String>()
        };
        draw(&mut app, 8);
        app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
        assert!(app.run.is_none() && matches!(&app.dialog, Some(Dialog::RunUser { fits: false, .. })), "asked, not run");
        assert_eq!(app.status.as_deref(), Some(&t!("usermenu.enlarge")[..]), "says why");
        let screen = draw(&mut app, 30);
        assert!(screen.contains("xtail "), "{screen}");
        app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
        assert!(matches!(app.run, Some(Run::Shell { .. })), "run once all of it was shown");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The user-test round's terminal fixes: Find's F3 and Ctrl+U, a history refusing changes
    /// at once, `?` as one letter, a wrong password said, an editor that is not there.
    #[test]
    fn find_views_a_hit_a_history_refuses_and_a_missing_editor_is_said() {
        let _peeking = peeking();
        let d = std::env::temp_dir().join(format!("coxswain-test-usertest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for f in ["ø.txt", "ab.txt", "a.txt"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let mut app = app(d.clone(), d.clone());
        let k = |c: KeyCode, ctrl: bool| Key::new(c, ctrl, false, false);
        // F3 on a hit: the built-in viewer, and Find again after it.
        let mut found = Found::default();
        found.names.hits = vec![coxswain_core::index::Hit { path: d.join("a.txt"), is_dir: false, snippet: None, similar: None, game: None , away: None }];
        found.names.total = 1;
        let cursor = app.find_rows("a", Kind::All, &found).iter().position(|r| matches!(r, Row::Hit { .. })).unwrap();
        app.dialog = Some(Dialog::Search { query: "a".into(), chip: Kind::All, here: false, found, cursor, offset: 0, show: Show::List });
        app.dialog_key(k(KeyCode::F(3), false));
        let Some(Dialog::View { back: Some(back), .. }) = &app.dialog else { panic!("not viewed") };
        assert!(matches!(**back, Dialog::Search { .. }));
        app.dialog_key(k(KeyCode::Esc, false));
        // Ctrl+U clears Find's field.
        assert!(matches!(&app.dialog, Some(Dialog::Search { query, .. }) if query == "a"), "back at Find");
        app.dialog_key(k(KeyCode::Char('u'), true));
        assert!(matches!(&app.dialog, Some(Dialog::Search { query, .. }) if query.is_empty()));
        // Ask: the cursor goes on from the sources to the answer's links, and Enter on one asks
        // with its whole address; Esc is back at the same link.
        let mut turn = Turn { sources: vec![d.join("a.txt"), d.join("b.txt")], ..Default::default() };
        turn.piece("See [this](https://b\u{fc}cher.example/a) [1] and [that](https://example.org/b).");
        turn.end();
        app.chat = vec![turn];
        app.dialog = Some(Dialog::Search { query: String::new(), chip: Kind::Ask, here: false, found: Found::default(), cursor: 0, offset: 0, show: Show::Answer });
        let at = |app: &App| match &app.dialog { Some(Dialog::Search { cursor, .. }) => *cursor, _ => panic!("not in Find") };
        let mut seen = vec![];
        for _ in 0..5 {
            app.dialog_key(k(KeyCode::Down, false));
            seen.push(at(&app));
        }
        assert_eq!(seen, [1, 2, 3, 3, 3]);
        app.dialog_key(k(KeyCode::Up, false));
        app.dialog_key(k(KeyCode::Enter, false));
        let draw = |app: &mut App, h| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, h)).unwrap();
            term.draw(|f| ui::draw(f, app)).unwrap();
            let b = term.backend().buffer();
            (0..h).map(|y| (0..60).map(|x| b[(x, y)].symbol()).collect::<String>() + "\n").collect::<String>()
        };
        // Too low for all of it: Enter opens nothing yet.
        draw(&mut app, 6);
        app.dialog_key(k(KeyCode::Enter, false));
        assert!(matches!(&app.dialog, Some(Dialog::Link { fits: false, .. })), "asked, not opened");
        assert_eq!(app.status.as_deref(), Some(&t!("preview.link_enlarge")[..]), "says why");
        let screen = draw(&mut app, 24);
        assert!(screen.contains("xn--bcher-kva.example ") && screen.contains("https://xn--bcher-kva.example/a"), "{screen}");
        assert!(matches!(&app.dialog, Some(Dialog::Link { fits: true, .. })));
        // Whole on screen, but just asked (an hour from now, whatever the clock): a held Enter
        // opens nothing, and says so.
        if let Some(Dialog::Link { at, .. }) = &mut app.dialog {
            *at = Instant::now() + Duration::from_secs(3600);
        }
        app.status = None;
        app.dialog_key(k(KeyCode::Enter, false));
        assert!(matches!(&app.dialog, Some(Dialog::Link { .. })), "too soon");
        assert_eq!(app.status.as_deref(), Some(&t!("preview.link_wait")[..]));
        app.dialog_key(k(KeyCode::Esc, false));
        assert_eq!(at(&app), 2);
        assert!(draw(&mut app, 24).contains(&t!("find.keys_answer_links")[..6]));
        app.chat.clear();
        app.dialog = None;
        // `?` is one letter, also outside ASCII.
        app.submit(Prompt::Mark(true), "?.txt".into());
        let marked: Vec<String> = app.panels[0].marked.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(marked.len(), 2, "{marked:?}");
        assert!(marked.contains(&"ø.txt".to_string()) && marked.contains(&"a.txt".to_string()));
        app.panels[0].clear_marks();
        // In a history, F8, F7, F6 say read-only at once: no question first.
        app.panels[0].dir = d.join("@history");
        for a in [Action::Delete, Action::DeleteForever, Action::NewFolder, Action::Move, Action::Rename] {
            app.act(a);
            assert!(app.dialog.is_none(), "{a:?} asked");
            assert_eq!(app.status.as_deref(), Some(t!("history.read_only").as_str()), "{a:?}");
        }
        app.panels[0].dir = d.clone();
        // A password that did not open it: the box says so.
        app.dialog = Some(Dialog::Input { title: String::new(), label: t!("archive.locked_label"), value: String::new(), prompt: Prompt::Peek(d.join("x.zip").join("a")) });
        app.asked_again();
        assert!(matches!(&app.dialog, Some(Dialog::Input { label, .. }) if *label == t!("archive.locked_again")));
        app.dialog = None;
        // An editor that is not installed: the status line names it, nothing runs.
        app.cfg.editor = Some("no-such-editor-coxswain --wait".into());
        let at = app.panels[0].entries.iter().position(|e| e.name == "a.txt").unwrap();
        app.panels[0].cursor = at;
        app.act(Action::Edit);
        assert!(app.run.is_none());
        assert!(app.status.as_deref().is_some_and(|s| s.contains("no-such-editor-coxswain")), "{:?}", app.status);
        // The viewer's reading thread may still hold a.txt open: Windows refuses to remove it then.
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn quick_search_finds_a_decomposed_name() {
        use unicode_normalization::UnicodeNormalization;
        let d = std::env::temp_dir().join(format!("coxswain-test-quick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // As macOS keeps it: syllables taken apart into their letters.
        let name: String = "한국어.txt".nfd().collect();
        for f in ["a.txt", &name, "z.txt"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let mut app = app(d.clone(), d.clone());
        app.quick = Some("한국".into());
        app.quick_jump();
        assert_eq!(app.panel().current().map(|e| e.name).as_deref(), Some(name.as_str()));
        git_read(&app);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_copy_runs_on_its_thread_one_at_a_time() {
        let d = std::env::temp_dir().join(format!("coxswain-test-job-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        for f in ["one.txt", "two.txt"] {
            std::fs::write(a.join(f), f).unwrap();
        }
        let mut app = app(a.clone(), b.clone());
        app.transfer(Transfer::Copy, vec![a.join("one.txt"), a.join("two.txt")], b.clone(), None, None);
        assert!(app.job.is_some(), "it runs on its own; keys are taken meanwhile");
        // Another while it runs is not started, and the status line says what is going on.
        app.transfer(Transfer::Delete(true), vec![a.join("one.txt")], PathBuf::new(), None, None);
        assert!(app.status.as_deref().is_some_and(|s| s.contains('2')), "{:?}", app.status);
        let t = Instant::now();
        while app.job.is_some() {
            assert!(t.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "the job never ended");
            std::thread::sleep(Duration::from_millis(5));
            app.poll_job();
        }
        assert!(app.job.is_none());
        assert_eq!(std::fs::read_to_string(b.join("two.txt")).unwrap(), "two.txt");
        assert!(a.join("one.txt").exists(), "the delete asked for meanwhile did not run");
        let hint = t!("undo.hint", "key" => "Ctrl+Z");
        assert_eq!(app.status, Some(format!("{} · {hint}", t!("status.copied", "what" => tn!("items", 2)))));
        assert_eq!(app.action_label(Action::Undo), t!("undo.menu", "what" => t!("undo.what.copy", "what" => tn!("items", 2), "dir" => "b")));
        assert!(app.panels[1].entries.iter().any(|e| e.name == "one.txt"), "the panels are read again");
        // The app's threads (sizes, git) may still hold the folder open on Windows.
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn ctrl_z_moves_back() {
        let d = std::env::temp_dir().join(format!("coxswain-test-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("one.txt"), "1").unwrap();
        let mut app = app(a.clone(), b.clone());
        let wait = |app: &mut App| {
            let t = Instant::now();
            while app.job.is_some() {
                assert!(t.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "the job never ended");
                std::thread::sleep(Duration::from_millis(5));
                app.poll_job();
            }
        };
        app.transfer(Transfer::Move, vec![a.join("one.txt")], b.clone(), None, None);
        wait(&mut app);
        assert!(b.join("one.txt").exists());
        app.undo_last();
        wait(&mut app);
        assert!(a.join("one.txt").exists() && !b.join("one.txt").exists());
        assert_eq!(app.status, Some(t!("undo.done", "what" => t!("undo.what.move", "what" => "\"one.txt\"", "dir" => "b"))));
        app.undo_last();
        assert_eq!(app.status, Some(t!("undo.nothing")));
        // A replace refused for a reason that can pass (a second name) says so and is still there
        // to undo; with that gone, the next Ctrl+Z does it.
        use coxswain_core::replace;
        let (one, stop) = (a.join("one.txt"), std::sync::atomic::AtomicBool::new(false));
        let q = replace::Query { find: "1".into(), with: "2".into(), case: true, ..Default::default() };
        let plan = replace::plan(std::slice::from_ref(&one), &q, &stop, &Default::default()).unwrap();
        app.undo.push(replace::apply(&plan, &replace::picks(&plan), &stop, &Default::default()).unwrap().record);
        std::fs::hard_link(&one, b.join("other")).unwrap();
        app.undo_last();
        wait(&mut app);
        let label = t!("undo.what.replace", "what" => "\"one.txt\"");
        assert_eq!(app.status, Some(format!("{} · {}", t!("undo.menu", "what" => &label), t!("undo.hint", "key" => "Ctrl+Z"))));
        assert_eq!(std::fs::read_to_string(&one).unwrap(), "2");
        std::fs::remove_file(b.join("other")).unwrap();
        app.undo_last();
        wait(&mut app);
        assert_eq!(app.status, Some(t!("undo.done", "what" => &label)));
        assert_eq!(std::fs::read_to_string(&one).unwrap(), "1");
        // Refused twice, it lets the one before it by: the status line names that one, which the
        // next Ctrl+Z undoes.
        let two = a.join("two.txt");
        std::fs::write(&two, "1").unwrap();
        for f in [&two, &one] {
            let plan = replace::plan(std::slice::from_ref(f), &q, &stop, &Default::default()).unwrap();
            app.undo.push(replace::apply(&plan, &replace::picks(&plan), &stop, &Default::default()).unwrap().record);
        }
        std::fs::remove_file(&one).unwrap();
        for next in ["one.txt", "two.txt"] {
            app.undo_last();
            wait(&mut app);
            let label = t!("undo.what.replace", "what" => format!("\"{next}\""));
            assert_eq!(app.status, Some(format!("{} · {}", t!("undo.menu", "what" => label), t!("undo.hint", "key" => "Ctrl+Z"))));
        }
        app.undo_last();
        wait(&mut app);
        assert_eq!(std::fs::read_to_string(&two).unwrap(), "1");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Show keys as they arrive lists a key with what it runs, runs nothing, and closes on a
    /// second Esc only.
    #[test]
    fn keys_are_shown_as_they_arrive_and_run_nothing() {
        let d = std::env::temp_dir().join(format!("coxswain-test-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("other")).unwrap();
        let mut app = app(d.clone(), d.join("other"));
        app.act(Action::KeyTest);
        app.on_key(KeyEvent::new(CK::Char('u'), KeyModifiers::ALT));
        app.on_key(KeyEvent::new(CK::Esc, KeyModifiers::NONE));
        let Some(Dialog::Keys { lines, .. }) = &app.dialog else { panic!("Space view ran: {:?}", app.status) };
        assert!(lines[0].contains("ALT") && lines[0].contains(&format!("Alt+U → {}", Action::SpaceView.label())), "{lines:?}");
        assert_eq!(lines.len(), 2, "Esc is listed too");
        app.on_key(KeyEvent::new(CK::Esc, KeyModifiers::NONE));
        assert!(app.dialog.is_none(), "the second Esc closes it");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Shift+F10 on a file whose disk does not answer: the menu opens, without what the file's
    /// contents would add; the hint and the key line do not wait either.
    #[test]
    fn the_action_menu_opens_on_a_disk_that_does_not_answer() {
        let d = std::env::temp_dir().join(format!("coxswain-test-menu-silent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("other")).unwrap();
        let mut book = vec![0u8; 80];
        book[60..68].copy_from_slice(b"TEXtREAd");
        std::fs::write(d.join("story.pdb"), book).unwrap();
        let mut app = app(d.clone(), d.join("other"));
        app.panels[0].select(&d.join("story.pdb"));
        let menu = |app: &mut App| {
            app.on_key(KeyEvent::new(CK::F(10), KeyModifiers::SHIFT));
            let Some(Dialog::Menu { items, feature: "action_menu", .. }) = app.dialog.take() else { panic!("no menu") };
            items.iter().filter_map(|i| if let MenuRun::Action(a) = i.run { Some(a) } else { None }).collect::<Vec<_>>()
        };
        let whole = menu(&mut app);
        assert!(whole.contains(&Action::ConvertEbook));
        let silent = coxswain_core::clouds::silence(&app.panels[0].dir);
        app.status = None;
        app.hint_stale = true;
        app.follow_hint();
        app.follow_enter();
        let mut named = whole.clone();
        named.retain(|a| *a != Action::ConvertEbook);
        assert_eq!(menu(&mut app), named);
        silent.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(menu(&mut app), whole, "it answers again");
        git_read(&app);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// What Enter does is shown when a slow disk answers at last, and an entry passed over
    /// while another was looked at gets its line after it.
    #[test]
    fn the_key_line_takes_a_late_answer() {
        let d = std::env::temp_dir().join(format!("coxswain-test-late-line-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("other")).unwrap();
        for n in ["a.zip", "b.zip"] {
            std::fs::write(d.join(n), "").unwrap();
        }
        let mut app = app(d.clone(), d.join("other"));
        let (a, b) = (app.panels[0].dir.join("a.zip"), app.panels[0].dir.join("b.zip"));
        let silent = coxswain_core::clouds::silence(&app.panels[0].dir);
        app.panels[0].select(&a);
        app.follow_enter();
        assert_eq!(app.enter_on, Some((a.clone(), None)));
        app.enter_tx.send((a.clone(), Some("late".into()))).unwrap();
        app.follow_enter();
        assert_eq!(app.enter_on, Some((a.clone(), Some("late".into()))));
        app.panels[0].select(&b);
        app.follow_enter();
        assert_eq!(app.enter_on, Some((b.clone(), None)));
        silent.store(false, std::sync::atomic::Ordering::SeqCst);
        app.enter_tx.send((a, Some("late".into()))).unwrap();
        app.follow_enter();
        assert!(matches!(&app.enter_on, Some((on, Some(line))) if *on == b && line != "late"));
        git_read(&app);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Shift+F10 on a guide page: its menu offers Translate (t); choosing it or Esc is back on the page.
    #[test]
    fn a_guide_page_has_translate_in_its_action_menu() {
        let d = std::env::temp_dir().join(format!("coxswain-test-guide-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("other")).unwrap();
        let mut app = app(d.clone(), d.join("other"));
        app.manual_page(coxswain_core::manual::INDEX, 0, None);
        app.on_key(KeyEvent::new(CK::F(10), KeyModifiers::SHIFT));
        let Some(Dialog::Menu { title, items, feature: "full_guide", back: Some(_), .. }) = &app.dialog else { panic!("no menu") };
        assert!(items.len() == 1 && items[0].key == "t");
        // Drawn over the page, which stays in sight, with its whole title.
        let title = title.clone();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer();
        let rows: Vec<String> = (0..30).map(|y| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect();
        assert!(rows.iter().any(|r| r.contains(&title)), "{rows:#?}");
        assert!(rows[0].contains("Markdown"), "the page's own title row: {rows:#?}");
        // With no one to translate (Ask off here) it says why, on the page.
        app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
        assert!(matches!(&app.dialog, Some(Dialog::View { v, .. }) if v.guide.as_deref() == Some(coxswain_core::manual::INDEX)));
        app.on_key(KeyEvent::new(CK::F(10), KeyModifiers::SHIFT));
        app.dialog_key(Key::new(KeyCode::Esc, false, false, false));
        assert!(matches!(&app.dialog, Some(Dialog::View { v, .. }) if v.guide.as_deref() == Some(coxswain_core::manual::INDEX)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_action_menu_renames_what_is_under_the_cursor() {
        let d = std::env::temp_dir().join(format!("coxswain-test-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("other")).unwrap();
        std::fs::write(d.join("a.txt"), "a").unwrap();
        let mut app = app(d.clone(), d.join("other"));
        app.panels[0].select(&d.join("a.txt"));
        // Shift+F10 opens it, its title naming the file, under headings.
        app.on_key(KeyEvent::new(CK::F(10), KeyModifiers::SHIFT));
        let Some(Dialog::Menu { title, items, .. }) = &app.dialog else { panic!("no menu") };
        assert!(title.contains("a.txt"), "{title}");
        let at = items.iter().position(|i| matches!(i.run, MenuRun::Action(Action::Rename))).expect("Rename is listed");
        assert_eq!(items[at].key, "Shift+F6");
        assert!(items.iter().all(|i| i.group.is_some()));
        assert!(!items.iter().any(|i| matches!(i.run, MenuRun::Action(Action::Extract))), "not an archive");
        if let Some(Dialog::Menu { cursor, .. }) = &mut app.dialog {
            *cursor = at;
        }
        app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
        let Some(Dialog::Input { value, .. }) = &mut app.dialog else { panic!("no name asked") };
        assert_eq!(value, "a.txt", "the name to change");
        *value = "b.txt".into();
        app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
        let t = Instant::now();
        while app.job.is_some() {
            assert!(t.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "the job never ended");
            std::thread::sleep(Duration::from_millis(5));
            app.poll_job();
        }
        assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "a");
        assert_eq!(app.panel().current().map(|e| e.name).as_deref(), Some("b.txt"), "the cursor on the new name");
        // The hint fits the file, and Esc closes the menu without running anything.
        assert!(app.panel().subject().files == 1);
        app.act(Action::ActionMenu);
        app.dialog_key(Key::new(KeyCode::Esc, false, false, false));
        assert!(app.dialog.is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_panel_follows_its_folder_on_disk() {
        let d = std::env::temp_dir().join(format!("coxswain-test-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("other")).unwrap();
        std::fs::write(d.join("a.txt"), "").unwrap();
        let mut app = app(d.clone(), d.join("other"));
        app.panels[0].select(&d.join("a.txt"));
        app.follow_disk();
        std::fs::write(d.join("b.txt"), "").unwrap();
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(10));
        while !app.panels[0].entries.iter().any(|e| e.name == "b.txt") {
            assert!(Instant::now() < end, "never read again");
            std::thread::sleep(Duration::from_millis(50));
            app.follow_disk();
        }
        assert!(app.panels[0].entries.iter().any(|e| e.name == "b.txt"), "read again");
        assert_eq!(app.panel().current().map(|e| e.name).as_deref(), Some("a.txt"), "the cursor stays");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn git_is_read_again_only_for_the_panels_a_change_concerns() {
        let d = std::env::temp_dir().join(format!("coxswain-test-gitsides-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::create_dir_all(d.join("b")).unwrap();
        let mut app = app(d.join("a"), d.join("b"));
        assert_eq!(git_sides(&app.panels, &[d.join("a/x.txt")]), [0]);
        assert_eq!(git_sides(&app.panels, &[d.join("b")]), [1]);
        assert_eq!(git_sides(&app.panels, &[d.join("c.txt")]), Vec::<usize>::new());
        // Both folders in one repository: a change in either, or in its `.git`, is both's.
        app.panels[0].git = Some(git::Status { root: d.clone(), ..Default::default() });
        app.panels[1].git = Some(git::Status { root: d.clone(), ..Default::default() });
        assert_eq!(git_sides(&app.panels, &[d.join(".git/index")]), [0, 1]);
        // A read under way is not started twice: it is marked to run once more. The reads
        // the app started itself must be over first, or one ends between the two lines.
        git_read(&app);
        app.git_busy.lock().unwrap().insert(d.join("a"), false);
        app.refresh_git(&[0]);
        assert_eq!(app.git_busy.lock().unwrap().get(&d.join("a")), Some(&true));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A panel's title reads nothing while it draws: inside an archive the badge (read-only or
    /// not, a container image's tag) comes from a thread, and the frame drawn while that
    /// thread is held shows the folder alone; once it comes, the badge.
    #[test]
    fn a_title_badge_is_read_on_a_thread() {
        let d = crate::test_dir("badge");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        coxswain_core::archive::create(&d.join("pack.zip"), &[d.join("a.txt")]).unwrap();
        let mut app = app(d.clone(), d.clone());
        let hold = Arc::new(std::sync::RwLock::new(()));
        let held = hold.write().unwrap();
        app.place_hold = Some(hold.clone());
        app.cd(0, d.join("pack.zip"));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        let screen = |term: &ratatui::Terminal<ratatui::backend::TestBackend>| term.backend().buffer().content.iter().map(|c| c.symbol()).collect::<String>();
        let badge = format!("[{}]", t!("archive.badge"));
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        assert!(matches!(app.panels[0].place, Some((_, ui::Place::Archive(false, None)))), "drawn before it was read");
        assert!(!screen(&term).contains(&badge));
        drop(held);
        let (dir, place) = app.place_rx.recv_timeout(coxswain_core::test_limit(Duration::from_secs(10))).unwrap();
        app.place_tx.send((dir, place)).unwrap();
        let mut state = app.index.state();
        app.tick(&mut state);
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        assert!(screen(&term).contains(&badge), "{}", screen(&term));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A branch switched to runs git on a thread: the key returns at once, the status line
    /// says it is worked on, and what git said comes afterwards.
    #[test]
    fn a_branch_switch_runs_on_a_thread() {
        // The BSD and illumos test machines do not all have git.
        if coxswain_core::tools::which("git").is_none() {
            return;
        }
        let d = crate::test_dir("switch");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").current_dir(&d).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap().status.success(), "git {args:?}");
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(d.join("a.txt"), "a").unwrap();
        git(&["add", "a.txt"]);
        git(&["-c", "user.name=A", "-c", "user.email=a@example.org", "commit", "-qm", "one"]);
        git(&["branch", "other"]);
        let mut app = app(d.clone(), d.clone());
        let list = history::path_of(&d, history::View::Branches);
        app.dialog = Some(Dialog::Switch { title: t!("action.switch_branch"), text: String::new(), dir: list, entry: "other".into() });
        app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
        assert!(app.later.is_some(), "git runs on a thread");
        assert_eq!(app.status, Some(t!("status.busy", "what" => t!("action.switch_branch"))));
        // A dialog opened meanwhile (the editor, say) is never put away by what git said.
        app.dialog = Some(Dialog::Message { title: "open".into(), text: String::new() });
        let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(20));
        while std::fs::read_to_string(d.join(".git/HEAD")).unwrap().trim() != "ref: refs/heads/other" {
            assert!(Instant::now() < end, "the switch never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        app.poll_later();
        assert!(matches!(&app.dialog, Some(Dialog::Message { title, .. }) if title == "open"));
        assert!(app.later.is_some(), "taken up once the dialog closes");
        app.dialog = None;
        while app.later.is_some() {
            assert!(Instant::now() < end, "what git said never came");
            std::thread::sleep(Duration::from_millis(5));
            app.poll_later();
        }
        assert!(app.dialog.is_none(), "git refused: {:?}", app.status);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A folder not listed within `list_wait` (a million files) does not hold the keys: the
    /// panel shows `..` and the status line says it is being read, until the listing comes.
    #[test]
    fn a_slow_folder_is_listed_on_a_thread() {
        let d = std::env::temp_dir().join(format!("coxswain-test-slow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("big/inner")).unwrap();
        std::fs::write(d.join("big/a.txt"), "a").unwrap();
        let mut app = app(d.clone(), d.clone());
        app.list_wait = Duration::ZERO;
        // The listing waits until the panel has been looked at meanwhile.
        let hold = Arc::new(std::sync::RwLock::new(()));
        let held = hold.write().unwrap();
        app.list_hold = Some(hold.clone());
        app.cd(0, d.join("big"));
        let names = |app: &App| app.panels[0].entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&app), [".."], "only the way out while it is read");
        assert!(app.status.is_some(), "the status line says it is being read");
        drop(held);
        let (dir, keep, r) = app.list_rx.recv_timeout(coxswain_core::test_limit(Duration::from_secs(10))).unwrap();
        app.listed(dir, keep, r);
        assert_eq!(names(&app), ["..", "inner", "a.txt"]);
        assert!(app.status.is_none(), "and no longer says so");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The app starts drawing at once on a folder slow to list: both panels show `..` and the
    /// status line says it is being read, keys answer, and one listing fills both panels.
    #[test]
    fn the_first_panels_are_listed_on_a_thread() {
        let d = std::env::temp_dir().join(format!("coxswain-test-slowstart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("big/inner")).unwrap();
        std::fs::write(d.join("big/a.txt"), "a").unwrap();
        LIST_WAIT.set(Duration::ZERO);
        // The listing waits until the panels have been looked at meanwhile.
        let hold = Arc::new(std::sync::RwLock::new(()));
        let held = hold.write().unwrap();
        LIST_HOLD.set(Some(hold.clone()));
        let mut app = app(d.join("big"), d.join("big"));
        LIST_WAIT.set(Duration::from_secs(10));
        LIST_HOLD.set(None);
        let names = |app: &App, side: usize| app.panels[side].entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!((names(&app, 0), names(&app, 1)), (vec!["..".to_string()], vec!["..".to_string()]), "only the way out while it is read");
        assert!(app.status.is_some(), "the status line says it is being read");
        app.key_typed(Key::new(KeyCode::Tab, false, false, false));
        assert_eq!(app.active, 1, "a key answers meanwhile");
        drop(held);
        let (dir, keep, r) = app.list_rx.recv_timeout(coxswain_core::test_limit(Duration::from_secs(10))).unwrap();
        app.listed(dir, keep, r);
        assert_eq!(names(&app, 0), ["..", "inner", "a.txt"]);
        assert_eq!(names(&app, 1), ["..", "inner", "a.txt"], "one listing, both panels");
        assert!(app.status.is_none(), "and no longer says so");
        assert!(app.list_rx.recv_timeout(Duration::from_millis(300)).is_err(), "the folder was listed once");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_history_is_listed_on_a_thread_and_walks_up_when_there_is_none() {
        let d = std::env::temp_dir().join(format!("coxswain-test-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let mut app = app(d.clone(), d.clone());
        let h = history::path(&d.join("sub"), None);
        app.cd(0, h.clone());
        assert_eq!((app.panels[0].dir.as_path(), app.panels[0].entries.len()), (h.as_path(), 0), "not listed yet");
        assert!(app.status.is_some(), "the status line says it is being read");
        while app.panels[0].dir == h {
            let (dir, keep, r) = app.list_rx.recv_timeout(coxswain_core::test_limit(Duration::from_secs(10))).unwrap();
            app.listed(dir, keep, r);
        }
        assert_eq!(app.panels[0].dir, d.join("sub"), "not a repository: back to the folder");
        assert!(app.status.is_some(), "and says why");
        // The app's threads (sizes, git) may still hold the folder open on Windows.
        let _ = std::fs::remove_dir_all(d);
    }

    /// Quit while a job runs waits for it and says so; a second Quit leaves anyway (a job
    /// hung on a dead network mount).
    #[test]
    fn a_second_quit_leaves_a_hung_job() {
        let d = crate::test_dir("panels");
        let mut app = app(d.clone(), d.clone());
        let (_tx, rx) = mpsc::channel();
        app.job = Some(Job { op: Some(Transfer::Copy), src: vec![d.join("a.txt")], dst: d, password: None, select: None, line: "busy".into(), rx, stop: None, bytes: Arc::default(), way: None });
        app.act(Action::Quit);
        assert!(app.quit && app.job.is_some(), "the first waits");
        assert!(app.status.as_deref().is_some_and(|s| s.contains("F10")), "{:?}", app.status);
        app.act(Action::Quit);
        assert!(app.quit && app.job.is_none(), "the second leaves");
    }

    /// Quit while Make PDF searchable runs stops it and waits for it to end.
    #[test]
    fn quit_stops_make_pdf_searchable_and_waits() {
        let d = crate::test_dir("panels");
        let mut app = app(d.clone(), d);
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        app.searchable = Some(runs::Run { texts: "searchable", action: Action::SearchablePdf, names: vec!["scan.pdf".into()], at: 0, line: String::new(), shown: String::new(), started: Instant::now(), stop: stop.clone(), rx });
        app.act(Action::Quit);
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed), "stopped");
        assert!(app.quit && app.searchable.is_some(), "and waited for");
        tx.send(RunMsg::Done(vec![Err("stopped".into())])).unwrap();
        app.poll_searchable();
        assert!(app.searchable.is_none(), "then the app can leave");
    }

    /// A job whose thread ended without a word (a panic in it) is let go and said, so the app
    /// can still quit.
    #[test]
    fn a_job_whose_thread_died_is_let_go() {
        let d = crate::test_dir("panels");
        let mut app = app(d.clone(), d.clone());
        let (tx, rx) = mpsc::channel();
        tx.send(JobMsg::At(0)).unwrap();
        drop(tx);
        app.job = Some(Job { op: Some(Transfer::Copy), src: vec![d.join("a.txt")], dst: d, password: None, select: None, line: "busy".into(), rx, stop: None, bytes: Arc::default(), way: None });
        app.poll_job();
        assert!(app.job.is_none());
        assert!(matches!(app.dialog, Some(Dialog::Message { .. })), "and says so");
    }

    /// Esc on the progress line stops the file operation: the line says it is stopping, and
    /// then how far it got.
    #[test]
    fn esc_on_the_progress_line_stops_the_job() {
        let d = crate::test_dir("panels");
        let mut app = app(d.clone(), d.clone());
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        app.job = Some(Job { op: Some(Transfer::Copy), src: vec![d.join("a.txt")], dst: d.clone(), password: None, select: None, line: "busy".into(), rx, stop: Some(stop.clone()), bytes: Arc::default(), way: None });
        assert!(app.job.as_ref().unwrap().shown().contains("Esc"), "the line says Esc stops it");
        app.key_typed(Key::new(KeyCode::Esc, false, false, false));
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed), "stopped");
        assert!(app.status.as_ref().is_some_and(|s| s.contains(&t!("searchable.stopping"))), "{:?}", app.status);
        let line = coxswain_core::undo::stopped_line(coxswain_core::undo::Op::Copy, 1, 3);
        tx.send(JobMsg::Done(vec![], coxswain_core::undo::Record::new(coxswain_core::undo::Kind::Copy), Some(line.clone()))).unwrap();
        app.poll_job();
        assert!(app.job.is_none());
        assert_eq!(app.status.as_deref(), Some(line.as_str()));
        assert!(line.contains('1') && line.contains('3'), "{line}");
    }

    /// A folder not in a commit: back to the commit, which is read on a thread too, and the
    /// reason stays on the status line.
    #[test]
    fn a_folder_not_in_a_commit_says_why_when_it_walks_up() {
        let d = std::env::temp_dir().join(format!("coxswain-test-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "a").unwrap();
        let git = |args: &[&str]| coxswain_core::tools::command("git").arg("-C").arg(&d).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output();
        let made = git(&["init", "-q"]).is_ok_and(|o| o.status.success()) && git(&["add", "."]).is_ok_and(|o| o.status.success()) && git(&["commit", "-q", "-m", "one"]).is_ok_and(|o| o.status.success());
        if !made {
            return println!("no git");
        }
        let hash = String::from_utf8(git(&["rev-parse", "HEAD"]).unwrap().stdout).unwrap();
        let commit = history::path(&d, Some(hash.trim()));
        let mut app = app(d.clone(), d.clone());
        let gone = commit.join("no-such-folder");
        app.cd(0, gone.clone());
        while app.panels[0].dir == gone {
            let (dir, keep, r) = app.list_rx.recv_timeout(coxswain_core::test_limit(Duration::from_secs(10))).unwrap();
            app.listed(dir, keep, r);
        }
        let why = app.panels[0].error.clone();
        assert!(why.is_some());
        assert_eq!(app.panels[0].dir, commit, "back to the commit");
        // The commit, listed on its thread.
        let (dir, keep, r) = app.list_rx.recv_timeout(coxswain_core::test_limit(Duration::from_secs(10))).unwrap();
        app.listed(dir, keep, r);
        assert!(!app.panels[0].entries.is_empty(), "the commit is listed");
        assert_eq!(app.status, why, "the reason stays on the status line");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn find_keys_switch_kind_scope_and_view() {
        let d = crate::test_dir("panels");
        let mut app = app(d.clone(), d);
        let k = |c: KeyCode, ctrl: bool, alt: bool, shift: bool| Key::new(c, ctrl, alt, shift);
        let state = |app: &App| match &app.dialog {
            Some(Dialog::Search { chip, here, show, query, .. }) => Some((*chip, *here, *show, query.clone())),
            _ => None,
        };
        app.act(Action::SearchText);
        assert_eq!(state(&app), Some((Kind::InFiles, false, Show::List, String::new())), "Shift+F7 opens at In files");
        app.dialog_key(k(KeyCode::F(7), false, false, true));
        assert_eq!(state(&app).unwrap().0, Kind::All, "pressed again: All");
        app.dialog_key(k(KeyCode::Char('f'), true, false, false));
        assert!(state(&app).unwrap().1, "Ctrl+F: the panel's folder");
        app.dialog_key(k(KeyCode::F(7), false, true, false));
        assert!(!state(&app).unwrap().1, "Alt+F7: everywhere again");
        for want in [Kind::Names, Kind::InFiles, Kind::About, Kind::Ask, Kind::All] {
            app.dialog_key(k(KeyCode::Tab, false, false, false));
            assert_eq!(state(&app).unwrap().0, want);
        }
        app.dialog_key(k(KeyCode::Tab, false, false, true));
        assert_eq!(state(&app).unwrap().0, Kind::Ask, "Shift+Tab goes back");
        app.dialog_key(k(KeyCode::Tab, false, false, false));
        // A prefix goes with Tab.
        for c in "text: fuel".chars() {
            app.dialog_key(k(KeyCode::Char(c), false, false, false));
        }
        app.dialog_key(k(KeyCode::Tab, false, false, false));
        assert_eq!(state(&app).unwrap(), (Kind::Names, false, Show::List, "fuel".into()));
        // Ctrl+F7 with nothing typed: the Ask chip and the answer; Esc back to the list, then closed.
        app.dialog_key(k(KeyCode::Char('u'), true, false, false));
        while state(&app).is_some_and(|s| !s.3.is_empty()) {
            app.dialog_key(k(KeyCode::Backspace, false, false, false));
        }
        app.dialog_key(k(KeyCode::F(7), true, false, false));
        assert_eq!(state(&app).unwrap().0, Kind::Ask);
        assert_eq!(state(&app).unwrap().2, Show::Answer);
        app.dialog_key(k(KeyCode::F(1), false, false, false));
        assert_eq!(state(&app).unwrap().2, Show::Syntax, "F1: the syntax");
        app.dialog_key(k(KeyCode::Esc, false, false, false));
        assert_eq!(state(&app).unwrap().2, Show::List);
        assert_eq!(state(&app).unwrap().0, Kind::All);
        app.dialog_key(k(KeyCode::Esc, false, false, false));
        assert!(app.dialog.is_none(), "Esc in the list closes Find");
    }

    #[test]
    fn tab_in_the_pack_prompt_swaps_the_format() {
        let d = crate::test_dir("panels");
        let mut app = app(d.clone(), d);
        app.input("Pack", String::new(), "/x/rocket.zip".into(), Prompt::Pack(vec![]));
        let value = |app: &App| match &app.dialog {
            Some(Dialog::Input { value, .. }) => value.clone(),
            _ => panic!("the prompt stays open"),
        };
        app.dialog_key(Key::new(KeyCode::Tab, false, false, false));
        assert_eq!(value(&app), "/x/rocket.7z");
        assert!(app.status.is_some(), "the format's hint");
        app.dialog_key(Key::new(KeyCode::Tab, false, false, true));
        app.dialog_key(Key::new(KeyCode::Tab, false, false, true));
        assert_eq!(value(&app), "/x/rocket.tar.zst");
    }

    #[test]
    fn a_7z_with_locked_names_asks_for_its_password() {
        let d = std::env::temp_dir().join(format!("coxswain-test-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("plan.txt"), "fuel").unwrap();
        coxswain_core::archive::create_locked(&d.join("made.7z"), &[d.join("plan.txt")], Some("rocket"), true).unwrap();
        // Under another name: the password the app packed it with is kept for that path only.
        let z = d.join("secret.7z");
        std::fs::rename(d.join("made.7z"), &z).unwrap();
        let mut app = app(d.clone(), d.clone());
        app.cd(0, z.clone());
        assert_eq!(app.panels[0].dir, d, "nothing to list without it: back in its folder");
        assert!(matches!(&app.dialog, Some(Dialog::Input { prompt: Prompt::Unlock(0, dir), .. }) if *dir == z), "asked for the password");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Games inside a zip (and a zip in it) open on their board with F3 and Enter, as outside:
    /// a ChessBase archive, a ChessBase and a SCID database with the files beside them, PGN, SGF.
    #[test]
    #[cfg(feature = "games")]
    fn games_in_an_archive_open_as_games() {
        let _peeking = peeking();
        use coxswain_core::archive;
        let d = std::env::temp_dir().join(format!("coxswain-test-archive-games-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let files = d.join("files");
        std::fs::create_dir_all(&files).unwrap();
        let chess = Path::new(env!("CARGO_MANIFEST_DIR")).join("../coxswain-core/src/chess");
        let mut sources = vec![];
        for name in ["Games.cbv", "Games.cbh", "Games.cbg", "Games.cba", "Games.cbp", "Games.cbt", "test.si4", "test.sg4", "test.sn4", "hand.pgn"] {
            let dir = if name.starts_with("Games") { "cbh-test" } else { "scid-test" };
            std::fs::copy(chess.join(dir).join(name), files.join(name)).unwrap();
            sources.push(files.join(name));
        }
        std::fs::write(files.join("go.sgf"), "(;GM[1]SZ[9];B[ee];W[cc])").unwrap();
        sources.push(files.join("go.sgf"));
        archive::create(&files.join("inner.zip"), &[files.join("Games.cbv")]).unwrap();
        sources.push(files.join("inner.zip"));
        let zip = d.join("games.zip");
        archive::create(&zip, &sources).unwrap();
        let mut app = app(d.clone(), d.clone());
        let opens = |app: &mut App, dir: PathBuf, name: &str, a: Action| -> PathBuf {
            app.cd(0, dir);
            let at = app.panels[0].entries.iter().position(|e| e.name == name).unwrap_or_else(|| panic!("{name} listed"));
            app.panels[0].cursor = at;
            app.dialog = None;
            app.act(a);
            match app.dialog.take() {
                Some(Dialog::Preview(v)) => v.path().expect("a file"),
                _ => panic!("{name} ({a:?}): not on its board; said {:?}", app.status),
            }
        };
        // The first game's White, once the games list is whole; the limit only guards against a hang.
        let first = |p: &Path| {
            let lib = coxswain_core::chess::Library::open(p).unwrap();
            let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(20));
            while !lib.progress().done {
                assert!(Instant::now() < end, "{}: the games list never filled: {:?}", p.display(), lib.progress());
                std::thread::sleep(Duration::from_millis(5));
            }
            let got = lib.progress();
            assert!(got.error.is_none() && got.games > 0, "{}: no games: {got:?}", p.display());
            lib.row(0).unwrap_or_else(|| panic!("{}: no first row: {got:?}", p.display())).white
        };
        for a in [Action::View, Action::Open] {
            assert_eq!(first(&opens(&mut app, zip.clone(), "Games.cbv", a)), "Morphy, Paul");
            assert_eq!(first(&opens(&mut app, zip.clone(), "Games.cbh", a)), "Morphy, Paul", "its other files came along");
            assert!(!first(&opens(&mut app, zip.clone(), "test.si4", a)).is_empty(), "its other files came along");
            assert!(!first(&opens(&mut app, zip.clone(), "hand.pgn", a)).is_empty());
            opens(&mut app, zip.clone(), "go.sgf", a);
            assert_eq!(first(&opens(&mut app, zip.join("inner.zip"), "Games.cbv", a)), "Morphy, Paul");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// F3 on a BOM or a provenance statement inside a zip: its viewer, as on the disk, read as
    /// the zip unpacks it; its source (F3 there) in the built-in viewer, also with no copy.
    #[test]
    #[cfg(all(feature = "bom", feature = "provenance"))]
    fn a_bom_and_provenance_inside_an_archive_open_in_their_viewers() {
        let _peeking = peeking();
        let d = std::env::temp_dir().join(format!("coxswain-test-bom-inside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let core = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../coxswain-core/src");
        let (bom_file, stmt) = (d.join("keycloak.cdx.json"), d.join("statement-v1.json"));
        std::fs::copy(core.join("bom/testdata/cbomkit/keycloak.cdx.json"), &bom_file).unwrap();
        std::fs::copy(core.join("provenance/testdata/made/statement-v1.json"), &stmt).unwrap();
        let zip = d.join("release.zip");
        let jsonl = d.join("build.intoto.jsonl");
        std::fs::copy(core.join("provenance/testdata/made/lenient.intoto.jsonl"), &jsonl).unwrap();
        coxswain_core::archive::create(&zip, &[bom_file, stmt, jsonl]).unwrap();
        let mut app = app(d.clone(), d.clone());
        app.peek(zip.join("keycloak.cdx.json"));
        assert!(matches!(app.dialog, Some(Dialog::Preview(_))), "the BOM in blocks");
        let Some(Dialog::Preview(v)) = app.dialog.take() else { unreachable!() };
        app.source(&zip.join("keycloak.cdx.json"), Dialog::Preview(v));
        assert!(matches!(&app.dialog, Some(Dialog::View { back: Some(_), .. })), "its source, then back to it");
        app.dialog = None;
        app.peek(zip.join("statement-v1.json"));
        assert!(matches!(app.dialog, Some(Dialog::Preview(_))), "the provenance in blocks");
        app.dialog = None;
        app.peek(zip.join("build.intoto.jsonl"));
        assert!(matches!(app.dialog, Some(Dialog::Preview(_))), "a .intoto.jsonl too, not the log view");
        let _ = std::fs::remove_dir_all(d);
    }

    /// F3 on a BOM and on provenance: their previews in blocks, full screen (#1358); F3 there
    /// shows the source and comes back; compare asks for a file, starting with the one under the
    /// other panel's cursor.
    #[test]
    #[cfg(all(feature = "bom", feature = "provenance"))]
    fn a_bom_and_provenance_open_in_blocks() {
        use ratatui::backend::TestBackend;
        let d = std::env::temp_dir().join(format!("coxswain-test-bom-blocks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let core = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../coxswain-core/src");
        std::fs::copy(core.join("bom/testdata/cbomkit/keycloak.cdx.json"), d.join("keycloak.cdx.json")).unwrap();
        std::fs::copy(core.join("bom/testdata/cbomkit/keycloak.cdx.json"), d.join("older.cdx.json")).unwrap();
        std::fs::copy(core.join("provenance/testdata/made/statement-v1.json"), d.join("rocket.provenance.json")).unwrap();
        let mut app = app(d.clone(), d.clone());
        let screen = |app: &mut App| {
            // Wide enough for the compare prompt's whole path on macOS (its temp folder is long).
            let mut term = ratatui::Terminal::new(TestBackend::new(200, 45)).unwrap();
            term.draw(|f| ui::draw(f, app)).unwrap();
            let buf = term.backend().buffer();
            (0..45).map(|y| (0..200).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        // The session answers on a thread: poll until the screen shows it (the limit only guards a hang).
        let until = |app: &mut App, ok: &dyn Fn(&str) -> bool| {
            let end = Instant::now() + coxswain_core::test_limit(Duration::from_secs(10));
            loop {
                if let Some(Dialog::Preview(v)) = &mut app.dialog {
                    v.poll();
                }
                let s = screen(app);
                if ok(&s) || Instant::now() > end {
                    return s;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let at = |app: &App, name: &str| app.panels[0].entries.iter().position(|e| e.name == name).unwrap();
        app.panels[1].cursor = at(&app, "older.cdx.json");
        app.panels[0].cursor = at(&app, "keycloak.cdx.json");
        app.act(Action::View);
        assert!(matches!(app.dialog, Some(Dialog::Preview(_))), "{:?}", app.status);
        let s = until(&mut app, &|s| s.contains("Disallowed 3") && s.contains("● keycloak · Disallowed"));
        assert!(s.contains("Disallowed 3") && s.contains("▾ ● keycloak"), "the first two levels open: {s}");
        // The cursor resting on a row: its details follow (#1358).
        assert!(s.contains("● keycloak · Disallowed"), "the root's details: {s}");
        if let Some(Dialog::Preview(v)) = &mut app.dialog {
            v.focus_tree();
        }
        app.on_key(ratatui::crossterm::event::KeyEvent::new(ratatui::crossterm::event::KeyCode::Down, ratatui::crossterm::event::KeyModifiers::NONE));
        let s = until(&mut app, &|s| s.contains("● crypto · "));
        assert!(s.contains("● crypto · ") && !s.contains("● keycloak · Disallowed"), "the next row's details: {s}");
        // c asks for the older version, the other panel's file first.
        app.on_key(ratatui::crossterm::event::KeyEvent::new(ratatui::crossterm::event::KeyCode::Char('c'), ratatui::crossterm::event::KeyModifiers::NONE));
        let s = until(&mut app, &|s| s.contains("older.cdx.json"));
        assert!(s.contains("older.cdx.json"), "{s}");
        app.on_key(ratatui::crossterm::event::KeyEvent::new(ratatui::crossterm::event::KeyCode::Enter, ratatui::crossterm::event::KeyModifiers::NONE));
        let s = until(&mut app, &|s| s.contains("Compared with older.cdx.json"));
        assert!(s.contains("Compared with older.cdx.json"), "{s}");
        app.on_key(ratatui::crossterm::event::KeyEvent::new(ratatui::crossterm::event::KeyCode::F(3), ratatui::crossterm::event::KeyModifiers::NONE));
        assert!(matches!(&app.dialog, Some(Dialog::View { back: Some(_), .. })), "its source, then back to it");
        app.dialog = None;
        app.panels[0].cursor = at(&app, "rocket.provenance.json");
        app.act(Action::View);
        let s = until(&mut app, &|s| s.contains("Not verified") && s.contains("Outputs"));
        assert!(s.contains("Not verified") && s.contains("Outputs"), "{s}");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A 7z split into parts with one missing: Enter and F3 say which on the status line,
    /// whole over its lines at 80 columns, where the panel's info line cuts it.
    #[test]
    fn a_missing_part_is_said_whole() {
        use ratatui::backend::TestBackend;
        let d = std::env::temp_dir().join(format!("coxswain-test-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // Its start says its list of contents lies past the part there: the second is missing.
        let mut head = b"7z\xBC\xAF\x27\x1C\x00\x04\0\0\0\0".to_vec();
        head.extend(5000u64.to_le_bytes());
        head.extend(100u64.to_le_bytes());
        head.extend([0u8; 4]);
        head.resize(1000, 0);
        std::fs::write(d.join("6d.7z.001"), &head).unwrap();
        std::fs::write(d.join("6d.7z.003"), b"rest").unwrap();
        let mut app = app(d.clone(), d.clone());
        let at = app.panels[0].entries.iter().position(|e| e.name == "6d.7z.001").unwrap();
        app.panels[0].cursor = at;
        app.act(Action::View);
        assert!(app.dialog.is_none(), "not its bytes");
        let said = app.status.clone().unwrap_or_default();
        assert_eq!(said, t!("archive.part_missing", "name" => "6d.7z.002"));
        app.status = None;
        app.act(Action::Open);
        assert_eq!(app.panels[0].dir, d, "back in its folder");
        assert_eq!(app.status.as_deref(), Some(said.as_str()));
        let mut term = ratatui::Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer();
        let rows: Vec<String> = (0..24).map(|y| (0..80).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().trim_end().to_string()).collect();
        assert_eq!(rows[21..23].join(" "), said, "{rows:#?}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    #[cfg(unix)]
    fn an_interrupt_meant_for_the_command_leaves_the_app_running() {
        // The child interrupts its parent (this process); ignored here, the test goes on.
        run_in(Line::from("kill -INT $PPID".to_string()).command(), Path::new("/"), false).unwrap();
    }
}

/// Benchmarks on a big folder, ignored by default: `cargo test --release -p coxswain
/// --bin coxswain -- --ignored --nocapture perf_`. `COXSWAIN_BENCH_DIR` is the folder with
/// the data `coxswain-core`'s `tests/perf.rs` makes (`flat-100000` in it).
#[cfg(test)]
mod perf {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    #[ignore]
    fn perf_terminal_app_100k() {
        let Some(dir) = std::env::var_os("COXSWAIN_BENCH_DIR").map(|d| PathBuf::from(d).join("flat-100000")).filter(|d| d.is_dir()) else {
            return println!("no COXSWAIN_BENCH_DIR/flat-100000: run coxswain-core's perf_list_and_sort_100k first");
        };
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let mut app = App::new(Config::default(), dir.clone(), dir).unwrap();
        println!("App::new with 100k in both panels (list, sort): {:.0} ms", ms(t));
        let mut term = Terminal::new(TestBackend::new(200, 50)).unwrap();
        let t = Instant::now();
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        println!("first frame: {:.2} ms", ms(t));
        let t = Instant::now();
        for _ in 0..100 {
            term.draw(|f| ui::draw(f, &mut app)).unwrap();
        }
        println!("frame, nothing changed: {:.2} ms", ms(t) / 100.0);
        let t = Instant::now();
        for _ in 0..100 {
            app.act(Action::Down);
            term.draw(|f| ui::draw(f, &mut app)).unwrap();
        }
        println!("Down + frame: {:.2} ms", ms(t) / 100.0);
        let p = &mut app.panels[0];
        for e in p.entries.iter().skip(1) {
            p.marked.insert(e.path_in(&p.dir).into_owned());
        }
        let t = Instant::now();
        for _ in 0..100 {
            term.draw(|f| ui::draw(f, &mut app)).unwrap();
        }
        println!("frame with every entry marked: {:.2} ms", ms(t) / 100.0);
        let t = Instant::now();
        app.act(Action::SortSize);
        println!("sort by size: {:.0} ms", ms(t));
    }
}

#[cfg(test)]
mod panel_tests {
    use super::*;

    #[test]
    fn a_file_dropped_on_the_terminal_asks_copy_or_move_and_text_is_typed() {
        let d = std::env::temp_dir().join(format!("coxswain-test-paste-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("here")).unwrap();
        let f = d.join("a b.txt");
        std::fs::write(&f, "a").unwrap();
        let mut app = App::new(Config::default(), d.join("here"), d.clone()).unwrap();
        app.on_paste("ls");
        assert_eq!(app.cmdline, "ls");
        app.cmdline.clear();
        app.on_paste(&format!("'{}' ", f.display()));
        assert!(matches!(&app.dialog, Some(Dialog::Menu { feature: "drag_and_drop", items, .. }) if matches!(&items[0].run, MenuRun::Drop(p, false) if p == &[f.clone()])));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A user-menu entry with `%f` on `..` runs nothing (`rm -rf %d/%f` would remove the
    /// folder) and says why in the status line; on a file it runs.
    #[test]
    fn a_user_command_with_f_on_the_parent_entry_runs_nothing() {
        let d = std::env::temp_dir().join(format!("coxswain-test-user-parent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("panel")).unwrap();
        std::fs::write(d.join("panel/marker"), "").unwrap();
        let mut app = App::new(Config::default(), d.join("panel"), d.clone()).unwrap();
        let u = config::UserCommand { key: "x".into(), label: "x".into(), command: "rm -rf %d/%f".into(), wait: false, when: None };
        app.panel_mut().cursor = 0;
        assert!(app.panel().entries[0].is_parent());
        app.run_user(&u);
        assert!(app.run.is_none());
        assert_eq!(app.status.as_deref(), Some(t!("usermenu.needs_file").as_str()));
        assert!(d.join("panel/marker").exists());
        app.panel_mut().cursor = 1;
        app.run_user(&u);
        assert!(matches!(&app.run, Some(Run::Shell { .. })));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// With typing set to jump, a letter starts a quick search and the command line is on its own key.
    #[test]
    fn typing_letters_jumps_and_the_command_line_has_its_key() {
        let d = std::env::temp_dir().join(format!("coxswain-test-typing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for n in ["alpha", "beta"] {
            std::fs::write(d.join(n), "x").unwrap();
        }
        let cfg = Config { typing: "find".into(), ..Config::default() };
        let mut app = App::new(cfg, d.clone(), d.clone()).unwrap();
        let ch = |app: &mut App, c: char| app.key_typed(Key::new(KeyCode::Char(c), false, false, false));
        ch(&mut app, 'b');
        assert!(app.cmdline.is_empty() && app.quick.as_deref() == Some("b"));
        assert_eq!(app.panel().entries[app.panel().cursor].name, "beta");
        app.key_typed(Key::new(KeyCode::Esc, false, false, false));
        app.key_typed(Key::new(KeyCode::Char('k'), true, false, false));
        assert!(app.cmd_open);
        ch(&mut app, 'l');
        ch(&mut app, 's');
        assert_eq!(app.cmdline, "ls");
        // The default of the terminal app: letters go to the command line.
        let mut app = App::new(Config::default(), d.clone(), d.clone()).unwrap();
        ch(&mut app, 'l');
        assert_eq!(app.cmdline, "l");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Find's rows are rebuilt every frame: a cursor past the last one (rows gone under it)
    /// goes back onto one, it never stops the app.
    #[test]
    fn finds_cursor_past_the_rows_is_brought_back() {
        use ratatui::backend::TestBackend;
        let d = crate::test_dir("panels");
        let cfg = Config { check_updates: false, ..Config::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
        let hit = |n: &str| coxswain_core::index::Hit { path: d.join(n), is_dir: false, snippet: None, similar: None, game: None , away: None };
        let mut found = Found::default();
        found.names.hits = vec![hit("a.txt"), hit("b.txt")];
        found.names.total = 2;
        app.dialog = Some(Dialog::Search { query: "txt".into(), chip: Kind::All, here: false, found, cursor: 99, offset: 0, show: Show::List });
        let mut term = ratatui::Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        let Some(Dialog::Search { query, chip, found, cursor, .. }) = &app.dialog else { panic!() };
        let rows = app.find_rows(query, *chip, found);
        assert!(*cursor < rows.len() && rows[*cursor].selectable(), "{cursor} of {}", rows.len());
    }

    /// Enter on Find's not-plugged-in line hides those hits, and the cursor stays on the line
    /// when the new hits come, so Enter again shows them again; it never opens a hit (#1110).
    #[test]
    fn enter_on_the_not_plugged_in_line_keeps_the_cursor_on_it() {
        let d = crate::test_dir("panels");
        let cfg = Config { check_updates: false, ..Config::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
        let hit = |n: &str, away: bool| coxswain_core::index::Hit { path: d.join(n), away: away.then(|| coxswain_core::store::Away { label: "BACKUP1".into(), disk: None }), ..Default::default() };
        let mut found = Found::default();
        found.names.hits = vec![hit("a.txt", false), hit("b.txt", true)];
        found.names.total = 2;
        let away = |app: &App| {
            let Some(Dialog::Search { query, chip, found, cursor, .. }) = &app.dialog else { panic!("Find closed") };
            let rows = app.find_rows(query, *chip, found);
            (rows.iter().position(|r| matches!(r, Row::Away { .. })), *cursor)
        };
        let cursor = app.find_rows("txt", Kind::All, &found).iter().position(|r| matches!(r, Row::Away { .. })).unwrap();
        app.dialog = Some(Dialog::Search { query: "txt".into(), chip: Kind::All, here: false, found: found.clone(), cursor, offset: 0, show: Show::List });
        let (tx, rx) = mpsc::channel();
        app.search_rx = rx;
        let mut state = app.index.state();
        for _ in 0..2 {
            app.dialog_key(Key::new(KeyCode::Enter, false, false, false));
            let (at, cursor) = away(&app);
            assert_eq!(at, Some(cursor), "still on the line after Enter");
            tx.send((app.search_gen, found.clone())).unwrap();
            app.tick(&mut state);
            let (at, cursor) = away(&app);
            assert_eq!(at, Some(cursor), "still on the line when the hits came");
        }
    }

    /// A menu on a terminal of a few rows draws what fits, it never stops the app.
    #[test]
    fn a_menu_on_a_tiny_terminal_draws() {
        use ratatui::backend::TestBackend;
        let d = crate::test_dir("panels");
        let cfg = Config { check_updates: false, ..Config::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d, index).unwrap();
        let items = vec![MenuItem { key: "1".into(), label: "One".into(), run: MenuRun::Say(String::new()), group: None }];
        app.dialog = Some(Dialog::Menu { title: "M".into(), filter: String::new(), items, cursor: 0, direct: false, feature: "", back: None });
        for h in 1..=5 {
            let mut term = ratatui::Terminal::new(TestBackend::new(40, h)).unwrap();
            term.draw(|f| ui::draw(f, &mut app)).unwrap();
        }
        assert_eq!(menu_visible(&[MenuItem { key: "1".into(), label: "Copy".into(), run: MenuRun::Say(String::new()), group: None }], "COP"), [0]);
        // The exact command before an entry that only holds it (#1269).
        let item = |l: &str| MenuItem { key: String::new(), label: l.into(), run: MenuRun::Say(String::new()), group: None };
        let items = [item("Undo: move \"a.txt\" to the bin"), item("Empty the bin"), item("The bin"), item("The bin's folder")];
        assert_eq!(menu_visible(&items, "the bin"), [2, 3, 0, 1]);
        assert_eq!(menu_visible(&items, ""), [0, 1, 2, 3]);
    }

    #[test]
    fn a_measured_folder_sorts_by_size_and_the_cursor_stays() {
        let d = std::env::temp_dir().join(format!("coxswain-test-size-sort-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in ["big", "mid", "small"] {
            std::fs::create_dir_all(d.join(f)).unwrap();
        }
        std::fs::write(d.join("f.txt"), "x").unwrap();
        let cfg = Config { check_updates: false, folder_sizes: false, ..Config::default() };
        let index = crate::test_index(&cfg);
        let mut app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
        let names = |app: &App| app.panels[0].entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        let p = &mut app.panels[0];
        p.sort = SortKey::Size;
        p.resort();
        assert_eq!(names(&app), ["..", "big", "mid", "small", "f.txt"], "nothing measured: by name");
        app.panels[0].cursor = 1;
        app.panels[0].toggle_mark(1);
        for (f, n) in [("big", 5u64 << 30), ("mid", 50 << 20), ("small", 1 << 20)] {
            app.sizes_tx.send((d.clone(), d.join(f), n)).unwrap();
        }
        let mut state = app.index.state();
        app.tick(&mut state);
        assert_eq!(app.panels[0].marked_bytes, 5 << 30, "a marked folder counts its measured size");
        app.panels[0].resort_due = Some(Instant::now() - Duration::from_secs(1));
        app.tick(&mut state);
        assert_eq!(names(&app), ["..", "big", "mid", "small", "f.txt"]);
        app.sizes_tx.send((d.clone(), d.join("small"), 9 << 30)).unwrap();
        app.tick(&mut state);
        assert!(app.panels[0].resort_due.is_some(), "not at every arrival");
        app.panels[0].resort_due = Some(Instant::now() - Duration::from_secs(1));
        app.tick(&mut state);
        assert_eq!(names(&app), ["..", "small", "big", "mid", "f.txt"]);
        assert_eq!(app.panels[0].current().map(|e| e.name).as_deref(), Some("big"), "the cursor stays on its folder");
        assert_eq!(app.panels[0].marked_bytes, 5 << 30);
        // Windows keeps the folder while the app watches it: let it go first, and leave a
        // folder still held (the temporary folder's own) rather than fail.
        drop(app);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn marks_keep_their_bytes_and_a_sort_keeps_the_cursor() {
        let d = std::env::temp_dir().join(format!("coxswain-test-marks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (f, n) in [("a.txt", 1), ("b.txt", 20), ("c.txt", 300)] {
            std::fs::write(d.join(f), vec![0u8; n]).unwrap();
        }
        let mut p = Panel::new(d.clone(), false);
        p.toggle_mark(0); // `..` is never marked
        p.toggle_mark(2);
        p.toggle_mark(3);
        assert_eq!((p.marked.len(), p.marked_bytes), (2, 320));
        p.toggle_mark(2);
        assert_eq!((p.marked.len(), p.marked_bytes), (1, 300));
        p.cursor = 3;
        p.sort = SortKey::Size;
        p.resort();
        assert_eq!(p.current().map(|e| e.name).as_deref(), Some("c.txt"));
        assert_eq!(p.cursor, 1);
        assert_eq!(p.marked_bytes, 300);
        p.load(false);
        assert_eq!(p.marked_bytes, 300, "a reread counts again");
        p.clear_marks();
        assert_eq!((p.marked.len(), p.marked_bytes), (0, 0));
        std::fs::create_dir(d.join("sub")).unwrap();
        p.load(false);
        p.toggle_mark(1);
        p.mark_all();
        assert_eq!(p.marked.len(), 4, "files and the folder, never `..`");
        assert!(!p.marked.iter().any(|m| m.ends_with("..")));
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// Chinese, Japanese and Korean letters take two columns: panels, the key bar, Find and a dialog must
/// still line up.
#[cfg(test)]
mod wide_letters {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// The screen as cells: a wide letter's second cell is empty.
    fn draw(app: &mut App) -> Vec<Vec<String>> {
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect()
    }

    /// The columns where `c` stands in `row`.
    fn at(row: &[String], c: &str) -> Vec<usize> {
        row.iter().enumerate().filter(|(_, s)| *s == c).map(|(x, _)| x).collect()
    }

    /// The rows from `top` to `bottom` all have `c` in the same columns (and somewhere).
    fn same_columns(screen: &[Vec<String>], c: &str, rows: std::ops::Range<usize>) {
        let want = at(&screen[rows.start], c);
        assert!(!want.is_empty(), "no {c} in row {}", rows.start);
        for y in rows {
            assert_eq!(at(&screen[y], c), want, "row {y}: {}", screen[y].concat());
        }
    }

    /// A name with a newline, a tab or an escape in it is drawn with `?` there: the bars stay
    /// straight, and no control character reaches the terminal.
    #[cfg(unix)]
    #[test]
    fn control_characters_in_names_never_reach_the_terminal() {
        let d = std::env::temp_dir().join(format!("coxswain-test-ctrl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for f in ["new\nline.txt", "tab\there.txt", "esc\u{1b}]2;x\u{7}.txt", "plain.txt"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let cfg = Config { check_updates: false, ..Config::default() };
        let index = Client::with(None, &cfg.search, |_| {});
        let mut app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
        let s = draw(&mut app);
        same_columns(&s, "│", 2..18);
        assert!(s.iter().flatten().all(|c| !c.chars().any(char::is_control)));
        assert!(s.iter().any(|r| r.concat().contains("new?line.txt")), "shown as ls shows it");
        // The delete question names it the same way, on one line.
        let at = app.panels[0].entries.iter().position(|e| e.name.starts_with("new")).unwrap();
        app.panels[0].cursor = at;
        app.act(Action::Delete);
        let s = draw(&mut app);
        assert!(s.iter().any(|r| r.concat().contains("\"new?line.txt\"")));
        assert!(s.iter().flatten().all(|c| !c.chars().any(char::is_control)));
        git_read(&app);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_command_line_printed_before_it_runs_has_no_control_characters() {
        let line = Line { cmd: "$EDITOR 'notes\u{1b}]52;c;ZWNobyBoaQ==\u{7}.txt'".into(), env: Vec::new(), ask: false };
        let s = shell_banner(&line, Path::new("/tmp/a\u{1b}]2;x\u{7}b"));
        assert!(!s.chars().any(char::is_control), "{s:?}");
        assert_eq!(s, "/tmp/a?]2;x?b> $EDITOR 'notes?]52;c;ZWNobyBoaQ==?.txt'");
    }

    #[test]
    fn chinese_japanese_and_korean_line_up() {
        // The language is the whole process's: the check runs in a process of its own, so
        // no other test reads Japanese.
        if std::env::var_os("COXSWAIN_WIDE_TEST").is_none() {
            let program = coxswain_core::TestProgram::new();
            let out = std::process::Command::new(program.path())
                .args(["wide_letters::", "--test-threads=1"])
                .env("COXSWAIN_WIDE_TEST", "1")
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
            return;
        }
        let d = std::env::temp_dir().join(format!("coxswain-test-wide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("한국어 폴더")).unwrap();
        for f in ["日本語のとても長いファイルの名前です.txt", "보고서.txt", "a.txt"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        for lang in ["ja", "ko", "zh-TW", "zh-SG"] {
            coxswain_core::i18n::set_language(lang);
            let cfg = Config { check_updates: false, ..Config::default() };
            let index = crate::test_index(&cfg);
            let mut app = App::with_index(cfg, d.clone(), d.clone(), index).unwrap();
            app.panels[0].toggle_mark(1);
            let s = draw(&mut app);
            // Panels: the column bars run straight down, the headings are not cut, the marked
            // line is centred.
            same_columns(&s, "│", 2..18);
            assert!(!s[1].concat().contains('…'), "{lang}: {}", s[1].concat());
            let info = &s[20][1..39];
            let text: Vec<usize> = (0..info.len()).filter(|&x| info[x] != " ").collect();
            let (l, r) = (text[0], info.len() - 1 - text[text.len() - 1]);
            assert!(l.abs_diff(r) <= 2, "{lang}: not centred: {}", info.concat());
            // The key bar: each key number in its own slot, F12 (Settings) in the eleventh.
            let bar = &s[23];
            for n in 1..=9 {
                assert_eq!(bar[(n - 1) * 7], n.to_string(), "{lang}: {}", bar.concat());
            }
            assert_eq!(bar[70..72].concat(), "12", "{lang}: {}", bar.concat());
            // Find, with a Japanese query, and a dialog with a long Korean text.
            app.dialog = Some(Dialog::Search { query: "日本語 보고서".into(), chip: Kind::All, here: false, found: Found::default(), cursor: 0, offset: 0, show: Show::List });
            let s = draw(&mut app);
            same_columns(&s, "║", 3..20);
            app.dialog = Some(Dialog::Confirm { title: t!("dialog.delete"), text: "한국어 폴더와 日本語のファイルを完全に削除しますか".repeat(2), paths: vec![], forever: false });
            let s = draw(&mut app);
            // Its frame: from the corner that is not the panels' (row 0) to the bottom one.
            let top = (1..24).find(|&y| s[y].iter().any(|c| c == "╔")).unwrap();
            let bottom = (top..24).find(|&y| s[y].iter().any(|c| c == "╚")).unwrap();
            same_columns(&s, "║", top + 1..bottom);
            // Settings: the areas' bar and the frame run straight down, in every area.
            app.dialog = Some(Dialog::Settings(Box::new(settings::Settings::open(&app, "search"))));
            for _ in 0..settings::AREAS.len() {
                let s = draw(&mut app);
                same_columns(&s, "║", 1..23);
                // The bar runs down to the rule over the explanation, which takes the lines it needs.
                let rule = (1..23).find(|&y| s[y].iter().any(|c| c == "┴")).unwrap();
                same_columns(&s, "│", 1..rule);
                app.dialog_key(Key::new(KeyCode::Right, false, false, false));
            }
        }
        coxswain_core::i18n::set_language("en-GB");
        // On Windows a git the apps started in the folder (the status, on its thread) may still
        // be running there for a moment, and a process's folder cannot be removed.
        for _ in 0..50 {
            if std::fs::remove_dir_all(&d).is_ok() || !d.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
