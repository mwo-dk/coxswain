//! Archives, container images, disk images and comics on the preview blocks (#1353,
//! `docs/plugins/interactive.md`, "Each preview on the blocks", rows 14, 18 to 20).
//!
//! An archive is a `tree` of its entries, fetched by parent and range, with size and date
//! columns, sortable: the entries are listed once as browsing lists them (`archive::listed`, kept
//! and shared with the panels), and the tree is made of that list once, so a screen of a folder
//! of 50,000 files costs its 50 rows. A file picked shows its first bytes beside the tree, as
//! text or as hex. A container image is the same tree of its merged layers, with its facts as
//! `fields`; a disk image its facts, and the tree while it opens like a folder. A comic is a
//! `pager` of its pictures, each read out of it when its page is shown.
//!
//! Everything read is counted on the session's `Files` handle (`Files::work`): the bytes the
//! listing and the unpacking read, the entries decoded, and the rows given.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::{
    Arena, Block, Button, Count, Error, Event, Files, Kind, Next, Offer, Open, Preview, Source,
    Span, Step, Target, Want, MAX_LINES, MAX_NODES,
};
use crate::archive::{self, Listing};

/// Block ids, fixed for the session.
const STACK: u32 = 1;
const BESIDE: u32 = 2;
const FIELDS: u32 = 3;
const NOTE: u32 = 4;
const BUTTONS: u32 = 5;
const TREE: u32 = 6;
const ENTRY: u32 = 7;
const ENTRY_NOTE: u32 = 8;
const PAGER: u32 = 9;
/// A comic's page `n` is the picture with id `PAGE + n`.
const PAGE: u32 = 16;

/// The button that asks for a locked archive's password.
const UNLOCK: &str = "unlock";
/// The button that lists a large compressed archive.
const LIST: &str = "list";

/// The most rows the folders opened when an archive is shown add to its tree.
const OPEN_ROWS: usize = 500;
/// How deep the first view opens folders: a deep chain of single folders stops here.
const OPEN_DEPTH: usize = 16;
/// The most of a picked entry shown: its first 64 KiB.
const ENTRY_MAX: u64 = 64 * 1024;
/// Bytes on one line of hex.
const HEX_ROW: usize = 16;
/// The most of a compressed tar unpacked to list it when the preview opens.
const UNPACK_MOST: u64 = 16 * 1024 * 1024;
/// The largest comic page read out.
const PAGE_MAX: u64 = 64 * 1024 * 1024;
/// The most one tile may be: a larger page is made a smaller PNG.
const TILE_MAX: usize = 32 * 1024 * 1024;
/// A page made smaller is at most this many pixels a side.
const PAGE_SIDE: u32 = 4096;

/// What a node of the tree stands for.
#[derive(Debug)]
struct Node {
    /// Its whole name inside the archive: the first `len` bytes of entry `item`'s name.
    item: u32,
    len: u32,
    size: u64,
    modified: u64,
    dir: bool,
    /// Its children, in the order last sorted (`sorted`).
    children: Vec<u32>,
    sorted: Option<Option<(u32, bool)>>,
}

/// No parent: a node at the top.
const TOP: u32 = u32::MAX;

/// An archive's entries as a tree: each folder once (also those only named in its files'
/// paths), each name once in its folder (a later entry of a name takes the earlier one's place,
/// as unpacking gives it), every node by its index.
#[derive(Debug)]
struct Tree {
    listing: Listing,
    nodes: Vec<Node>,
    roots: Vec<u32>,
    roots_sorted: Option<Option<(u32, bool)>>,
}

impl std::fmt::Debug for Listing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Listing({})", self.len())
    }
}

impl Tree {
    fn new(listing: Listing) -> Tree {
        let mut nodes: Vec<Node> = Vec::with_capacity(listing.len());
        let mut parents: Vec<u32> = Vec::with_capacity(listing.len());
        let mut roots = vec![];
        {
            // Folders by their whole name; files only when the archive gives their name twice.
            let twice: std::collections::HashSet<&str> = listing.twice().iter().map(String::as_str).collect();
            let mut folders: HashMap<&str, u32> = HashMap::new();
            let mut files: HashMap<&str, u32> = HashMap::new();
            // The folder of the last entry: the next is in it, as a rule.
            let mut last: (&str, u32) = ("", TOP);
            for i in 0..listing.len() {
                let it = listing.get(i);
                let name = it.name;
                let at = name.rfind('/').map_or("", |cut| &name[..cut]);
                let parent = if at == last.0 {
                    last.1
                } else {
                    // Each folder on its way, made once.
                    let mut parent = TOP;
                    for (cut, _) in name.match_indices('/') {
                        let path = &name[..cut];
                        if path.is_empty() {
                            continue;
                        }
                        parent = match folders.get(path) {
                            Some(&n) => n,
                            None => {
                                let n = nodes.len() as u32;
                                nodes.push(Node { item: i as u32, len: cut as u32, size: 0, modified: 0, dir: true, children: vec![], sorted: None });
                                parents.push(parent);
                                add(&mut nodes, &mut roots, parent, n);
                                folders.insert(path, n);
                                n
                            }
                        };
                    }
                    last = (at, parent);
                    parent
                };
                let known = if it.dir { folders.get(name) } else if twice.contains(name) { files.get(name) } else { None };
                match known.copied() {
                    // A folder named again, or a name given twice: the later one's facts.
                    Some(n) => {
                        let node = &mut nodes[n as usize];
                        node.modified = it.modified;
                        if !it.dir {
                            (node.item, node.len, node.size) = (i as u32, name.len() as u32, if it.link { 0 } else { it.size });
                        }
                    }
                    None => {
                        let n = nodes.len() as u32;
                        let size = if it.dir || it.link { 0 } else { it.size };
                        nodes.push(Node { item: i as u32, len: name.len() as u32, size, modified: it.modified, dir: it.dir, children: vec![], sorted: None });
                        parents.push(parent);
                        add(&mut nodes, &mut roots, parent, n);
                        if it.dir {
                            folders.insert(name, n);
                        } else if twice.contains(name) {
                            files.insert(name, n);
                        }
                    }
                }
            }
        }
        // A folder's size is that of the files in it; its date the newest of its own and its
        // files'. Children come after their parents.
        for n in (0..nodes.len()).rev() {
            let p = parents[n];
            if p != TOP {
                let (size, modified) = (nodes[n].size, nodes[n].modified);
                let parent = &mut nodes[p as usize];
                parent.size = parent.size.saturating_add(size);
                parent.modified = parent.modified.max(modified);
            }
        }
        Tree { listing, nodes, roots, roots_sorted: None }
    }

    fn name(&self, n: u32) -> &str {
        let node = &self.nodes[n as usize];
        &self.listing.get(node.item as usize).name[..node.len as usize]
    }

    /// What the tree shows of a node: its name's last part.
    fn label(&self, n: u32) -> &str {
        let name = self.name(n);
        name.rsplit('/').next().unwrap_or(name)
    }

    /// The children of `parent` (none: the top), sorted by `sort` when they were sorted otherwise.
    fn children(&mut self, parent: Option<u32>, sort: Option<(u32, bool)>) -> &[u32] {
        let (mut list, was) = match parent {
            None => (std::mem::take(&mut self.roots), self.roots_sorted),
            Some(p) => {
                let node = &mut self.nodes[p as usize];
                (std::mem::take(&mut node.children), node.sorted)
            }
        };
        if was != Some(sort) {
            list.sort_by(|&a, &b| self.order(a, b, sort));
        }
        match parent {
            None => {
                (self.roots, self.roots_sorted) = (list, Some(sort));
                &self.roots
            }
            Some(p) => {
                let node = &mut self.nodes[p as usize];
                (node.children, node.sorted) = (list, Some(sort));
                &node.children
            }
        }
    }

    /// Folders first; then by name, size (column 0) or date (column 1).
    fn order(&self, a: u32, b: u32, sort: Option<(u32, bool)>) -> std::cmp::Ordering {
        let (x, y) = (&self.nodes[a as usize], &self.nodes[b as usize]);
        let by_name = || self.label(a).cmp(self.label(b));
        y.dir.cmp(&x.dir).then_with(|| {
            let o = match sort {
                Some((0, _)) => x.size.cmp(&y.size).then_with(by_name),
                Some((1, _)) => x.modified.cmp(&y.modified).then_with(by_name),
                _ => by_name(),
            };
            if matches!(sort, Some((_, true))) { o.reverse() } else { o }
        })
    }

    fn count(&self, n: u32) -> u64 {
        self.nodes[n as usize].children.len() as u64
    }

    /// The folders open when the tree is shown, sorted by `sort`: from the top, level by level,
    /// while every row they show fits in `OPEN_ROWS`, so a small archive shows every entry, as
    /// 2.40 listed them (#1573), and a large one only its first levels. Only the folders opened
    /// are sorted and counted: a 4 GB zip costs the same few hundred rows.
    fn first_opens(&mut self, sort: Option<(u32, bool)>) -> Vec<Open> {
        let mut opens = vec![];
        let mut rows = self.roots.len();
        let mut level = vec![None];
        // The folders of a level, with their place: a parent's children, then the next; at
        // most OPEN_DEPTH levels deep.
        for _ in 0..OPEN_DEPTH {
            if rows >= OPEN_ROWS || level.is_empty() {
                break;
            }
            let mut next = vec![];
            for parent in level {
                let kids = self.children(parent, sort).to_vec();
                for (i, k) in kids.into_iter().enumerate() {
                    let n = self.count(k) as usize;
                    if !self.nodes[k as usize].dir || n == 0 {
                        continue;
                    }
                    if rows + n > OPEN_ROWS {
                        return opens;
                    }
                    rows += n;
                    opens.push(Open { block: TREE, parent: parent.map(u64::from), index: i as u64, node: u64::from(k), children: n as u64 });
                    next.push(Some(k));
                }
            }
            level = next;
        }
        opens
    }
}

fn add(nodes: &mut [Node], roots: &mut Vec<u32>, parent: u32, n: u32) {
    if parent == TOP {
        roots.push(n);
    } else {
        nodes[parent as usize].children.push(n);
    }
}

/// A node as fetched: its id, and its size and date as shown.
#[derive(Debug)]
struct Row {
    node: u32,
    size: String,
    date: String,
}

/// A file picked in the tree: its name and its first bytes, as lines.
#[derive(Debug)]
struct Entry {
    lines: Vec<String>,
    /// Said instead of its bytes: locked, or why it cannot be read.
    note: Option<String>,
}

/// Whether the file is an archive, a disk image or a comic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Archive,
    Disk,
}

/// The texts of the view, in the user's language, made once at opening so views borrow them.
#[derive(Debug)]
struct Texts {
    title: String,
    columns: [String; 2],
    unlock: String,
    unlock_prompt: String,
    list: String,
}

impl Texts {
    fn new(path: &Path) -> Texts {
        Texts {
            title: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            columns: [crate::t!("details.col.size"), crate::t!("details.col.modified")],
            unlock: crate::t!("archive.preview_unlock"),
            unlock_prompt: crate::t!("archive.locked_label"),
            list: crate::t!("preview.archive_list"),
        }
    }
}

/// An archive, a container image or a disk image as a tree of its entries.
#[derive(Debug)]
pub struct Archive {
    files: Files,
    path: PathBuf,
    what: What,
    texts: Texts,
    tree: Option<Tree>,
    /// Facts of a container or disk image.
    fields: Vec<(String, String)>,
    /// Lines said above the tree: why it shows no tree, what to do next.
    note: Vec<String>,
    /// Its names are locked: the password button.
    locked: bool,
    /// Too large to unpack for a look: listed only with the list button.
    waits: bool,
    /// Buttons the app runs itself (Settings, copy a line): id and label.
    app_buttons: Vec<(String, String)>,
    /// The status line: how many entries.
    status: String,
    sort: Option<(u32, bool)>,
    /// The tree's revision: a new one for each sort.
    revision: u32,
    /// The folders the tree opens with (`Tree::first_opens`), and the `reveal` that opens them
    /// again after a new listing or sort.
    opens: Vec<Open>,
    reveal: u32,
    entry: Option<Entry>,
    entry_revision: u32,
    /// A pick still unpacking on its thread.
    picking: Option<Picking>,
    /// The Stop of the newest pick's thread: a newer pick, a folder picked, a password or the
    /// session's end stops it, so quick picks never unpack side by side (#1449).
    stop: Arc<AtomicBool>,
    /// What the last fetch got ready.
    rows: Vec<Row>,
    lines: Range<usize>,
    /// The block the last fetch was for.
    fetched: Option<u32>,
    /// The file held for as long as the session lives (a copy of an archive inside another).
    _hold: archive::CopyHold,
}

impl Archive {
    /// Whether this session shows `kind` for `path`: a file on the disk, its module on.
    pub fn reads(path: &Path, kind: &str) -> bool {
        let disk = kind == "disk_image";
        (kind == "archive" || disk)
            && crate::modules::off_for(kind).is_none()
            && path.is_file()
            // Only on the disk: a file only in the cloud is not downloaded for a look.
            && !crate::cloud::unasked(path)
            // A .vhd or .img that is none (VHDL source) is no disk image.
            && (!disk || crate::disk_image::sure(path) || crate::disk_image::facts(path).is_some())
    }

    fn list(&mut self) {
        let work = self.files.work().clone();
        self.note.clear();
        self.locked = false;
        self.tree = None;
        if self.what == What::Disk && !archive::opens(&self.path) {
            return;
        }
        // A compressed tar (or container image) too large to unpack whose list is not kept: a
        // cursor resting on it unpacks nothing, until the button is pressed.
        if self.waits {
            self.note.push(crate::t!("preview.archive_waits"));
            return;
        }
        match archive::listed(&self.path, &work) {
            Ok(l) => {
                let n = l.len();
                self.status = crate::tn!("preview.archive", n, "n" => n);
                self.tree = Some(Tree::new(l));
                self.open_first();
            }
            Err(e) if e.to_string().contains(archive::LOCKED) => {
                self.note.push(crate::t!("archive.preview_locked"));
                self.locked = true;
            }
            Err(e) => self.note.push(e.to_string()),
        }
    }

    /// The folders opened anew: the apps open them when `reveal` changes.
    fn open_first(&mut self) {
        let sort = self.sort;
        self.opens = self.tree.as_mut().map(|t| t.first_opens(sort)).unwrap_or_default();
        self.reveal = self.reveal.wrapping_add(1);
    }

    /// The first bytes of the file `node`: as text when they are text, else as hex.
    /// The first bytes of the file `node`, unpacked on a thread of its own (one deep in a solid
    /// 7z or a compressed tar unpacks all before it): *Reading…* beside the tree, the view busy,
    /// until a tick finds it done.
    fn pick(&mut self, node: u32) {
        let Some(tree) = &self.tree else { return };
        let inner = tree.name(node).to_string();
        let path = inner.split('/').fold(self.path.clone(), |p, part| p.join(part));
        self.entry_revision = self.entry_revision.wrapping_add(1);
        self.entry = Some(Entry { lines: vec![], note: Some(crate::t!("preview.reading")) });
        let slot: Picking = Arc::default();
        self.stop_pick();
        self.picking = Some(slot.clone());
        let (work, stop) = (self.files.work().clone(), self.stop.clone());
        std::thread::spawn(move || {
            let got = entry_of(crate::stop::during(&stop, || archive::head_in(&path, ENTRY_MAX, &work)));
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(got);
        });
    }

    /// The pick under way stopped, and its answer not shown; the next pick has a Stop of its own.
    fn stop_pick(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        self.picking = None;
    }

    /// The picked file's first bytes, when its thread is done: whether the view changed.
    fn picked(&mut self) -> bool {
        let Some(slot) = &self.picking else { return false };
        let Some((entry, locked)) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() else { return false };
        self.picking = None;
        self.locked |= locked;
        self.entry = Some(entry);
        self.entry_revision = self.entry_revision.wrapping_add(1);
        true
    }
}

impl Drop for Archive {
    /// A pick still unpacking stops with the session.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Where a pick's thread leaves the file's first bytes, and whether it was locked.
type Picking = Arc<Mutex<Option<(Entry, bool)>>>;

/// What `head_in` gave, as shown beside the tree; and whether it wants a password.
fn entry_of(got: std::io::Result<(Vec<u8>, bool)>) -> (Entry, bool) {
    match got {
        Ok((mut bytes, more)) => {
            // Cut at 64 KiB, perhaps inside a character: text up to the last whole one.
            if more && let Err(e) = std::str::from_utf8(&bytes) && e.error_len().is_none() {
                bytes.truncate(e.valid_up_to());
            }
            (Entry { lines: shown(&bytes), note: None }, false)
        }
        Err(e) if e.to_string().contains(archive::LOCKED) => (Entry { lines: vec![], note: Some(crate::t!("archive.preview_locked")) }, true),
        Err(e) => (Entry { lines: vec![], note: Some(e.to_string()) }, false),
    }
}

/// `bytes` as lines: text when it is UTF-8 with no NUL, else hex and the printable characters.
fn shown(bytes: &[u8]) -> Vec<String> {
    if let Ok(text) = std::str::from_utf8(bytes)
        && !text.contains('\0')
    {
        return text.lines().map(|l| l.replace('\t', "    ")).collect();
    }
    bytes
        .chunks(HEX_ROW)
        .enumerate()
        .map(|(i, row)| {
            let mut l = format!("{:08x} ", i * HEX_ROW);
            for b in row {
                l.push_str(&format!(" {b:02x}"));
            }
            l.push_str(&"   ".repeat(HEX_ROW - row.len()));
            l.push_str("  ");
            l.extend(row.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }));
            l
        })
        .collect()
}

/// The key of an action as the app that asks shows it, from the user's keymap.
fn keys(offer: &Offer) -> impl Fn(crate::config::Action) -> String {
    let cfg = crate::config::Config::load().unwrap_or_default();
    let app = offer.app;
    move |a| match app {
        super::App::Terminal => cfg.tty_key(a),
        super::App::Desktop => cfg.handy_key(a),
    }
    .unwrap_or_default()
    .to_string()
}

/// The file a session shows: file 0, on the disk.
fn path_of(files: &Files) -> Result<PathBuf, Error> {
    match files.source(0) {
        Some(Source::Path(p)) => Ok(p),
        Some(Source::Memory(_)) | None => Err(Error::Failed("no file".into())),
    }
}

/// Splits 100 between parts by their weights.
fn shares(weights: &[u32]) -> Vec<u8> {
    let total: u32 = weights.iter().sum::<u32>().max(1);
    let mut out: Vec<u8> = weights.iter().map(|w| (w * 100 / total) as u8).collect();
    let given: u32 = out.iter().map(|&s| u32::from(s)).sum();
    if let Some(last) = out.last_mut() {
        *last += (100 - given) as u8;
    }
    out
}

impl Preview for Archive {
    fn open(files: Files, kind: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let path = path_of(&files)?;
        let what = if kind == "disk_image" { What::Disk } else { What::Archive };
        let fields = match what {
            What::Disk => crate::disk_image::facts(&path).map(|f| crate::disk_image::lines(&f)).unwrap_or_default(),
            // The desktop app shows a file's facts under every preview (`facts::facts`) already.
            What::Archive if archive::is_image(&path) && offer.app == super::App::Terminal => crate::container_image::facts(&path).unwrap_or_default(),
            What::Archive => vec![],
        };
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        // A compressed tar is unpacked whole to be listed: past `UNPACK_MOST`, only when asked
        // (a cursor resting on it in the desktop app opens this session).
        let waits = what == What::Archive && (archive::waits_to_be_opened(&path, size) || archive::unpacks_to_list(&path, size, UNPACK_MOST));
        let mut a = Archive {
            texts: Texts::new(&path),
            files,
            path: path.clone(),
            what,
            tree: None,
            fields,
            note: vec![],
            locked: false,
            waits,
            app_buttons: vec![],
            status: String::new(),
            sort: None,
            revision: 0,
            opens: vec![],
            reveal: 0,
            entry: None,
            entry_revision: 0,
            picking: None,
            stop: Arc::default(),
            rows: vec![],
            lines: 0..0,
            fetched: None,
            _hold: archive::hold_copy(&path),
        };
        a.list();
        let key = keys(offer);
        let open = key(crate::config::Action::Open);
        // Without the disk_images module no disk image reaches this session (`reads`).
        #[cfg(feature = "disk_images")]
        if what == What::Disk {
            use crate::disk_image::Next;
            match crate::disk_image::next() {
                // The terminal app names its keys; the desktop app has the button.
                Next::TurnOn if offer.app == super::App::Terminal => a.note.push(crate::t!("disk_image.next_off_tui", "key" => key(crate::config::Action::Settings), "menu" => key(crate::config::Action::ActionMenu))),
                Next::TurnOn => {
                    a.note.push(crate::t!("disk_image.next_off"));
                    a.app_buttons.push((super::AppAction::Settings("disk_images".into()).id(), crate::t!("disk_image.open_settings")));
                }
                Next::Install(Some(line)) => {
                    a.note.push(crate::t!("disk_image.next_install", "command" => line));
                    a.app_buttons.push((super::AppAction::Copy(line).id(), crate::t!("common.copy")));
                }
                Next::Install(None) => a.note.push(crate::t!("disk_image.next_install_get")),
                Next::Open => a.note.push(crate::t!("disk_image.next_open", "key" => open)),
            }
            if a.fields.is_empty() {
                a.note.push(crate::t!("disk_image.unknown"));
            }
        }
        if what == What::Archive && (archive::is_image(&a.path) || a.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mbox"))) {
            // Read-only folders: what Enter does with them.
            a.note.push(crate::t!("disk_image.next_open", "key" => open));
        }
        if let Some(tree) = &a.tree {
            let n = tree.listing.len();
            let cut = what == What::Disk && crate::disk_image::was_cut(&a.path);
            a.status = crate::tn!(if cut { "preview.archive_more" } else { "preview.archive" }, n, "n" => n);
        }
        let k = offer.choose(&[Kind::Blocks]).ok_or_else(|| Error::Failed(crate::t!("preview.desktop_only")))?;
        Ok((a, k))
    }

    fn open_text(files: Files, kind: &str) -> Result<Self, Error> {
        Archive::open(files, kind, &Offer::terminal("", 80, 24), None).map(|(a, _)| a)
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        match event {
            Event::Pick(TREE, Target::Node(n)) => {
                let Some(tree) = &self.tree else { return Ok(Next::Same) };
                let Some(node) = tree.nodes.get(n as usize) else { return Ok(Next::Same) };
                if node.dir {
                    // A folder: the tree alone again.
                    self.stop_pick();
                    return Ok(if self.entry.take().is_some() { Next::View } else { Next::Same });
                }
                self.pick(n as u32);
                Ok(Next::View)
            }
            Event::Tick => Ok(if self.picked() { Next::View } else { Next::Same }),
            Event::Sort(TREE, column, descending) if column < 2 => {
                self.sort = Some((column, descending));
                self.revision = self.revision.wrapping_add(1);
                self.open_first();
                Ok(Next::View)
            }
            Event::Press(LIST, _) if self.waits => {
                self.waits = false;
                self.list();
                self.revision = self.revision.wrapping_add(1);
                Ok(Next::View)
            }
            Event::Press(UNLOCK, Some(password)) if self.locked && !password.is_empty() => {
                archive::remember(&self.path, password);
                self.entry = None;
                // A pick under way read the locked archive: its answer is not shown.
                self.stop_pick();
                self.list();
                self.revision = self.revision.wrapping_add(1);
                Ok(Next::View)
            }
            _ => Ok(Next::Same),
        }
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.texts.title.as_str().into();
        out.head.status = self.status.as_str().into();
        out.head.busy = self.picking.is_some();
        if self.tree.is_some() {
            out.opens.extend_from_slice(&self.opens);
            out.head.reveal = self.reveal;
        }
        // The parts stacked on the left, top to bottom, with their weights.
        let mut parts: Vec<(u32, u32)> = vec![];
        if !self.fields.is_empty() {
            parts.push((FIELDS, 3));
        }
        if !self.note.is_empty() {
            parts.push((NOTE, 1));
        }
        if self.locked || self.waits || !self.app_buttons.is_empty() {
            parts.push((BUTTONS, 1));
        }
        if self.tree.is_some() {
            parts.push((TREE, 10));
        }
        let beside = self.entry.is_some();
        // Block indices: the containers first, then the parts in order, then the entry.
        let stacked = parts.len() > 1;
        let first = u32::from(beside) + u32::from(stacked);
        if beside {
            let start = out.children.len() as u32;
            out.children.extend([1, first + parts.len() as u32]);
            let s = out.shares.len() as u32;
            out.shares.extend([50, 50]);
            out.block(BESIDE, 0, Block::Split { across: true, children: start..start + 2, shares: s..s + 2 });
        }
        if stacked {
            let start = out.children.len() as u32;
            out.children.extend((0..parts.len() as u32).map(|i| first + i));
            let s = out.shares.len() as u32;
            out.shares.extend(shares(&parts.iter().map(|p| p.1).collect::<Vec<_>>()));
            out.block(STACK, 0, Block::Split { across: false, children: start..out.children.len() as u32, shares: s..out.shares.len() as u32 });
        }
        if parts.is_empty() {
            // Nothing to show but a disk image's name: an empty note.
            let line = out.line([]);
            out.block(NOTE, 0, Block::Note { lines: line..line + 1 });
        }
        for (id, _) in &parts {
            match *id {
                FIELDS => {
                    let start = out.pairs.len() as u32;
                    out.pairs.extend(self.fields.iter().map(|(k, v)| (k.as_str().into(), v.as_str().into())));
                    out.block(FIELDS, 0, Block::Fields { pairs: start..out.pairs.len() as u32, roles: 0..0 });
                }
                NOTE => {
                    let start = out.lines.len() as u32;
                    for l in &self.note {
                        out.line([Span { text: l.as_str().into(), ..Span::default() }]);
                    }
                    out.block(NOTE, 0, Block::Note { lines: start..out.lines.len() as u32 });
                }
                BUTTONS => {
                    let start = out.buttons.len() as u32;
                    if self.waits {
                        out.buttons.push(Button { id: LIST.into(), label: self.texts.list.as_str().into(), key: "".into(), enabled: true, prompt: "".into(), ..Default::default() });
                    } else if self.locked {
                        out.buttons.push(Button {
                            id: UNLOCK.into(),
                            label: self.texts.unlock.as_str().into(),
                            key: "".into(),
                            enabled: true,
                            prompt: self.texts.unlock_prompt.as_str().into(),
                            ..Default::default()
                        });
                    }
                    for (id, label) in &self.app_buttons {
                        out.buttons.push(Button { id: id.as_str().into(), label: label.as_str().into(), key: "".into(), enabled: true, prompt: "".into(), ..Default::default() });
                    }
                    out.block(BUTTONS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 });
                }
                _ => {
                    let tree = self.tree.as_ref().expect("a tree");
                    let columns = out.texts(self.texts.columns.iter().map(String::as_str));
                    out.block(TREE, self.revision, Block::Tree { columns, roots: Count::Exact(tree.roots.len() as u64), sorted: self.sort });
                }
            }
        }
        if let Some(e) = &self.entry {
            match &e.note {
                Some(note) => {
                    let line = out.line([Span { text: note.as_str().into(), ..Span::default() }]);
                    out.block(ENTRY_NOTE, self.entry_revision, Block::Note { lines: line..line + 1 });
                }
                None => {
                    let language = out.text("");
                    out.block(ENTRY, self.entry_revision, Block::Text { lines: Count::Exact(e.lines.len() as u64), language, wrap: false, header: None });
                }
            }
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        self.rows.clear();
        self.lines = 0..0;
        self.fetched = Some(block);
        match (block, want) {
            (TREE, Want::Children(parent, range)) => {
                if revision != self.revision {
                    return Err(Error::Stale);
                }
                let sort = self.sort;
                let Some(tree) = &mut self.tree else { return Err(Error::Stale) };
                let parent = match parent {
                    Some(p) if (p as usize) < tree.nodes.len() => Some(p as u32),
                    Some(_) => return Ok(()),
                    None => None,
                };
                let list = tree.children(parent, sort);
                let end = range.end.min(list.len() as u64).min(range.start.saturating_add(MAX_NODES));
                let picked: Vec<u32> = list.get(range.start as usize..end.max(range.start) as usize).unwrap_or_default().to_vec();
                for n in picked {
                    let node = &tree.nodes[n as usize];
                    let date = if node.modified > 0 { crate::i18n::date(node.modified) } else { String::new() };
                    self.rows.push(Row { node: n, size: crate::settings::human(node.size), date });
                }
                self.files.work().made(self.rows.len() as u64);
                Ok(())
            }
            (ENTRY, Want::Lines(range)) => {
                if revision != self.entry_revision {
                    return Err(Error::Stale);
                }
                let n = self.entry.as_ref().map_or(0, |e| e.lines.len());
                let end = (range.end.min(range.start.saturating_add(MAX_LINES)) as usize).min(n);
                self.lines = (range.start as usize).min(end)..end;
                Ok(())
            }
            _ => Err(Error::Failed("nothing to fetch".into())),
        }
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        if let Some(tree) = &self.tree
            && self.fetched == Some(TREE)
        {
            out.got = super::Got::Nodes;
            for r in &self.rows {
                let label = {
                    let start = out.spans.len() as u32;
                    out.spans.push(Span { text: tree.label(r.node).into(), ..Span::default() });
                    start..start + 1
                };
                let cells = out.texts([r.size.as_str(), r.date.as_str()]);
                out.nodes.push(super::Node { id: u64::from(r.node), label, cells, children: Count::Exact(tree.count(r.node)) });
            }
            return;
        }
        if let Some(e) = &self.entry
            && self.fetched == Some(ENTRY)
        {
            out.got = super::Got::Lines;
            for l in &e.lines[self.lines.clone()] {
                out.line([Span { text: l.as_str().into(), ..Span::default() }]);
            }
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        // Search reads archives with its own readers (`archive::search_read`).
        Ok(None)
    }
}

/// A page as the apps decode it, and its size in pixels.
type Shown = (Vec<u8>, u32, u32);

/// A page that wants the comic's password (said in the user's language when shown).
const LOCKED_PAGE: &str = "locked";

/// A comic: its pictures, a page each.
#[derive(Debug)]
pub struct Comic {
    files: Files,
    path: PathBuf,
    title: String,
    pages: Vec<String>,
    current: u64,
    /// Why there is no page to show.
    note: Option<String>,
    /// The status line: what Enter does with it.
    status: String,
    /// A locked page's line, the password button's label and its prompt.
    texts: (String, String, String),
    /// The page read last: its number, bytes (a picture the apps decode), and size in pixels;
    /// or why it cannot be shown.
    page: Option<(u64, Result<Shown, String>)>,
    /// The last fetch was for the page's tile, not its view.
    tile: bool,
    /// The pager's and pages' revision: new when the password is given, so neither app shows
    /// the locked page it kept (#1447).
    revision: u32,
    /// The comic held for as long as the session lives (a copy out of an archive).
    _hold: archive::CopyHold,
}

impl Comic {
    /// Whether this session shows `kind` for `path`: a comic on the disk, its module on.
    pub fn reads(path: &Path, kind: &str) -> bool {
        kind == "comic" && crate::modules::off_for(kind).is_none() && path.is_file() && !crate::cloud::unasked(path)
    }

    /// Page `n` read out of the comic, unless it is the one read last.
    fn load(&mut self, n: u64) {
        if self.page.as_ref().is_some_and(|(at, _)| *at == n) {
            return;
        }
        let Some(name) = self.pages.get(n as usize) else { return };
        let inner = name.split('/').fold(self.path.clone(), |p, part| p.join(part));
        let got = match archive::head_in(&inner, PAGE_MAX, self.files.work()) {
            Ok((_, true)) => Err(archive::too_large(name).to_string()),
            Ok((bytes, false)) => picture(&inner, bytes),
            Err(e) if e.to_string().contains(archive::LOCKED) => Err(LOCKED_PAGE.into()),
            Err(e) => Err(e.to_string()),
        };
        self.page = Some((n, got));
    }
}

/// A page's bytes as the apps decode them (PNG, JPEG, GIF, WebP as they are; another kind made
/// a PNG here), with its size.
fn picture(inner: &Path, bytes: Vec<u8>) -> Result<Shown, String> {
    // The contract's most for a tile: 16,384 pixels a side, 64 megapixels.
    let fits = |w: u32, h: u32| w <= 16_384 && h <= 16_384 && u64::from(w) * u64::from(h) <= 64 << 20;
    let r = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    if let Some(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif | image::ImageFormat::WebP) = r.format() {
        let (w, h) = r.into_dimensions().map_err(|e| e.to_string())?;
        if !fits(w, h) {
            return Err(crate::t!("pictures.too_large", "width" => w, "height" => h));
        }
        if bytes.len() <= TILE_MAX {
            return Ok((bytes, w, h));
        }
        // Larger than a tile may be: made smaller, as a PNG.
        let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
        let small = img.thumbnail(PAGE_SIDE, PAGE_SIDE);
        let mut png = vec![];
        small.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        return Ok((png, small.width(), small.height()));
    }
    // Decoded from the bytes read out above: not unpacked a second time (which asked for no
    // password), and made no larger than a page is shown before it is encoded.
    let p = crate::pictures::decode_mem(inner, &bytes, 0)?;
    drop(bytes);
    let (w, h) = p.image.dimensions();
    if !fits(w, h) {
        return Err(crate::t!("pictures.too_large", "width" => w, "height" => h));
    }
    let img = image::DynamicImage::ImageRgba8(p.image);
    let img = if w > PAGE_SIDE || h > PAGE_SIDE { img.thumbnail(PAGE_SIDE, PAGE_SIDE) } else { img };
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok((png, img.width(), img.height()))
}

impl Preview for Comic {
    fn open(files: Files, _: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let path = path_of(&files)?;
        let (pages, note) = match archive::listed(&path, files.work()) {
            Ok(l) => {
                let pages = l.pages();
                let note = pages.is_empty().then(|| crate::t!("preview.comic_empty"));
                (pages, note)
            }
            Err(e) => (vec![], Some(e.to_string())),
        };
        let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let k = offer.choose(&[Kind::Blocks]).ok_or_else(|| Error::Failed(crate::t!("preview.desktop_only")))?;
        let status = crate::t!("preview.comic_open", "key" => keys(offer)(crate::config::Action::Open));
        let texts = (crate::t!("archive.preview_locked"), crate::t!("archive.preview_unlock"), crate::t!("archive.locked_label"));
        let hold = archive::hold_copy(&path);
        Ok((Comic { files, path, title, pages, current: 0, note, status, texts, page: None, tile: false, revision: 0, _hold: hold }, k))
    }

    fn open_text(files: Files, kind: &str) -> Result<Self, Error> {
        Comic::open(files, kind, &Offer::terminal("", 80, 24), None).map(|(c, _)| c)
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        let last = (self.pages.len() as u64).saturating_sub(1);
        let to = match event {
            Event::Step(PAGER, Step::By(n)) => self.current.saturating_add_signed(n).min(last),
            Event::Step(PAGER, Step::First) => 0,
            Event::Step(PAGER, Step::Last) => last,
            Event::Pick(PAGER, Target::Item(n)) => n.min(last),
            Event::Press(UNLOCK, Some(password)) if !password.is_empty() => {
                archive::remember(&self.path, password);
                self.page = None;
                self.revision = self.revision.wrapping_add(1);
                return Ok(Next::View);
            }
            _ => return Ok(Next::Same),
        };
        if to == self.current {
            return Ok(Next::Same);
        }
        self.current = to;
        Ok(Next::View)
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.title.as_str().into();
        out.head.status = self.status.as_str().into();
        match &self.note {
            Some(note) => {
                let line = out.line([Span { text: note.as_str().into(), ..Span::default() }]);
                out.block(NOTE, 0, Block::Note { lines: line..line + 1 });
            }
            None => _ = out.block(PAGER, self.revision, Block::Pager { pages: Count::Exact(self.pages.len() as u64), current: self.current }),
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        if revision != self.revision {
            return Err(Error::Stale);
        }
        match (block, want) {
            (PAGER, Want::Page(n)) if (n as usize) < self.pages.len() => {
                self.tile = false;
                self.load(n);
                Ok(())
            }
            (b, Want::Tile(0, 0, 0)) if b >= PAGE && ((b - PAGE) as usize) < self.pages.len() => {
                self.tile = true;
                self.load(u64::from(b - PAGE));
                Ok(())
            }
            _ => Err(Error::Failed("nothing to fetch".into())),
        }
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        let Some((n, got)) = &self.page else { return };
        // A page's picture block is its own, by its number; a tile is fetched for it.
        match got {
            // The tile: the page's picture as read (or made a PNG).
            Ok((bytes, ..)) if self.tile => out.got = super::Got::Tile(bytes),
            Ok((_, w, h)) => {
                out.got = super::Got::Page;
                let alt = out.text(self.pages[*n as usize].as_str());
                out.block(PAGE + *n as u32, self.revision, Block::Picture { width: *w, height: *h, source: super::PictureSource::Tiles(None), alt, regions: 0..0 });
            }
            Err(_) if self.tile => {}
            // Locked: what it says, and the password button, stacked.
            Err(why) if why == LOCKED_PAGE => {
                out.got = super::Got::Page;
                let start = out.children.len() as u32;
                out.children.extend([1, 2]);
                let s = out.shares.len() as u32;
                out.shares.extend([50, 50]);
                out.block(PAGE + *n as u32, self.revision, Block::Split { across: false, children: start..start + 2, shares: s..s + 2 });
                let line = out.line([Span { text: self.texts.0.as_str().into(), ..Span::default() }]);
                out.block(NOTE, 0, Block::Note { lines: line..line + 1 });
                let b = out.buttons.len() as u32;
                out.buttons.push(Button { id: UNLOCK.into(), label: self.texts.1.as_str().into(), key: "".into(), enabled: true, prompt: self.texts.2.as_str().into(), ..Default::default() });
                out.block(BUTTONS, 0, Block::Buttons { buttons: b..b + 1 });
            }
            Err(why) => {
                out.got = super::Got::Page;
                let line = out.line([Span { text: why.as_str().into(), ..Span::default() }]);
                out.block(PAGE + *n as u32, self.revision, Block::Note { lines: line..line + 1 });
            }
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Got, Host, Placed};
    use std::time::Instant;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-preview-archive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An old-format page is decoded from the bytes read out of the comic, never unpacked again
    /// (the comic named here is not there to be unpacked), and made no larger than a page is
    /// shown before it is encoded (#1821).
    #[cfg(feature = "old_formats")]
    #[test]
    fn an_old_format_page_is_decoded_from_its_bytes_and_made_page_sized() {
        let (w, h) = (PAGE_SIDE + 904, 3);
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        ppm.extend(std::iter::repeat_n(200u8, (w * h * 3) as usize));
        let inner = Path::new("/nowhere/coxswain-no-comic.cbz/p1.ppm");
        let (png, pw, ph) = picture(inner, ppm).unwrap();
        assert_eq!((pw, ph), (PAGE_SIDE, 2));
        assert_eq!(image::load_from_memory(&png).unwrap().width(), PAGE_SIDE);
    }

    /// Picks `node` and waits, ticking as the app does, until its first bytes are there.
    fn pick(a: &mut Archive, node: u64) {
        assert_eq!(a.event(Event::Pick(TREE, Target::Node(node))).unwrap(), Next::View);
        // Unpacked on its thread: the view busy, *Reading…* beside the tree, until a tick.
        let mut v = Arena::default();
        a.view(&mut v);
        assert!(v.head.busy && a.entry.as_ref().unwrap().note == Some(crate::t!("preview.reading")));
        let limit = Instant::now() + crate::test_limit(std::time::Duration::from_secs(30));
        while a.picking.is_some() {
            assert!(Instant::now() < limit, "the pick is not done");
            std::thread::sleep(std::time::Duration::from_millis(5));
            a.event(Event::Tick).unwrap();
        }
    }

    /// The names and child counts of `parent`'s children `range`.
    fn children(a: &mut Archive, parent: Option<u64>, range: Range<u64>) -> Vec<(String, u64, String)> {
        a.fetch(TREE, a.revision, Want::Children(parent, range)).unwrap();
        let mut out = Arena::default();
        a.chunk(&mut out);
        assert_eq!(out.got, Got::Nodes);
        out.nodes
            .iter()
            .map(|n| (out.str(&out.spans[n.label.start as usize].text).to_string(), n.id, out.str(&out.texts[n.cells.start as usize]).to_string()))
            .collect()
    }

    /// A chain of single folders opens no deeper than `OPEN_DEPTH`, however few rows it shows.
    #[test]
    fn a_deep_archive_opens_its_first_levels_only() {
        let d = folder("deep-opens");
        let top = d.join("top");
        let mut leaf = top.clone();
        for i in 0..OPEN_DEPTH + 4 {
            leaf = leaf.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&leaf).unwrap();
        std::fs::write(leaf.join("end.txt"), "x").unwrap();
        let file = d.join("a.zip");
        archive::create(&file, std::slice::from_ref(&top)).unwrap();
        let (a, _) = Archive::open(Files::path(&file), "archive", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        let mut v = Arena::default();
        a.view(&mut v);
        assert_eq!(v.opens.len(), OPEN_DEPTH, "opened {} levels", v.opens.len());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_archive_is_a_tree_by_range_sorted_and_counted() {
        let d = folder("tree");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("docs/deep")).unwrap();
        for i in 0..30 {
            std::fs::write(src.join(format!("docs/f{i:02}.txt")), "x".repeat(i)).unwrap();
        }
        std::fs::write(src.join("docs/deep/note.txt"), "a note\nsecond line").unwrap();
        std::fs::write(src.join("bin.dat"), [0u8, 1, 2, 255, 65]).unwrap();
        for ending in ["zip", "7z", "tar.zst"] {
            let file = d.join(format!("a.{ending}"));
            archive::create(&file, std::slice::from_ref(&src)).unwrap();
            let files = Files::path(&file);
            let (mut a, _) = Archive::open(files.clone(), "archive", &Offer::terminal("en-GB", 80, 24), None).unwrap();
            let decoded = files.work().items();
            assert!(decoded >= 33, "{ending}: entries decoded counted: {decoded}");
            assert!(files.work().bytes() > 0, "{ending}: the listing's bytes counted");
            let mut v = Arena::default();
            a.view(&mut v);
            assert!(matches!(v.blocks[0].block, Block::Tree { roots: Count::Exact(1), .. }), "{ending}: one folder at the top");
            let opens: Vec<_> = v.opens.iter().map(|o| (o.parent, o.index, o.node, o.children)).collect();
            let reveal = v.head.reveal;
            let top = children(&mut a, None, 0..10);
            assert_eq!(top.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["src"], "{ending}");
            let inside = children(&mut a, Some(top[0].1), 0..10);
            // Folders first, then by name.
            assert_eq!(inside.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["docs", "bin.dat"], "{ending}");
            let docs = inside[0].1;
            // Small enough to show whole: every folder opens, from the top, at its place (#1573).
            let deep_at = children(&mut a, Some(docs), 0..1)[0].1;
            assert_eq!(opens, [(None, 0, top[0].1, 2), (Some(top[0].1), 0, docs, 31), (Some(docs), 0, deep_at, 1)], "{ending}");
            // A range of a folder: rows 10 to 15 of 31, and the count of rows given.
            let before = files.work().items();
            let rows = children(&mut a, Some(docs), 10..15);
            assert_eq!(rows.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["f09.txt", "f10.txt", "f11.txt", "f12.txt", "f13.txt"], "{ending}");
            assert_eq!(files.work().items() - before, 5, "{ending}: five rows made");
            // Sorted by size, the largest first: a new revision, the old one stale.
            let old = a.revision;
            assert_eq!(a.event(Event::Sort(TREE, 0, true)).unwrap(), Next::View);
            assert!(matches!(a.fetch(TREE, old, Want::Children(Some(docs), 0..1)), Err(Error::Stale)));
            let mut v = Arena::default();
            a.view(&mut v);
            assert_ne!(v.head.reveal, reveal, "{ending}: sorted, the folders open again");
            assert_eq!(v.opens.len(), 3, "{ending}");
            let big = children(&mut a, Some(docs), 0..2);
            assert_eq!(big.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["deep", "f29.txt"], "{ending}");
            // A text file picked: its lines beside the tree.
            let deep = children(&mut a, Some(docs), 0..1)[0].1;
            let note = children(&mut a, Some(deep), 0..1)[0].1;
            pick(&mut a, note);
            let mut v = Arena::default();
            a.view(&mut v);
            assert!(matches!(v.blocks[0].block, Block::Split { across: true, .. }));
            assert!(v.blocks.iter().any(|b| matches!(b.block, Block::Text { lines: Count::Exact(2), .. })), "{ending}");
            a.fetch(ENTRY, a.entry_revision, Want::Lines(0..10)).unwrap();
            let mut c = Arena::default();
            a.chunk(&mut c);
            assert_eq!(c.str(&c.spans[c.lines[1].start as usize].text), "second line");
            // A binary file: hex.
            let bin = children(&mut a, Some(top[0].1), 1..2)[0].1;
            pick(&mut a, bin);
            assert!(a.entry.as_ref().unwrap().lines[0].starts_with("00000000  00 01 02 ff 41"), "{:?}", a.entry);
            // Through the host: the file picked is searched like any text.
            let mut h = Host::<crate::preview::Session>::open(Files::path(&file), "archive", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
            let Some(crate::preview::Session::Archive(inside)) = h.session_mut() else { panic!() };
            pick(inside, note);
            assert!(!crate::preview::host::searched(&mut h).is_empty());
            // A folder picked: the tree alone again.
            assert_eq!(a.event(Event::Pick(TREE, Target::Node(docs))).unwrap(), Next::View);
            assert!(a.entry.is_none());
            // Through the host, as the apps open it: the archive's own arm.
            let host = Host::<crate::preview::Session>::open(Files::path(&file), "archive", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
            assert!(matches!(host.session(), Some(crate::preview::Session::Archive(_))));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_name_given_twice_and_folders_only_named_are_shown_once() {
        let d = folder("twice");
        let file = d.join("t.tar");
        let mut b = tar::Builder::new(std::fs::File::create(&file).unwrap());
        for (name, body) in [("a/b/c.txt", &b"one"[..]), ("a/b/c.txt", &b"three"[..]), ("top.txt", &b"t"[..])] {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            b.append_data(&mut h, name, body).unwrap();
        }
        b.finish().unwrap();
        drop(b);
        let (mut a, _) = Archive::open(Files::path(&file), "archive", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        let top = children(&mut a, None, 0..10);
        assert_eq!(top.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["a", "top.txt"]);
        let b = children(&mut a, Some(top[0].1), 0..10);
        let c = children(&mut a, Some(b[0].1), 0..10);
        assert_eq!(c.len(), 1, "once");
        assert_eq!(c[0].2, crate::settings::human(5), "the later one's size");
        // Asking past the end, or for a node there is none of, gives nothing.
        assert!(children(&mut a, Some(c[0].1), 0..10).is_empty());
        assert!(children(&mut a, Some(9999), 0..10).is_empty());
        assert!(children(&mut a, None, 50..60).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_comic_is_a_pager_of_its_pictures() {
        let d = folder("comic");
        let src = d.join("pages");
        std::fs::create_dir_all(&src).unwrap();
        for (n, (w, h)) in [("10.png", (3, 2)), ("2.png", (5, 4)), ("notes.txt", (0, 0))] {
            if n.ends_with(".png") {
                image::RgbaImage::new(w, h).save(src.join(n)).unwrap();
            } else {
                std::fs::write(src.join(n), "no page").unwrap();
            }
        }
        let zip = d.join("c.zip");
        archive::create(&zip, &[src.join("10.png"), src.join("2.png"), src.join("notes.txt")]).unwrap();
        let cbz = d.join("c.cbz");
        std::fs::rename(&zip, &cbz).unwrap();
        let files = Files::path(&cbz);
        let (mut c, _) = Comic::open(files.clone(), "comic", &Offer::desktop("en-GB", 800, 600), None).unwrap();
        // 2 before 10; the text is no page.
        assert_eq!(c.pages, ["2.png", "10.png"]);
        let mut v = Arena::default();
        c.view(&mut v);
        assert_eq!(v.blocks[0].block, Block::Pager { pages: Count::Exact(2), current: 0 });
        let page = |c: &mut Comic, n: u64| {
            c.fetch(PAGER, 0, Want::Page(n)).unwrap();
            let mut a = Arena::default();
            c.chunk(&mut a);
            assert_eq!(a.got, Got::Page);
            let (id, w, h) = match a.blocks[0] {
                Placed { id, block: Block::Picture { width, height, .. }, .. } => (id, width, height),
                ref other => panic!("{other:?}"),
            };
            c.fetch(id, 0, Want::Tile(0, 0, 0)).unwrap();
            let mut t = Arena::default();
            c.chunk(&mut t);
            let Got::Tile(bytes) = t.got else { panic!("a tile") };
            assert_eq!(image::load_from_memory(bytes).unwrap().width(), w);
            (w, h)
        };
        let unpacked = files.work().items();
        assert_eq!(page(&mut c, 0), (5, 4));
        assert_eq!(files.work().items() - unpacked, 1, "read once for its view and its tile");
        assert_eq!(c.event(Event::Step(PAGER, Step::Last)).unwrap(), Next::View);
        assert_eq!(c.event(Event::Step(PAGER, Step::By(5))).unwrap(), Next::Same, "past the end: the last");
        assert_eq!(page(&mut c, 1), (3, 2));
        assert_eq!(c.event(Event::Step(PAGER, Step::By(-1))).unwrap(), Next::View);
        assert_eq!(c.current, 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_locked_file_picked_keeps_the_tree_beside_its_note_and_the_password_button() {
        let d = folder("locked");
        let src = d.join("secret.txt");
        std::fs::write(&src, "very secret").unwrap();
        let zip = d.join("l.zip");
        archive::create_locked(&zip, &[src], Some("pw"), false).unwrap();
        archive::forget(&zip);
        let (mut a, _) = Archive::open(Files::path(&zip), "archive", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        let top = children(&mut a, None, 0..10);
        pick(&mut a, top[0].1);
        let mut v = Arena::default();
        a.view(&mut v);
        // Beside: on the left the stack of the button and the tree, on the right the note.
        let Block::Split { across: true, children: beside, .. } = &v.blocks[0].block else { panic!("{:?}", v.blocks[0]) };
        let kids: Vec<u32> = v.children[beside.start as usize..beside.end as usize].to_vec();
        let Block::Split { across: false, children: stack, .. } = &v.blocks[kids[0] as usize].block else { panic!("{:?}", v.blocks[kids[0] as usize]) };
        let stacked: Vec<u32> = v.children[stack.start as usize..stack.end as usize].iter().map(|&i| v.blocks[i as usize].id).collect();
        assert_eq!(stacked, [BUTTONS, TREE]);
        assert_eq!(v.blocks[kids[1] as usize].id, ENTRY_NOTE);
        // The password opens it.
        assert_eq!(a.event(Event::Press(UNLOCK, Some("pw"))).unwrap(), Next::View);
        let top = children(&mut a, None, 0..10);
        pick(&mut a, top[0].1);
        assert_eq!(a.entry.as_ref().unwrap().lines, ["very secret"]);
        archive::forget(&zip);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Quick picks: each stops the one before it, and a stopped pick unpacks no further (#1449).
    #[test]
    fn a_new_pick_stops_the_one_before() {
        let d = folder("picks");
        let src = d.join("src");
        std::fs::create_dir_all(&src).unwrap();
        // Before the last file, a large one: a pick of the last unpacks it all first.
        std::fs::write(src.join("a.bin"), vec![7u8; 8 << 20]).unwrap();
        std::fs::write(src.join("z.txt"), "last").unwrap();
        let tar = d.join("t.tar.zst");
        archive::create(&tar, std::slice::from_ref(&src)).unwrap();
        let (mut a, _) = Archive::open(Files::path(&tar), "archive", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        let top = children(&mut a, None, 0..10);
        let files = children(&mut a, Some(top[0].1), 0..10);
        let z = files.iter().find(|f| f.0 == "z.txt").unwrap().1;
        let firsts: Vec<Arc<AtomicBool>> = (0..10)
            .map(|_| {
                a.event(Event::Pick(TREE, Target::Node(z))).unwrap();
                a.stop.clone()
            })
            .collect();
        // Nine picks stopped, the newest one not.
        assert_eq!(firsts.iter().filter(|s| s.load(Ordering::Relaxed)).count(), 9);
        pick(&mut a, z);
        assert_eq!(a.entry.as_ref().unwrap().lines, ["last"]);
        // A stopped pick ends with Stop's error, unpacking nothing more.
        let stopped = Arc::new(AtomicBool::new(true));
        let inner = src.strip_prefix(&d).unwrap().join("z.txt");
        let e = crate::stop::during(&stopped, || archive::head_in(&tar.join(inner), ENTRY_MAX, &crate::work::Work::new())).unwrap_err();
        assert!(crate::stop::is(&e), "{e}");
        // A solid 7z: the block before the file is unpacked through Stop's looks, so a Stop ends
        // it there, not after (counted: the looks while a pick of its last file unpacks).
        let mut noise = vec![0u8; 2 << 20];
        let mut x = 1u32;
        for b in &mut noise {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        let seven = d.join("s.7z");
        let mut w = sevenz_rust2::ArchiveWriter::create(&seven).unwrap();
        let entries = [("a.bin", noise.len()), ("z.txt", 4)].map(|(n, size)| {
            let mut e = sevenz_rust2::ArchiveEntry::new_file(n);
            e.size = size as u64;
            e
        });
        let readers = vec![sevenz_rust2::SourceReader::new(std::io::Cursor::new(noise)), sevenz_rust2::SourceReader::new(std::io::Cursor::new(b"last".to_vec()))];
        w.push_archive_entries(entries.to_vec(), readers).unwrap();
        w.finish().unwrap();
        let looks = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let l = looks.clone();
        crate::stop::LOOK.with(|f| *f.borrow_mut() = Some(Box::new(move || l.set(l.get() + 1))));
        let open = Arc::new(AtomicBool::new(false));
        let got = crate::stop::during(&open, || archive::head_in(&seven.join("z.txt"), ENTRY_MAX, &crate::work::Work::new()));
        crate::stop::LOOK.with(|f| *f.borrow_mut() = None);
        assert_eq!(got.unwrap().0, b"last");
        assert!(looks.get() > 32, "the block's reads look at Stop: {} looks", looks.get());
        // A folder picked and the session's end stop the pick too.
        a.event(Event::Pick(TREE, Target::Node(z))).unwrap();
        let s = a.stop.clone();
        a.event(Event::Pick(TREE, Target::Node(top[0].1))).unwrap();
        assert!(s.load(Ordering::Relaxed));
        a.event(Event::Pick(TREE, Target::Node(z))).unwrap();
        let s = a.stop.clone();
        drop(a);
        assert!(s.load(Ordering::Relaxed));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A locked comic: after the password, its pages have a new revision, so the locked page the
    /// apps kept is not shown again (#1447).
    #[test]
    fn a_locked_comic_shows_its_pages_after_the_password() {
        let d = folder("locked-comic");
        let png = d.join("1.png");
        image::RgbaImage::new(3, 2).save(&png).unwrap();
        let zip = d.join("c.zip");
        archive::create_locked(&zip, &[png], Some("pw"), false).unwrap();
        let cbz = d.join("c.cbz");
        std::fs::rename(&zip, &cbz).unwrap();
        archive::forget(&cbz);
        let (mut c, _) = Comic::open(Files::path(&cbz), "comic", &Offer::desktop("en-GB", 800, 600), None).unwrap();
        let pager_rev = |c: &Comic| {
            let mut v = Arena::default();
            c.view(&mut v);
            v.blocks[0].revision
        };
        let page = |c: &mut Comic, rev: u32| {
            c.fetch(PAGER, rev, Want::Page(0))?;
            let mut a = Arena::default();
            c.chunk(&mut a);
            Ok::<_, Error>((a.blocks[0].revision, a.blocks.iter().any(|b| matches!(b.block, Block::Picture { .. }))))
        };
        assert_eq!(page(&mut c, 0).unwrap(), (0, false), "locked");
        assert_eq!(c.event(Event::Press(UNLOCK, Some("pw"))).unwrap(), Next::View);
        let rev = pager_rev(&c);
        assert_ne!(rev, 0, "a new revision");
        assert!(matches!(page(&mut c, 0), Err(Error::Stale)), "the old one is stale");
        assert_eq!(page(&mut c, rev).unwrap(), (rev, true), "the picture");
        archive::forget(&cbz);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_large_compressed_tar_is_listed_only_when_asked() {
        let d = folder("waits");
        let src = d.join("a.txt");
        std::fs::write(&src, "a").unwrap();
        let tgz = d.join("t.tar.gz");
        archive::create(&tgz, &[src]).unwrap();
        let size = std::fs::metadata(&tgz).unwrap().len();
        assert!(archive::unpacks_to_list(&tgz, size, 0), "not listed yet: it would be unpacked");
        assert!(!archive::unpacks_to_list(&tgz, size, size), "small enough");
        archive::listed(&tgz, &crate::work::Work::new()).unwrap();
        assert!(!archive::unpacks_to_list(&tgz, size, 0), "its list is kept now");
        let zip = d.join("z.zip");
        archive::create(&zip, &[d.join("a.txt")]).unwrap();
        assert!(!archive::unpacks_to_list(&zip, u64::MAX, 0), "a zip's directory is read, not unpacked");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn text_cut_inside_a_character_stays_text() {
        let d = folder("cut");
        let src = d.join("ae.txt");
        // 64 KiB and one byte more: the cut falls inside an æ.
        std::fs::write(&src, format!("a{}", "æ".repeat(ENTRY_MAX as usize / 2))).unwrap();
        let zip = d.join("c.zip");
        archive::create(&zip, &[src]).unwrap();
        let (mut a, _) = Archive::open(Files::path(&zip), "archive", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        let top = children(&mut a, None, 0..10);
        pick(&mut a, top[0].1);
        let lines = &a.entry.as_ref().unwrap().lines;
        assert!(lines.len() == 1 && lines[0].starts_with("aææ"), "{:?}", &lines[0][..20.min(lines[0].len())]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(feature = "disk_images")]
    #[test]
    fn a_disk_image_says_what_next_and_the_desktop_gets_the_settings_button() {
        let d = folder("disk");
        let iso = d.join("blank.iso");
        std::fs::write(&iso, vec![0u8; 4096]).unwrap();
        crate::disk_image::set_open(false);
        let (a, _) = Archive::open(Files::path(&iso), "disk_image", &Offer::desktop("en-GB", 800, 600), None).unwrap();
        assert!(a.tree.is_none(), "not opened like a folder while the option is off");
        assert!(a.note.contains(&crate::t!("disk_image.next_off")), "{:?}", a.note);
        let mut v = Arena::default();
        a.view(&mut v);
        let ids: Vec<&str> = v.buttons.iter().map(|b| v.str(&b.id)).collect();
        assert_eq!(ids, [crate::preview::AppAction::Settings("disk_images".into()).id()]);
        // The terminal app names its keys instead.
        let (t, _) = Archive::open(Files::path(&iso), "disk_image", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        assert!(t.app_buttons.is_empty() && t.note.iter().any(|l| l != &crate::t!("disk_image.next_off")), "{:?}", t.note);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn each_session_holds_its_file_until_it_closes() {
        let d = folder("held");
        let src = d.join("a.txt");
        std::fs::write(&src, "a").unwrap();
        let (one, two) = (d.join("one.zip"), d.join("two.zip"));
        archive::create(&one, std::slice::from_ref(&src)).unwrap();
        archive::create(&two, std::slice::from_ref(&src)).unwrap();
        let offer = Offer::desktop("en-GB", 800, 600);
        // Two previews open at once, of the same file and of another: each holds its own.
        let (a, _) = Archive::open(Files::path(&one), "archive", &offer, None).unwrap();
        let (b, _) = Archive::open(Files::path(&one), "archive", &offer, None).unwrap();
        let (c, _) = Archive::open(Files::path(&two), "archive", &offer, None).unwrap();
        assert!(archive::is_held(&one) && archive::is_held(&two));
        drop(a);
        assert!(archive::is_held(&one), "the other preview of it still holds it");
        drop(b);
        assert!(!archive::is_held(&one) && archive::is_held(&two), "closed: let go");
        drop(c);
        assert!(!archive::is_held(&two));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn hex_rows_show_offset_bytes_and_characters() {
        assert_eq!(shown(b"two\nlines"), ["two", "lines"]);
        let h = shown(&[[0x41; 16].as_slice(), &[0]].concat());
        assert_eq!(h.len(), 2);
        assert!(h[0].ends_with(&format!("  {}", "A".repeat(16))) && h[1].starts_with("00000010  00") && h[1].ends_with("  ."), "{h:?}");
        assert_eq!(shares(&[3, 1, 10]).iter().map(|&s| u32::from(s)).sum::<u32>(), 100);
    }
}
