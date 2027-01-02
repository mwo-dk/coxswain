//! What can be done with what is under the cursor, in both apps: the action menu (Shift+F10,
//! the Menu key) lists the actions that fit, under the headings of F1 and F9, and the status
//! line gives one short hint that fits, a few times each. Both are worked out from a
//! `Subject`, which each app makes from its panel.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::config::{Action, Config, Group};

/// What kind of folder the panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// A folder on disk.
    #[default]
    Disk,
    /// Inside an archive: changed by writing the archive anew.
    Archive,
    /// Inside a disk image: read-only, files are copied out.
    DiskImage,
    /// A git history or one of its commits: read-only.
    History,
    /// The list of a repository's branches.
    Branches,
    /// A ZFS snapshot or the list of them: read-only.
    Snapshot,
    /// A FreeBSD package's list of files: read-only.
    Package,
    /// The system's bin (`bin`): restored, deleted for good, copied out.
    Bin,
    /// A cloud object store (`storage`): read-only, objects are copied out.
    Storage,
}

/// What the menu and the hints are about: the marked entries, or the one under the cursor
/// when none is marked (none on `..`), and where they are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subject {
    pub files: usize,
    pub folders: usize,
    /// Of the files, those that are archives Coxswain opens.
    pub archives: usize,
    /// Of the files, the disk images that would open like folders if that option were on (0
    /// while it is on).
    pub disk_images: usize,
    /// Of the files, the PDFs (*Make PDF searchable*).
    pub pdfs: usize,
    /// Of the files, chess games or positions (`chess::format`).
    pub chess: usize,
    /// Of the files, videos and songs (`media::is_media`), and pictures ImageMagick takes
    /// (`media::is_picture`).
    pub media: usize,
    pub pictures: usize,
    /// Of the files, geodata by its name (`geo::is_vector`, and TIFF, which GDAL is asked about).
    pub geo: usize,
    /// Of the files, OpenSCAD models (`scad::is_model`).
    pub models: usize,
    /// Of the files, lists of checksums (`checksum::is_list`).
    pub sums: usize,
    /// Of the files, first parts of a split file (`split::joins_into`).
    pub parts: usize,
    /// Of the files, the `index.json` of an OCI image layout (`container_image::layout_index`).
    pub images: usize,
    /// Of the files, local models (`local_models::is_model`): their facts are in Properties.
    pub local_models: usize,
    /// Of the files, e-books calibre reads (`ebook::is_ebook`).
    pub ebooks: usize,
    /// Of the files, KiCad schematics and boards (`kicad::is_kicad`).
    pub kicad: usize,
    /// Of the files, AsciiDoc documents and draw.io diagrams (`export`).
    pub adocs: usize,
    pub drawios: usize,
    /// Of the files, those a preview tool shows (`preview_tools::for_path`).
    pub previewed: usize,
    /// Of the files, logs by their name (`logs::is_log_name`): *Follow log*.
    pub logs: usize,
    /// Of the files, web pages by their name (`viewers::is_page`): *Run this page's scripts*.
    pub pages: usize,
    /// The one entry is the one under the cursor (actions on a single entry take that one).
    pub one: bool,
    /// How many are marked.
    pub marked: usize,
    pub place: Place,
    /// The folder is in a git repository, on a ZFS dataset.
    pub git: bool,
    pub zfs: bool,
    /// The repository's system fetches without updating (git, Mercurial, Jujutsu:
    /// `remote::fetches`): Fetch is offered; Subversion and CVS get Pull only.
    pub fetches: bool,
    /// The folder may hold files of installed packages (`bsd::packages_here`).
    pub packages: bool,
    /// The panel shows a drive's top folder, or the cursor is on a folder measured at 1 GB or
    /// more: where Space is worth a hint.
    pub big: bool,
    /// Of the files, recordings and videos whose speech can be transcribed
    /// (`transcribe::is_speech`); and whether transcribing is on, so a folder offers it too.
    pub speech: usize,
    pub whisper: bool,
    /// Typing letters jumps to a name (`Config::type_to_jump`): the command line is on its own key.
    pub jump: bool,
    /// The disk did not answer: the files are counted by what their names tell alone.
    pub by_name: bool,
    /// How many tabs the panel has (`panel_tabs`); 0 from a caller that does not say counts as one.
    pub tabs: usize,
}

impl Subject {
    /// The counts of `list` (the marked entries, or the one under the cursor): its files and
    /// folders, and the kinds of file among them; the other fields are left at their default.
    /// Disk images (`.img`, `.vhd`) are known by their first bytes; a single file's are read for
    /// chess too (a Polyglot `.bin` book: the menu offers Open games on one), so the marked file
    /// counts as the one under the cursor does, in both apps.
    /// A file only in the cloud is not read for chess, nor a `.pdb` for a book's header: that
    /// would download it unasked.
    /// What the disk must be asked is asked on a thread of its own (`clouds::answered`): one that
    /// does not answer leaves what the names tell, and the menu opens.
    pub fn of(list: &[&crate::fs::Entry]) -> Subject {
        Subject::looked_at(list, |folders, look| crate::clouds::answered(crate::clouds::LookFor::Menu, folders, look))
    }

    /// `of`, the disk asked through `ask`.
    fn looked_at(list: &[&crate::fs::Entry], ask: impl FnOnce(Vec<PathBuf>, Box<dyn FnOnce(&AtomicUsize) -> Subject + Send>) -> Option<Subject>) -> Subject {
        let files: Vec<PathBuf> = list.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
        let named = Subject { folders: list.len() - files.len(), ..Subject::by_name(&files) };
        if files.is_empty() {
            return named;
        }
        let mut folders: Vec<PathBuf> = files.iter().filter_map(|p| p.parent()).map(PathBuf::from).collect();
        folders.dedup();
        let (single, open) = (list.len() == 1, crate::disk_image::open_on());
        let Some(read) = ask(folders, Box::new(move |steps| Subject::by_content(&files, single, open, steps))) else { return Subject { by_name: true, ..named } };
        Subject {
            archives: read.archives,
            disk_images: read.disk_images,
            chess: read.chess,
            images: read.images,
            local_models: read.local_models,
            ebooks: read.ebooks,
            ..named
        }
    }

    /// The counts of `files` that ask the disk (contents, or what lies beside them), each file a
    /// step. `single`: the one entry, read for chess too; `open`: disk images open like folders.
    fn by_content(files: &[PathBuf], single: bool, open: bool, steps: &AtomicUsize) -> Subject {
        let mut s = Subject::default();
        for p in files {
            let unasked = || crate::cloud::unasked(p);
            s.archives += crate::archive::opens(p) as usize;
            s.disk_images += (!open && crate::disk_image::is_disk_image(p)) as usize;
            s.chess += (if single && !unasked() { crate::chess::sniff(p) } else { crate::chess::format(p) }).is_some() as usize;
            s.images += crate::container_image::layout_index(p) as usize;
            s.local_models += crate::local_models::is_model(p) as usize;
            let pdb = crate::ebook::named(p) == Some("pdb");
            s.ebooks += (!(pdb && unasked()) && crate::ebook::is_ebook(p)) as usize;
            steps.fetch_add(1, Ordering::Relaxed);
        }
        s
    }

    /// The counts of `files` by their names alone, no disk asked: those `by_content` makes again
    /// here leave out what only the disk can tell.
    fn by_name(files: &[PathBuf]) -> Subject {
        let count = |f: &dyn Fn(&std::path::Path) -> bool| files.iter().filter(|p| f(p)).count();
        Subject {
            files: files.len(),
            archives: count(&crate::archive::opens_by_name),
            disk_images: if crate::disk_image::open_on() { 0 } else { count(&|p| cfg!(feature = "disk_images") && crate::disk_image::sure(p)) },
            pdfs: count(&crate::searchable::is_pdf),
            chess: count(&|p| crate::chess::format(p).is_some()),
            media: count(&crate::media::is_media),
            pictures: count(&crate::media::is_picture),
            // By name: a GeoTIFF is reached from F9 (and its preview).
            geo: count(&crate::geo::is_vector),
            models: count(&crate::scad::is_model),
            sums: count(&crate::checksum::is_list),
            parts: count(&|p| crate::split::joins_into(p).is_some()),
            local_models: count(&crate::local_models::is_named_model),
            ebooks: count(&|p| crate::ebook::named(p).is_some_and(|e| e != "pdb")),
            kicad: count(&crate::kicad::is_kicad),
            speech: count(&crate::transcribe::is_speech),
            adocs: count(&crate::export::is_adoc),
            drawios: count(&crate::export::is_drawio),
            previewed: count(&|p| crate::preview_tools::for_path(p).is_some()),
            logs: count(&|p| p.file_name().is_some_and(|n| crate::logs::is_log_name(&n.to_string_lossy()))),
            pages: count(&crate::viewers::is_page),
            ..Subject::default()
        }
    }

    /// `self`'s place and the rest the page knows (marked, git, Space's `big` …), with the
    /// counts of `list` as `of` makes them: the desktop app counts the entry under the cursor
    /// here, as the marked ones, so both menus and hints agree with the terminal app's.
    pub fn counting(self, list: &[&crate::fs::Entry]) -> Subject {
        self.with_counts(Subject::of(list))
    }

    /// `self`'s place and the rest the page knows, with the counts of `counts`.
    pub fn with_counts(self, counts: Subject) -> Subject {
        Subject {
            one: self.one,
            marked: self.marked,
            place: self.place,
            git: self.git,
            zfs: self.zfs,
            fetches: self.fetches,
            packages: self.packages,
            big: self.big,
            whisper: self.whisper,
            jump: self.jump,
            tabs: self.tabs,
            ..counts
        }
    }

    /// What kind of entries these are, for when a hint comes up anew.
    fn kind(&self) -> (Place, bool, bool, bool, bool) {
        (
            self.place,
            self.files > 0,
            self.folders > 0,
            self.archives > 0,
            self.marked > 1,
        )
    }
    fn count(&self) -> usize {
        self.files + self.folders
    }
    fn single(&self) -> bool {
        self.count() == 1 && self.one
    }
    /// Things can be changed here: on disk, or inside an archive.
    fn writable(&self) -> bool {
        matches!(self.place, Place::Disk | Place::Archive)
    }
}

impl Action {
    /// The action fits `s`, and belongs in its action menu.
    pub fn applies(self, s: &Subject) -> bool {
        use Action::*;
        let (n, disk) = (s.count(), s.place == Place::Disk);
        match self {
            // A file in a history is not opened: Enter says so.
            Open => s.single() && !(s.place == Place::History && s.files == 1),
            View => s.single() && s.files == 1,
            Edit | EditHere => s.single() && s.files == 1 && disk,
            CopyPath => s.single() && disk,
            Copy => n > 0 && s.place != Place::Branches,
            Move | Delete => n > 0 && s.writable(),
            Rename => s.single() && s.writable(),
            BatchRename => n > 1 && disk,
            // The marked entries, the one under the cursor, or on `..` the folder.
            Replace => disk,
            Attrs => n > 0 && disk,
            NewFolder => s.writable(),
            ClipCopy => n > 0 && disk,
            Properties => s.single() && disk,
            // The cursor's file against the other panel's, or two marked files.
            CompareFiles => {
                matches!(s.place, Place::Disk | Place::Snapshot) && (s.single() && s.files == 1 || s.marked == 2 && s.files == 2)
            }
            Pack => n > 0 && disk,
            Extract => s.archives > 0 && disk,
            DiskImages => s.disk_images > 0 && disk,
            SearchablePdf => s.pdfs > 0 && disk,
            ConvertMedia => s.media > 0 && disk,
            EditPictures => s.pictures > 0 && disk,
            ConvertGeodata => s.geo > 0 && disk,
            ExportModel => s.models > 0 && disk,
            ConvertEbook => s.ebooks > 0 && disk,
            ExportKicad => s.kicad > 0 && disk,
            MakeChecksums => n > 0 && disk,
            SplitFile => s.single() && s.files == 1 && disk,
            JoinParts => s.single() && s.parts == 1 && disk,
            VerifyChecksums => s.single() && s.sums == 1 && matches!(s.place, Place::Disk | Place::Snapshot),
            AdocPdf => s.adocs > 0 && disk,
            DrawioExport => s.drawios > 0 && disk,
            ScanViruses => n > 0 && disk,
            PreviewWith => s.single() && s.previewed == 1 && disk,
            FollowLog => s.single() && s.logs == 1 && disk,
            // Where the desktop app runs them; the terminal app says why it does not.
            PageScripts => s.single() && s.pages == 1 && disk && crate::preview::PAGE_SCRIPTS,
            LongFiles => s.single() && s.folders == 1 && disk,
            History => s.git && disk && (n == 0 || s.single()),
            HistoryAll | HistoryUpstream => s.place == Place::History || s.git && disk && (n == 0 || s.single()),
            Branches => s.git && disk,
            SwitchBranch => s.place == Place::Branches && s.single(),
            NewBranch => s.place == Place::Branches,
            Fetch => s.fetches && matches!(s.place, Place::Disk | Place::Branches),
            Pull => s.git && matches!(s.place, Place::Disk | Place::Branches),
            Snapshots => {
                s.zfs && (disk && (n == 0 || s.folders == 1 && s.one) || s.place == Place::Snapshot)
            }
            Package => s.packages && disk && s.single() && s.files == 1,
            BinRestore => s.place == Place::Bin && n > 0 && crate::bin::restores(),
            BinDelete => s.place == Place::Bin && n > 0,
            BinEmpty => s.place == Place::Bin,
            CloudStorage => s.place == Place::Storage && n == 0,
            Tag => n > 0 && disk,
            Notes => disk,
            Chess => s.single() && s.chess == 1 && matches!(s.place, Place::Disk | Place::Archive),
            Worktrees | GitTool | GitConfig => s.git && disk,
            Blame | LineHistory => s.git && disk && s.single() && s.files == 1,
            // A recording, or with transcribing on a folder of them too.
            Transcribe => disk && (s.speech > 0 || (s.whisper && s.folders > 0)),
            // Find, anywhere; duplicates among the folders, or in this one.
            Search | SearchText | Ask => true,
            Duplicates => disk && (s.folders > 0 || n == 0),
            // The folder under the cursor, else the panel's.
            SpaceView => disk,
            CompareFolders => s.place != Place::Branches,
            // On `..` with nothing marked: the panels themselves.
            // Show keys as they arrive too, where it crowds no file's menu.
            SwapPanels | SameDir | TogglePanels | KeyTest | NewTab => n == 0,
            // The panel's tabs, on `..` too, once it has more than one.
            CloseTab | NextTab | PrevTab | MoveTabLeft | MoveTabRight | MoveTabOther => n == 0 && s.tabs > 1,
            // What Coxswain can do, and Settings, from any menu.
            Features | Settings | PauseReading => true,
            // Where letters jump to names, the command line is a key away.
            CommandLine => s.jump,
            _ => false,
        }
    }
}

/// The headings the action menu shows, in its order: opening first, then the app (Settings,
/// what Coxswain can do), so Settings is found near the top, then looking and the rest.
const GROUPS: [Group; 8] = [
    Group::Moving,
    Group::App,
    Group::Viewing,
    Group::Files,
    Group::Archives,
    Group::Search,
    Group::Git,
    Group::Panels,
];

/// The action menu for `s`: under each heading the actions that fit, the most used first.
/// `gui`: the desktop app, which has actions the terminal app lacks.
pub fn actions(s: &Subject, gui: bool) -> Vec<(Group, Vec<Action>)> {
    GROUPS
        .iter()
        .map(|&g| {
            (
                g,
                g.actions()
                    .filter(|a| a.applies(s) && (gui || !a.gui_only()))
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

// ---------------------------------------------------------------- hints

/// How often each hint shows before it is not shown again.
pub const TIMES: u32 = 3;

/// The hints, the first that fits and is not used up showing: its id (its text is `hint.<id>`)
/// and the actions its text names, by placeholder.
const HINTS: &[(&str, &[(&str, Action)])] = &[
    // Before the general ones: a chess file is rare, and what to press on it is not guessed.
    ("chess", &[("key", Action::Chess)]),
    ("image", &[("key", Action::Open)]),
    // In the bin: what puts a file back is not guessed.
    ("bin", &[("key", Action::ActionMenu)]),
    // In cloud storage: nothing there changes, and a large object is copied out to be seen.
    ("storage", &[("key", Action::Copy)]),
    ("local_model", &[("key", Action::Properties)]),
    ("menu", &[("key", Action::ActionMenu)]),
    ("space", &[("key", Action::SpaceView)]),
    ("find", &[("key", Action::Search)]),
    ("features", &[("key", Action::Help)]),
    ("settings", &[("key", Action::Settings)]),
    ("quick", &[]),
    (
        "panels",
        &[
            ("swap", Action::SwapPanels),
            ("same", Action::SameDir),
            ("off", Action::TogglePanels),
        ],
    ),
    // After "panels": what opens a tab, and what goes to and moves them.
    (
        "tabs",
        &[
            ("new", Action::NewTab),
            ("next", Action::NextTab),
            ("move", Action::MoveTabRight),
        ],
    ),
    // Before "marked": two marked files are what Compare files takes.
    ("compare", &[("key", Action::CompareFiles)]),
    ("marked", &[("copy", Action::Copy), ("move", Action::Move)]),
    ("in_archive", &[("copy", Action::Copy)]),
    ("in_disk_image", &[("copy", Action::Copy)]),
    ("disk_image", &[("menu", Action::ActionMenu)]),
    ("archive", &[("extract", Action::Extract)]),
    ("pdf", &[("key", Action::SearchablePdf)]),
    ("media", &[("menu", Action::ActionMenu)]),
    ("geo", &[("menu", Action::ActionMenu)]),
    ("scad", &[("menu", Action::ActionMenu)]),
    ("ebook", &[("menu", Action::ActionMenu)]),
    ("kicad", &[("menu", Action::ActionMenu)]),
    ("speech", &[("key", Action::ActionMenu)]),
    ("adoc", &[("menu", Action::ActionMenu)]),
    ("drawio", &[("menu", Action::ActionMenu)]),
    // Before "file": that a page's scripts can run, sealed, is not guessed.
    ("page_scripts", &[("key", Action::PageScripts)]),
    // Before "file": what the viewer does with a log, and following one, are not guessed.
    ("log", &[("view", Action::View), ("menu", Action::ActionMenu)]),
    (
        "folder",
        &[("pack", Action::Pack), ("rename", Action::Rename)],
    ),
    // Before "file": who changed each line is not guessed.
    ("blame", &[("key", Action::Blame), ("history", Action::LineHistory)]),
    // After "folder": what search keeps of a folder's long files is not guessed.
    ("long_files", &[("key", Action::ActionMenu)]),
    (
        "file",
        &[
            ("view", Action::View),
            ("edit", Action::Edit),
            ("rename", Action::Rename),
        ],
    ),
    ("branches", &[("switch", Action::SwitchBranch)]),
    ("history", &[("all", Action::HistoryAll)]),
    ("upstream", &[("key", Action::HistoryUpstream)]),
    (
        "git",
        &[("branches", Action::Branches), ("history", Action::History)],
    ),
    ("git_tool", &[("key", Action::GitTool)]),
    ("fetch", &[("fetch", Action::Fetch), ("pull", Action::Pull)]),
    ("pull", &[("key", Action::Pull)]),
    ("zfs", &[("snapshots", Action::Snapshots)]),
];

fn fits(id: &str, s: &Subject) -> bool {
    let disk = s.place == Place::Disk;
    match id {
        "menu" => s.count() > 0,
        "bin" => s.place == Place::Bin,
        "storage" => s.place == Place::Storage,
        "find" | "features" | "settings" => true,
        "quick" => disk && s.count() > 0,
        "panels" | "tabs" => disk && s.count() == 0,
        "marked" => s.marked > 1 && s.writable(),
        "compare" => disk && s.marked == 2 && s.files == 2,
        "in_archive" => s.place == Place::Archive && s.files > 0,
        "in_disk_image" => s.place == Place::DiskImage && s.files > 0,
        "disk_image" => disk && s.single() && s.disk_images == 1,
        "pdf" => disk && s.pdfs > 0,
        "media" => disk && s.media + s.pictures > 0,
        "geo" => disk && s.geo > 0,
        "scad" => disk && s.models > 0,
        "ebook" => disk && s.ebooks > 0,
        "kicad" => disk && s.kicad > 0,
        "speech" => disk && s.single() && s.speech == 1,
        "adoc" => disk && s.single() && s.adocs == 1,
        "drawio" => disk && s.single() && s.drawios == 1,
        "log" => disk && s.single() && s.logs == 1,
        "page_scripts" => disk && s.single() && s.pages == 1 && crate::preview::PAGE_SCRIPTS,
        "archive" => disk && s.single() && s.archives == 1,
        "chess" => disk && s.single() && s.chess == 1,
        "image" => disk && s.single() && s.images == 1,
        "local_model" => disk && s.single() && s.local_models == 1,
        "folder" | "long_files" => disk && s.single() && s.folders == 1,
        "file" => disk && s.single() && s.files == 1 && s.archives == 0,
        "branches" => s.place == Place::Branches && s.single(),
        "history" | "upstream" => s.place == Place::History,
        "git" | "git_tool" => disk && s.git,
        "blame" => disk && s.git && s.single() && s.files == 1 && s.archives == 0,
        "fetch" => disk && s.fetches,
        "pull" => disk && s.git && !s.fetches,
        "zfs" => disk && s.zfs,
        "space" => disk && s.big,
        _ => false,
    }
}

/// The keys of `a` as the hint names them: "Shift+F10 / Menu".
fn keys(cfg: &Config, a: Action) -> Option<String> {
    cfg.keys.get(&a).filter(|k| !k.is_empty())?;
    Some(cfg.keys_shown(a))
}

/// The hint for `s`, given how often each was shown: its id and text. None when hints are off,
/// or every one that fits has been shown `TIMES` times, or one of its actions has no key.
pub fn pick(
    s: &Subject,
    cfg: &Config,
    shown: &BTreeMap<String, u32>,
) -> Option<(&'static str, String)> {
    if !cfg.hints {
        return None;
    }
    HINTS
        .iter()
        .filter(|(id, _)| fits(id, s) && shown.get(*id).copied().unwrap_or(0) < TIMES)
        .find_map(|(id, acts)| {
            let named: Option<Vec<(&str, String)>> = acts
                .iter()
                .map(|&(p, a)| keys(cfg, a).map(|k| (p, k)))
                .collect();
            let named = named?;
            let args: Vec<(&str, &str)> = named.iter().map(|(p, k)| (*p, k.as_str())).collect();
            Some((*id, crate::i18n::tr(&format!("hint.{id}"), &args)))
        })
}

/// `pick`, counted in `shown`, and whether that changed (then the caller saves it). `last` is
/// the subject the hint on show (its id) was picked for. A hint counts as shown once more when
/// it comes up anew: another hint was on show, or the cursor went to another kind of entry (a
/// file after a folder, several marked, into an archive). Moving from file to file keeps it,
/// and counts it once.
pub fn hint_in(
    s: &Subject,
    cfg: &Config,
    last: Option<(&Subject, &str)>,
    shown: &mut BTreeMap<String, u32>,
) -> (Option<(&'static str, String)>, bool) {
    let Some(h) = pick(s, cfg, shown) else {
        return (None, false);
    };
    let anew = last.is_none_or(|(was, id)| id != h.0 || was.kind() != s.kind());
    if anew {
        *shown.entry(h.0.to_string()).or_default() += 1;
    }
    (Some(h), anew)
}

/// The counts as `counted` last read or wrote them, with state.json's time then, when they
/// were read, and when that time was last looked at.
struct Shown {
    stamp: Option<std::time::SystemTime>,
    read: std::time::Instant,
    looked: std::time::Instant,
    counts: BTreeMap<String, u32>,
}
static SHOWN: std::sync::Mutex<Option<Shown>> = std::sync::Mutex::new(None);

/// When state.json was last written.
fn stamp() -> Option<std::time::SystemTime> {
    #[cfg(test)]
    STAMPS.with(|n| n.set(n.get() + 1));
    std::fs::metadata(crate::state::AppState::path()?)
        .ok()?
        .modified()
        .ok()
}

#[cfg(test)]
thread_local! {
    /// Times this thread looked at state.json's time.
    static STAMPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `f` on the hint counts in state.json, tried on the counts in memory first: the file is read
/// and written only when `f` says a count changed, not each time the cursor moves. Read again
/// when another app wrote it (a reset of the hints), or half a minute went by; its time is
/// looked at once a second at most, not at each hint.
fn counted<T>(f: impl Fn(&mut BTreeMap<String, u32>) -> (T, bool)) -> T {
    let mut known = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    counted_in(&mut known, std::time::Instant::now(), f)
}

/// `counted` with the counts `known`, at `now`.
fn counted_in<T>(known: &mut Option<Shown>, now: std::time::Instant, f: impl Fn(&mut BTreeMap<String, u32>) -> (T, bool)) -> T {
    use std::time::Duration;
    let since = |then: std::time::Instant| now.saturating_duration_since(then);
    if let Some(k) = known.as_mut().filter(|k| since(k.looked) >= Duration::from_secs(1)) {
        k.looked = now;
        if stamp() != k.stamp {
            *known = None;
        }
    }
    if known.as_ref().is_none_or(|k| since(k.read) >= Duration::from_secs(30)) {
        let stamp = stamp();
        let counts = crate::state::AppState::load().hints_shown;
        *known = Some(Shown { stamp, read: now, looked: now, counts });
    }
    // Tried on the counts in memory as they are: `f` changes them only when it says so, and
    // then they are read again from state.json below.
    let (out, changed) = f(&mut known.as_mut().unwrap().counts);
    if !changed {
        return out;
    }
    // What another app wrote since (a reset, its own counts) is read first.
    let ((out, counts), _) = crate::state::AppState::edit_if(|st| {
        let (out, changed) = f(&mut st.hints_shown);
        ((out, st.hints_shown.clone()), changed)
    });
    *known = Some(Shown { stamp: stamp(), read: now, looked: now, counts });
    out
}

/// The counts in memory forgotten: an app that cleared `hints_shown` itself (a reset) has
/// them read again at the next hint.
pub fn forget() {
    *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// `hint_in`, with the counts kept in state.json, written only when one changed.
pub fn hint(
    s: &Subject,
    cfg: &Config,
    last: Option<(&Subject, &str)>,
) -> Option<(&'static str, String)> {
    if !cfg.hints {
        return None;
    }
    counted(|shown| hint_in(s, cfg, last, shown))
}

/// Whether the hint `id`, shown where it applies rather than on the status line (Find's
/// scope), is still to be shown; counted in `shown` as shown once more when it is (so `shown`
/// changed exactly when this is true).
pub fn once_in(id: &str, cfg: &Config, shown: &mut BTreeMap<String, u32>) -> bool {
    if !cfg.hints {
        return false;
    }
    let n = shown.entry(id.to_string()).or_default();
    if *n >= TIMES {
        return false;
    }
    *n += 1;
    true
}

/// `once_in`, with the counts kept in state.json.
pub fn once(id: &str, cfg: &Config) -> bool {
    if !cfg.hints {
        return false;
    }
    counted(|shown| {
        let due = once_in(id, cfg, shown);
        (due, due)
    })
}

/// Whether the notice `id` (something off, said where it applies) is still to be said: true
/// once, ever, whatever the hints setting; counted in state.json with the hints.
pub fn first_time(id: &str) -> bool {
    counted(|shown| {
        let n = shown.entry(id.to_string()).or_default();
        let due = *n == 0;
        if due {
            *n = 1;
        }
        (due, due)
    })
}

/// How many runs from F9 or the action menu, never one by the action's key, bring the hint.
pub const MENU_RUNS: u32 = 3;

/// An action has just run, from its key or (`via_menu`) from F9 or the action menu: the hint
/// that names its key, once it was run from the menu `MENU_RUNS` times and never by the key.
/// Counted in `shown` as `menu_runs.<action>`, `key_used.<action>` and `via_menu.<action>`;
/// and whether that changed.
pub fn ran_in(a: Action, via_menu: bool, can_show: bool, cfg: &Config, shown: &mut BTreeMap<String, u32>) -> (Option<String>, bool) {
    let name = a.name();
    let used = format!("key_used.{name}");
    if shown.contains_key(&used) {
        return (None, false);
    }
    if !via_menu {
        shown.insert(used, 1);
        return (None, true);
    }
    let (runs, said) = (format!("menu_runs.{name}"), format!("via_menu.{name}"));
    // Shown all the times: nothing more to count.
    if shown.get(&said).copied().unwrap_or(0) >= TIMES {
        return (None, false);
    }
    let n = shown.entry(runs).or_default();
    *n += 1;
    // Where the status line is taken (a dialog opened, a message said) the hint waits for a later run.
    let due = *n >= MENU_RUNS && can_show;
    // A key-less action (F9 and the menu only) has no key to name.
    let Some(key) = keys(cfg, a).filter(|_| due) else {
        return (None, true);
    };
    *shown.entry(said).or_default() += 1;
    let settings = format!("{} → {}", Action::Settings.label(), crate::i18n::tr("settings.area.keys", &[]));
    let text = crate::i18n::tr(
        "hint.via_menu",
        &[
            ("action", &a.label()),
            ("settings", &settings),
            ("key", &key),
            ("menu", &cfg.keys_shown(Action::Menu)),
            ("key_test", &Action::KeyTest.label()),
        ],
    );
    (Some(text), true)
}

/// Whether `a` has run, by its key or from a menu, as `ran_in` counts it.
pub fn was_run(a: Action, shown: &BTreeMap<String, u32>) -> bool {
    ["key_used", "menu_runs"].iter().any(|k| shown.contains_key(&format!("{k}.{}", a.name())))
}

/// `ran_in`, with the counts kept in state.json, written only when one changed. The feature
/// tips go by them too (`was_run`), so with the hints off they are kept and nothing is said.
pub fn ran(a: Action, via_menu: bool, can_show: bool, cfg: &Config) -> Option<String> {
    if !cfg.hints && !cfg.tips {
        return None;
    }
    counted(|shown| ran_in(a, via_menu, can_show && cfg.hints, cfg, shown))
}

/// Every hint shows again (`coxswain --hints reset`, Settings → Behaviour), and what was run is
/// forgotten. An app that keeps the state in memory clears its `hints_shown` instead and saves that.
pub fn reset() -> std::io::Result<()> {
    forget();
    crate::state::AppState::edit(|st| st.hints_shown.clear()).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_named_after_menu_runs_never_by_key() {
        let cfg = Config::default();
        let mut shown = BTreeMap::new();
        let mut run = |menu| ran_in(Action::SpaceView, menu, true, &cfg, &mut shown).0;
        assert!(run(true).is_none() && run(true).is_none());
        let text = run(true).expect("the third run from the menu");
        assert!(text.contains(&cfg.keys_shown(Action::SpaceView)), "{text}");
        for _ in 0..2 {
            assert!(run(true).is_some());
        }
        assert!(run(true).is_none(), "shown TIMES times, then never");
        // Once the key was used, never.
        let mut shown = BTreeMap::new();
        assert_eq!(ran_in(Action::SpaceView, false, true, &cfg, &mut shown), (None, true));
        for _ in 0..5 {
            assert_eq!(ran_in(Action::SpaceView, true, true, &cfg, &mut shown), (None, false));
        }
        // Nowhere to say it: not spent.
        let mut shown = BTreeMap::new();
        for _ in 0..5 {
            assert!(ran_in(Action::SpaceView, true, false, &cfg, &mut shown).0.is_none());
        }
        assert!(ran_in(Action::SpaceView, true, true, &cfg, &mut shown).0.is_some());
        // No key, no hint.
        let none = Config::lenient("[keys]\nspace_view = []\n");
        let mut shown = BTreeMap::new();
        for _ in 0..5 {
            assert!(ran_in(Action::SpaceView, true, true, &none, &mut shown).0.is_none());
        }
    }

    #[test]
    #[cfg(feature = "games")]
    fn a_marked_book_and_disk_image_are_known_by_their_bytes() {
        let dir = std::env::temp_dir().join(format!("coxswain-subject-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let book = crate::chess::polyglot::tests::book(&dir);
        let img = dir.join("sd.img");
        let mut disk = vec![0u8; 2 << 20];
        disk[446 + 4] = 0x0c;
        disk[446 + 8..446 + 12].copy_from_slice(&2048u32.to_le_bytes());
        disk[446 + 12..446 + 16].copy_from_slice(&2048u32.to_le_bytes());
        disk[510..512].copy_from_slice(&[0x55, 0xAA]);
        std::fs::write(&img, disk).unwrap();
        let entry = |p: &std::path::Path| crate::fs::Entry { path: p.to_path_buf(), ..Default::default() };
        let (b, i) = (entry(&book), entry(&img));
        assert_eq!(Subject::of(&[&b]).chess, 1, "one book, by its bytes");
        let s = Subject::of(&[&i]);
        // Opened like a folder (an archive) when that option is on, else offered Disk images.
        assert_eq!(s.disk_images + s.archives, 1, "a raw disk by its partition table: {s:?}");
        // A FIFO by those names is never opened to wait for a writer: no count, no hang.
        #[cfg(unix)]
        for name in ["pipe.bin", "pipe.img"] {
            let p = dir.join(name);
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            let s = Subject::of(&[&entry(&p)]);
            assert_eq!((s.chess, s.disk_images + s.archives), (0, 0), "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A web page under the cursor offers its scripts where the desktop app runs them, in both
    /// apps' menus (the terminal app says why it does not run them), with a hint naming the key.
    #[test]
    fn a_page_offers_its_scripts_where_they_can_run() {
        let entry = crate::fs::Entry { path: "/w/report.HTML".into(), ..Default::default() };
        let page = Subject { one: true, ..Subject::of(&[&entry]) };
        assert_eq!(page.pages, 1);
        for gui in [true, false] {
            assert_eq!(names(&page, gui).contains(&"page_scripts"), crate::preview::PAGE_SCRIPTS, "gui {gui}");
        }
        let other = Subject { one: true, ..Subject::of(&[&crate::fs::Entry { path: "/w/notes.txt".into(), ..Default::default() }]) };
        assert!(!names(&other, true).contains(&"page_scripts"));
        // The general hints before it, used up.
        let shown: BTreeMap<String, u32> = HINTS.iter().take_while(|(id, _)| *id != "page_scripts").map(|(id, _)| (id.to_string(), TIMES)).collect();
        let hint = pick(&page, &Config::default(), &shown);
        assert_eq!(hint.map(|(id, _)| id == "page_scripts"), Some(crate::preview::PAGE_SCRIPTS));
    }

    /// The desktop app's cursor subject: where it is from the page, what it is from `of`, so
    /// a log or a page under the cursor offers what it offers when marked.
    #[test]
    fn the_cursor_is_counted_as_a_marked_entry() {
        let page = Subject { one: true, place: Place::Disk, git: true, big: true, whisper: true, jump: true, tabs: 2, ..Default::default() };
        let log = crate::fs::Entry { path: "/w/app.log".into(), ..Default::default() };
        let s = page.clone().counting(&[&log]);
        assert_eq!((s.files, s.logs), (1, 1));
        assert_eq!(Subject { files: 0, logs: 0, ..s.clone() }, page, "the page's fields kept");
        assert!(names(&s, true).contains(&"follow_log"));
        let html = crate::fs::Entry { path: "/w/page.html".into(), ..Default::default() };
        let s = page.counting(&[&html]);
        assert_eq!(s.pages, 1);
        assert_eq!(names(&s, true).contains(&"page_scripts"), crate::preview::PAGE_SCRIPTS);
    }

    /// The desktop app counts at every move of the cursor: a Palm book is known by its header,
    /// but one only in the cloud is not fetched for that, and a FIFO is not waited for.
    #[test]
    fn a_pdb_is_read_only_when_it_is_here() {
        let d = crate::fs::Scratch::named("menu-pdb");
        let book = d.join("story.pdb");
        let mut head = vec![0u8; 80];
        head[60..68].copy_from_slice(b"TEXtREAd");
        std::fs::write(&book, head).unwrap();
        let ebooks = |p: &std::path::Path| Subject::of(&[&crate::fs::Entry { path: p.into(), ..Default::default() }]).ebooks;
        assert_eq!(ebooks(&book), 1);
        crate::cloud::pretend(&book, true);
        assert_eq!(ebooks(&book), 0);
        crate::cloud::pretend(&book, false);
        #[cfg(unix)]
        {
            let pipe = d.join("pipe.pdb");
            crate::fs::fifo(&pipe);
            assert_eq!(ebooks(&pipe), 0);
        }
    }

    /// Shift+F10 on a share that is gone: the menu has what the names tell, at once from the
    /// second look on; other folders lose nothing, nor does this one once its disk answers.
    #[test]
    fn a_disk_that_does_not_answer_leaves_what_the_names_tell() {
        let (d, other) = (crate::fs::Scratch::named("menu-silent"), crate::fs::Scratch::named("menu-silent-other"));
        let mut head = vec![0u8; 80];
        head[60..68].copy_from_slice(b"TEXtREAd");
        for at in [&d, &other] {
            std::fs::write(at.join("story.pdb"), &head).unwrap();
        }
        let entries = |at: &std::path::Path| ["story.pdb", "b.mobi", "c.zip"].map(|n| crate::fs::Entry { path: at.join(n), ..Default::default() });
        let (here, there) = (entries(&d), entries(&other));
        let (here, there) = (here.iter().collect::<Vec<_>>(), there.iter().collect::<Vec<_>>());
        let whole = Subject::of(&here);
        assert_eq!((whole.files, whole.ebooks, whole.archives), (3, 2, 1));
        // The disk answers only once it is let go, and the first look waits for no time at all.
        let (go, held) = std::sync::mpsc::channel::<()>();
        let named = Subject::looked_at(&here, |folders, look| {
            crate::clouds::answered_in(crate::clouds::LookFor::Menu, folders, std::time::Duration::ZERO, move |steps| {
                let _ = held.recv();
                look(steps)
            }, |_| ())
        });
        assert_eq!(named, Subject { ebooks: 1, by_name: true, ..whole.clone() }, "the Palm book is known by its header alone");
        // This look would find the book, had it been made: it is not while the first one hangs.
        assert_eq!(Subject::of(&here), named);
        assert_eq!(Subject::of(&there), whole, "another folder is looked at as ever");
        go.send(()).unwrap();
        let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        while Subject::of(&here) != whole {
            assert!(std::time::Instant::now() < until, "still silent after its disk answered");
            std::thread::yield_now();
        }
    }

    fn names(s: &Subject, gui: bool) -> Vec<&'static str> {
        actions(s, gui)
            .into_iter()
            .flat_map(|(_, v)| v)
            .map(Action::name)
            .collect()
    }

    #[test]
    fn menu_fits_what_is_under_the_cursor() {
        let file = Subject {
            files: 1,
            one: true,
            ..Default::default()
        };
        let n = names(&file, true);
        assert_eq!(
            &n[..5],
            ["open", "features", "settings", "view", "edit"],
            "opening first, Settings near the top, then looking: {n:?}"
        );
        for a in ["copy", "move", "rename", "delete", "pack", "properties"] {
            assert!(n.contains(&a), "{a} in {n:?}");
        }
        assert!(!n.contains(&"extract") && !n.contains(&"history") && !n.contains(&"action_menu"));

        let folder = Subject {
            folders: 1,
            one: true,
            git: true,
            ..Default::default()
        };
        let n = names(&folder, false);
        assert!(
            !n.contains(&"view")
                && !n.contains(&"edit")
                && n.contains(&"pack")
                && n.contains(&"history")
                && n.contains(&"branches")
        );
        assert!(
            !n.contains(&"clip_copy"),
            "the terminal app has no clipboard: {n:?}"
        );

        let archive = Subject {
            files: 1,
            archives: 1,
            one: true,
            ..Default::default()
        };
        assert!(names(&archive, true).contains(&"extract"));

        // Several marked: what works on all of them, nothing for one.
        let marked = Subject {
            files: 2,
            folders: 1,
            marked: 3,
            ..Default::default()
        };
        let n = names(&marked, true);
        assert!(
            n.contains(&"copy")
                && n.contains(&"batch_rename")
                && !n.contains(&"rename")
                && !n.contains(&"open"),
            "{n:?}"
        );

        // Read-only places: nothing that changes.
        let snap = Subject {
            files: 1,
            one: true,
            place: Place::Snapshot,
            zfs: true,
            ..Default::default()
        };
        let n = names(&snap, true);
        assert!(
            n.contains(&"copy")
                && n.contains(&"snapshots")
                && !n.contains(&"delete")
                && !n.contains(&"rename"),
            "{n:?}"
        );

        // On `..` with nothing marked: what is done to the folder itself.
        let here = Subject {
            git: true,
            ..Default::default()
        };
        let n = names(&here, true);
        for a in [
            "new_folder",
            "notes",
            "search",
            "ask",
            "duplicates",
            "history",
            "worktrees",
            "swap_panels",
            "same_dir",
            "toggle_panels",
        ] {
            assert!(n.contains(&a), "{a} in {n:?}");
        }
        assert!(!n.contains(&"tag") && !n.contains(&"copy"), "{n:?}");
        // Find on a file too; duplicates and the panels not.
        let n = names(&file, true);
        assert!(
            n.contains(&"search")
                && n.contains(&"tag")
                && !n.contains(&"duplicates")
                && !n.contains(&"swap_panels"),
            "{n:?}"
        );
        assert!(
            !names(&file, false).contains(&"tag"),
            "the terminal app has no colour tags"
        );
    }

    /// A hint asked for at each move of the cursor, with nothing to count, looks at state.json's
    /// time once a second at most, not each time: the looks are counted, at a time given.
    #[test]
    fn a_hint_with_nothing_to_count_does_not_look_at_state_json_each_time() {
        let (mut known, t0) = (None, std::time::Instant::now());
        let nothing = |_: &mut BTreeMap<String, u32>| ((), false);
        counted_in(&mut known, t0, nothing);
        let looks = || STAMPS.with(|n| n.get());
        let before = looks();
        for _ in 0..1000 {
            counted_in(&mut known, t0, nothing);
        }
        assert_eq!(looks() - before, 0, "none within the second");
        counted_in(&mut known, t0 + std::time::Duration::from_secs(1), nothing);
        // Two when another test wrote state.json meanwhile: it is read again then.
        assert!((1..=2).contains(&(looks() - before)), "looked at a second later");
    }

    #[test]
    fn hints_count_when_they_come_up_anew() {
        let cfg = Config::default();
        let folder = Subject {
            folders: 1,
            one: true,
            ..Default::default()
        };
        let other = folder.clone();
        let mut shown = BTreeMap::new();
        let (h, changed) = hint_in(&folder, &cfg, None, &mut shown);
        let id = h.unwrap().0;
        assert!(changed && shown[id] == 1);
        // The same kind again (folder to folder): no count, nothing to save.
        assert!(!hint_in(&other, &cfg, Some((&folder, id)), &mut shown).1);
        assert_eq!(shown[id], 1);
        assert!(once_in("find_scope", &cfg, &mut shown));
        shown.insert("find_scope".into(), TIMES);
        assert!(!once_in("find_scope", &cfg, &mut shown));
    }

    #[test]
    fn hints_show_a_few_times_then_never() {
        let cfg = Config::default();
        assert_eq!(
            cfg.handy_key(Action::Search),
            Some("Ctrl+F"),
            "Find's scope names Ctrl+F, not Alt+F7"
        );
        assert_eq!(cfg.handy_key(Action::Copy), Some("F5"));
        let folder = Subject {
            folders: 1,
            one: true,
            ..Default::default()
        };
        let mut shown = BTreeMap::new();
        assert_eq!(pick(&folder, &cfg, &shown).map(|h| h.0), Some("menu"));
        assert!(pick(&folder, &cfg, &shown).unwrap().1.contains("Shift+F10"));
        shown.insert("menu".to_string(), TIMES);
        assert_eq!(pick(&folder, &cfg, &shown).map(|h| h.0), Some("find"));
        assert!(pick(&folder, &cfg, &shown).unwrap().1.contains("Ctrl+F"));
        shown.insert("find".to_string(), TIMES);
        assert_eq!(pick(&folder, &cfg, &shown).map(|h| h.0), Some("features"));
        assert!(pick(&folder, &cfg, &shown).unwrap().1.contains("F1"));
        shown.insert("features".to_string(), TIMES);
        assert_eq!(pick(&folder, &cfg, &shown).map(|h| h.0), Some("settings"));
        assert!(pick(&folder, &cfg, &shown).unwrap().1.contains("F12"));
        shown.insert("settings".to_string(), TIMES);
        assert_eq!(pick(&folder, &cfg, &shown).map(|h| h.0), Some("quick"));
        shown.insert("quick".to_string(), TIMES);
        let parent = Subject::default();
        let text = pick(&parent, &cfg, &shown).unwrap().1;
        assert!(
            text.contains("Ctrl+U") && text.contains("Alt+O") && text.contains("Ctrl+O"),
            "on ..: the panels: {text}"
        );
        let (id, text) = pick(&folder, &cfg, &shown).unwrap();
        assert_eq!(id, "folder");
        assert!(
            text.contains("Alt+F5") && text.contains("Shift+F6"),
            "{text}"
        );
        shown.insert("folder".to_string(), TIMES);
        // Then what search keeps of the folder's long files, by the action menu.
        let (id, text) = pick(&folder, &cfg, &shown).unwrap();
        assert_eq!(id, "long_files");
        assert!(text.contains("Shift+F10"), "{text}");
        shown.insert("long_files".to_string(), TIMES);
        assert_eq!(pick(&folder, &cfg, &shown), None);
        // A big folder, or a drive: where the space goes.
        let big = Subject { big: true, ..folder.clone() };
        let (id, text) = pick(&big, &cfg, &shown).unwrap();
        assert_eq!(id, "space");
        assert!(text.contains("Alt+U"), "{text}");
        assert!(names(&big, false).contains(&"space_view"));
        let marked = Subject {
            files: 3,
            marked: 3,
            ..Default::default()
        };
        assert!(pick(&marked, &cfg, &shown).unwrap().1.contains("F5"));
        // Off in Settings, or with a key unbound: none.
        assert_eq!(
            pick(
                &marked,
                &Config {
                    hints: false,
                    ..Config::default()
                },
                &shown
            ),
            None
        );
        let mut unbound = Config::default();
        unbound.keys.insert(Action::Copy, vec![]);
        assert_eq!(pick(&marked, &unbound, &shown), None);
    }
}
