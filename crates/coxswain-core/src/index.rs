//! Everything-style file name index.
//!
//! Every name lives in one `\0`-separated byte buffer (plus a lowercased twin), and each
//! node is 12 bytes: parent id, name offset, name length, flags. A query is one SIMD
//! `memmem` pass over the buffer, split across all cores; paths are rebuilt only for hits.

use memchr::memmem::Finder;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::config::SearchConfig;

const NONE: u32 = u32::MAX;
const DIR: u8 = 1;
const GONE: u8 = 2;
/// An archive whose entries are its children.
const ARC: u8 = 4;
const MAGIC: &[u8; 8] = b"COXSWIX1";

#[derive(Clone, Copy, Debug)]
struct Node {
    parent: u32,
    off: u32,
    len: u16,
    flags: u8,
}

#[derive(Default)]
pub struct Index {
    roots: Vec<PathBuf>,
    exclude: Vec<String>,
    names: Vec<u8>,
    lower: Vec<u8>,
    nodes: Vec<Node>,
    /// Chained path hash -> node id, directories only. Used to apply change events.
    dirs: HashMap<u64, u32>,
    root_ids: Vec<u32>,
    gone: usize,
    /// Look inside the archives in the folders whose text is read (`store::roots`, less the
    /// folders `store::left_out` and caches), or everywhere: these settings, and those
    /// folders. `None`: never.
    archives: Option<(SearchConfig, Vec<PathBuf>)>,
    /// Each archive looked into: its size and modified time (nanoseconds) then.
    stamps: HashMap<u32, Stamp>,
    /// When the build began (seconds since 1970) and how long it took (milliseconds).
    built: Option<(u64, u64)>,
    /// The home folder's node, found again whenever the folders change: search ranks what is
    /// below it first.
    home: Option<u32>,
}

type Stamp = (u64, u64);

/// Whether the node can have children: a folder, or an archive looked into.
fn holds(flags: u8) -> bool {
    flags & (DIR | ARC) != 0
}

fn stamp_of(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    Some((
        m.len(),
        m.modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos() as u64,
    ))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    /// A search in the files' text: the passage that matched, its words between
    /// `store::MARK`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// Found by meaning, not by its words: how close (1 the same). The snippet is then the
    /// start of the passage that was close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similar: Option<f32>,
    /// A game in a game database (`chess::games::find`): its index there, from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<u32>,
    /// On a disk that is not plugged in: found from what the search store kept of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<crate::store::Away>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Results {
    pub hits: Vec<Hit>,
    /// All matches, including those past `max`.
    pub total: usize,
    pub micros: u64,
}

fn chain(h: u64, name: &[u8]) -> u64 {
    // FNV-1a seeded with the parent's hash; collisions are checked on lookup.
    let mut x = h ^ 0xcbf2_9ce4_8422_2325;
    for &b in name {
        x = (x ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    x.rotate_left(5) ^ name.len() as u64
}

fn lowercase(name: &str) -> Vec<u8> {
    // Offsets are shared with `names`, so only keep folds that preserve byte length.
    let l = name.to_lowercase();
    if l.len() == name.len() {
        l.into_bytes()
    } else {
        name.to_ascii_lowercase().into_bytes()
    }
}

/// A directory scanned on disk, not yet placed in the index.
struct Scanned {
    name: String,
    is_dir: bool,
    children: Vec<Scanned>,
    /// An archive looked into, as it was then: its children are its entries, and they take
    /// the place of what the index had of it.
    stamp: Option<Box<Stamp>>,
}

/// Entries of an archive (`a/b/c.txt`) as a tree, with the folders only named in their paths.
fn tree(entries: Vec<crate::archive::ArchiveEntry>) -> Vec<Scanned> {
    // Flat first, each name once in its folder: (folder, name, is a folder).
    let mut flat: Vec<(usize, String, bool)> = vec![(0, String::new(), true)];
    let mut at: HashMap<(usize, String), usize> = HashMap::new();
    for e in entries {
        let mut parent = 0;
        let mut parts = e.name.split('/').peekable();
        while let Some(part) = parts.next() {
            let dir = e.is_dir || parts.peek().is_some();
            let id = *at.entry((parent, part.to_string())).or_insert_with(|| {
                flat.push((parent, part.to_string(), dir));
                flat.len() - 1
            });
            flat[id].2 |= dir;
            parent = id;
        }
    }
    let mut kids: Vec<Vec<usize>> = vec![vec![]; flat.len()];
    for (i, f) in flat.iter().enumerate().skip(1) {
        kids[f.0].push(i);
    }
    fn nest(i: usize, flat: &mut [(usize, String, bool)], kids: &[Vec<usize>]) -> Scanned {
        let children = kids[i].iter().map(|&k| nest(k, flat, kids)).collect();
        Scanned {
            name: std::mem::take(&mut flat[i].1),
            is_dir: flat[i].2,
            children,
            stamp: None,
        }
    }
    kids[0].iter().map(|&k| nest(k, &mut flat, &kids)).collect()
}

/// What `Index::look` read from the disk for `Index::apply`: each dirty directory's node, its
/// hash, whether it still is one, and what it holds now; and the children the index knows.
#[derive(Default)]
pub struct Looked {
    targets: Vec<(u32, u64, bool, Vec<Scanned>)>,
    known: HashMap<u32, HashMap<Vec<u8>, u32>>,
    /// Folders that were not in the index before: the watcher has yet to watch them.
    new_dirs: Vec<PathBuf>,
}

impl Index {
    pub fn default_roots() -> Vec<PathBuf> {
        // Tests index their own home, not the whole machine.
        if cfg!(any(test, feature = "test-home")) {
            crate::dirs::home_dir().into_iter().collect()
        } else if cfg!(windows) {
            (b'A'..=b'Z')
                .map(|d| PathBuf::from(format!("{}:\\", d as char)))
                .filter(|p| p.exists())
                .collect()
        } else {
            vec![PathBuf::from("/")]
        }
    }

    pub fn cache_path() -> Option<PathBuf> {
        Some(crate::helper::folder()?.join("index.bin"))
    }

    pub fn len(&self) -> usize {
        self.nodes.len() - self.gone
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn excluded(&self, path: &Path, name: &str) -> bool {
        excluded(&self.exclude, path, name)
    }

    /// Walk `roots` in parallel and index every name, with `archives` the entries of the
    /// archives in the folders whose text it reads too: those `before` knew as they are now are
    /// taken from it, the rest are read.
    pub fn build(
        roots: &[PathBuf],
        exclude: &[String],
        archives: Option<&SearchConfig>,
        before: Option<&Index>,
    ) -> Index {
        let archives = archives.map(|cfg| (cfg.clone(), crate::store::roots(cfg)));
        let (began, start) = (std::time::SystemTime::now(), Instant::now());
        let mut ix = Index {
            roots: roots.to_vec(),
            exclude: exclude.to_vec(),
            archives,
            ..Default::default()
        };
        for root in roots {
            // Its hits would be paths in the folder a root that is no text looks like.
            let children = if root.to_str().is_some() { ix.scan(root, before, ix.looks_in(root)) } else { vec![] };
            let name = root.to_string_lossy().into_owned();
            ix.push_tree(
                NONE,
                Scanned {
                    name,
                    is_dir: true,
                    children,
                    stamp: None,
                },
            );
        }
        ix.rehash();
        ix.built = began
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| (d.as_secs(), start.elapsed().as_millis() as u64));
        ix
    }

    /// `dir` and below, `look` when the archives in it are looked into.
    fn scan(&self, dir: &Path, before: Option<&Index>, look: bool) -> Vec<Scanned> {
        self.scan_at(dir, before, look, 0)
    }

    /// `scan` at `depth` below a root. From `sizes::DEEP` levels down one thread goes on alone:
    /// each parallel level nests rayon's frames, and those of the jobs it takes while it waits,
    /// on its worker's stack, and a deep tree overflowed it.
    fn scan_at(&self, dir: &Path, before: Option<&Index>, look: bool, depth: usize) -> Vec<Scanned> {
        let mut out = self.scan_one(dir);
        let one = |s: &mut Scanned| {
            let path = dir.join(&s.name);
            if s.is_dir {
                let look = self.looks_below(&path, look);
                s.children = self.scan_at(&path, before, look, depth + 1);
            } else {
                Index::open_up(&path, s, before);
            }
        };
        let wanted = |s: &&mut Scanned| {
            s.is_dir || look && crate::archive::is_archive_in(dir, &s.name)
        };
        if depth >= crate::sizes::DEEP {
            // A plain loop: each level of a very deep tree costs only this frame and `one`'s,
            // not those of an iterator's adapters too (a debug build's stack, on Windows).
            for s in out.iter_mut() {
                if wanted(&s) {
                    one(s);
                }
            }
        } else {
            out.par_iter_mut().filter(wanted).for_each(one);
        }
        out
    }

    /// Whether the archives in `dir`, a folder in one where they are (`parent`) or not, are
    /// looked into.
    fn looks_below(&self, dir: &Path, parent: bool) -> bool {
        let Some((cfg, read)) = &self.archives else {
            return false;
        };
        cfg.archives_everywhere
            || (read.iter().any(|r| r == dir) || parent && !crate::store::left_out(dir, cfg))
                && !crate::store::cache_folder(dir)
    }

    /// Whether the archives in `dir` are looked into, from its path alone.
    fn looks_in(&self, dir: &Path) -> bool {
        let Some((cfg, read)) = &self.archives else {
            return false;
        };
        let skipped = |a: &Path, r: &Path| {
            a != r && crate::store::left_out(a, cfg) || crate::store::cache_folder(a)
        };
        cfg.archives_everywhere
            || read.iter().any(|r| {
                dir.starts_with(r)
                    && !dir
                        .ancestors()
                        .take_while(|a| a.starts_with(r))
                        .any(|a| skipped(a, r))
            })
    }

    /// An archive's entries as its children: from `before` when it knew the archive as it is,
    /// else read from it.
    fn open_up(path: &Path, s: &mut Scanned, before: Option<&Index>) {
        let Some(stamp) = stamp_of(path) else { return };
        s.stamp = Some(Box::new(stamp));
        let known = before.and_then(|b| {
            b.find_dir(path)
                .filter(|(id, _)| b.stamps.get(id) == Some(&stamp))
                .map(|(id, _)| (b, id))
        });
        s.children = match known {
            Some((b, id)) => b.subtree(id),
            None => crate::archive::search_entries(path, stamp.0)
                .map(tree)
                .unwrap_or_default(),
        };
    }

    /// What is below `id` (an archive), as scanned: its nodes follow it, each after its parent.
    fn subtree(&self, id: u32) -> Vec<Scanned> {
        // A stack of the nodes on the way down to the one being read.
        let mut stack: Vec<(u32, Scanned)> = vec![(
            id,
            Scanned {
                name: String::new(),
                is_dir: true,
                children: vec![],
                stamp: None,
            },
        )];
        for i in id + 1..self.nodes.len() as u32 {
            let n = self.nodes[i as usize];
            if n.parent < id || n.parent >= i {
                break;
            }
            while stack.last().is_some_and(|(top, _)| *top != n.parent) {
                let (_, done) = stack.pop().unwrap();
                stack.last_mut().unwrap().1.children.push(done);
            }
            let name = String::from_utf8_lossy(self.name(i)).into_owned();
            stack.push((
                i,
                Scanned {
                    name,
                    is_dir: n.flags & DIR != 0,
                    children: vec![],
                    stamp: None,
                },
            ));
        }
        while stack.len() > 1 {
            let (_, done) = stack.pop().unwrap();
            stack.last_mut().unwrap().1.children.push(done);
        }
        stack.pop().unwrap().1.children
    }

    fn push(&mut self, parent: u32, name: &str, is_dir: bool) -> u32 {
        let id = self.nodes.len() as u32;
        let len = name.len().min(u16::MAX as usize);
        self.nodes.push(Node {
            parent,
            off: self.names.len() as u32,
            len: len as u16,
            flags: if is_dir { DIR } else { 0 },
        });
        self.names.extend_from_slice(&name.as_bytes()[..len]);
        self.names.push(0);
        self.lower.extend_from_slice(&lowercase(name)[..len]);
        self.lower.push(0);
        id
    }

    fn push_tree(&mut self, parent: u32, s: Scanned) -> u32 {
        let id = self.push(parent, &s.name, s.is_dir);
        if let Some(stamp) = s.stamp {
            self.nodes[id as usize].flags |= ARC;
            self.stamps.insert(id, *stamp);
        }
        for c in s.children {
            self.push_tree(id, c);
        }
        id
    }

    fn name(&self, id: u32) -> &[u8] {
        let n = self.nodes[id as usize];
        &self.names[n.off as usize..n.off as usize + n.len as usize]
    }

    fn hash_of(&self, id: u32, parent_hash: u64) -> u64 {
        chain(parent_hash, self.name(id))
    }

    /// Recompute the directory lookup table. Parents always precede children.
    fn rehash(&mut self) {
        let mut h = vec![0u64; self.nodes.len()];
        self.dirs.clear();
        self.root_ids = (0..self.nodes.len() as u32)
            .filter(|&i| self.nodes[i as usize].parent == NONE)
            .collect();
        for i in 0..self.nodes.len() {
            let n = self.nodes[i];
            let ph = if n.parent == NONE {
                0
            } else {
                h[n.parent as usize]
            };
            h[i] = self.hash_of(i as u32, ph);
            if holds(n.flags) && n.flags & GONE == 0 {
                self.dirs.insert(h[i], i as u32);
            }
        }
        self.find_home();
    }

    fn find_home(&mut self) {
        self.home = crate::dirs::home_dir()
            .and_then(|h| self.find_dir(&h))
            .map(|(id, _)| id);
    }

    /// Full path, or `None` if the node or an ancestor was deleted.
    pub fn path(&self, id: u32) -> Option<PathBuf> {
        let mut parts = vec![];
        let mut cur = id;
        while cur != NONE {
            let n = self.nodes[cur as usize];
            if n.flags & GONE != 0 {
                return None;
            }
            parts.push(cur);
            cur = n.parent;
        }
        let mut p = PathBuf::new();
        for &i in parts.iter().rev() {
            p.push(String::from_utf8_lossy(self.name(i)).as_ref());
        }
        Some(p)
    }

    fn find_dir(&self, path: &Path) -> Option<(u32, u64)> {
        let (ri, root) = self
            .roots
            .iter()
            .enumerate()
            .filter(|(_, r)| path.starts_with(r))
            .max_by_key(|(_, r)| r.as_os_str().len())?;
        let rid = *self.root_ids.get(ri)?;
        let mut h = self.hash_of(rid, 0);
        let mut id = rid;
        for c in path.strip_prefix(root).ok()?.components() {
            h = chain(h, c.as_os_str().to_string_lossy().as_bytes());
            id = *self.dirs.get(&h)?;
        }
        (self.path(id).as_deref() == Some(path)).then_some((id, h))
    }

    /// Re-read these directories (one level) and apply what changed. New subdirectories
    /// are scanned recursively.
    pub fn refresh(&mut self, dirs: &HashSet<PathBuf>) {
        let looked = self.look(dirs);
        self.apply(looked);
    }

    /// The disk side of `refresh`: what the dirty directories hold now, new subdirectories
    /// scanned. Needs no write lock, so searches go on while a moved-in tree is read.
    pub fn look(&self, dirs: &HashSet<PathBuf>) -> Looked {
        let targets: HashMap<u32, (PathBuf, u64)> = dirs
            .iter()
            .filter(|d| !crate::fs::protected(d))
            .filter_map(|d| {
                self.find_dir(d)
                    .filter(|(id, _)| self.nodes[*id as usize].flags & DIR != 0)
                    .map(|(id, h)| (id, (d.clone(), h)))
            })
            .collect();
        if targets.is_empty() {
            return Looked::default();
        }
        // One parallel pass finds the current children of every dirty directory.
        let kids: Vec<(u32, u32)> = self
            .nodes
            .par_iter()
            .enumerate()
            .filter(|(_, n)| n.flags & GONE == 0 && targets.contains_key(&n.parent))
            .map(|(i, n)| (n.parent, i as u32))
            .collect();
        let mut known: HashMap<u32, HashMap<Vec<u8>, u32>> = HashMap::new();
        for (p, c) in kids {
            known.entry(p).or_default().insert(self.name(c).to_vec(), c);
        }
        let mut new_dirs = vec![];
        let targets = targets
            .into_iter()
            .map(|(id, (dir, h))| {
                let is_dir = dir.is_dir();
                let mut on_disk = if is_dir { self.scan_one(&dir) } else { vec![] };
                let look = is_dir && self.looks_in(&dir);
                let same = |s: &Scanned| {
                    known
                        .get(&id)
                        .and_then(|k| k.get(s.name.as_bytes()))
                        .is_some_and(|&c| (self.nodes[c as usize].flags & DIR != 0) == s.is_dir)
                };
                for s in on_disk.iter_mut() {
                    if s.is_dir && !same(s) {
                        let path = dir.join(&s.name);
                        let below = self.looks_below(&path, look);
                        s.children = self.scan(&path, None, below);
                        new_dirs.push(path);
                    } else if !s.is_dir && look && crate::archive::is_archive_in(&dir, &s.name) {
                        // An archive that is new, or changed since it was looked into, is read again.
                        let path = dir.join(&s.name);
                        let had = known
                            .get(&id)
                            .and_then(|k| k.get(s.name.as_bytes()))
                            .and_then(|c| self.stamps.get(c));
                        if had.is_none() || had.copied() != stamp_of(&path) {
                            Index::open_up(&path, s, None);
                        }
                    }
                }
                (id, h, is_dir, on_disk)
            })
            .collect();
        Looked {
            targets,
            known,
            new_dirs,
        }
    }

    /// The index side of `refresh`: what `look` found goes in.
    pub fn apply(&mut self, mut looked: Looked) {
        for (id, h, is_dir, on_disk) in looked.targets {
            let mut known = looked.known.remove(&id).unwrap_or_default();
            if !is_dir {
                self.remove(id, h);
            }
            for s in on_disk {
                match known.remove(s.name.as_bytes()) {
                    // Same name, same kind: unchanged.
                    Some(c)
                        if (self.nodes[c as usize].flags & DIR != 0) == s.is_dir
                            && s.stamp.is_none() => {}
                    old => {
                        if let Some(c) = old {
                            self.remove(c, chain(h, self.name(c)));
                        }
                        let holder = s.is_dir || s.stamp.is_some();
                        let start = self.nodes.len();
                        self.push_tree(id, s);
                        if holder {
                            self.hash_new(start);
                        }
                    }
                }
            }
            for (name, c) in known {
                self.remove(c, chain(h, &name));
            }
        }
        // ponytail: tombstones are never compacted in place; a rebuild reclaims them (`stale`).
        self.find_home();
    }

    /// Whether a quarter of the nodes are gone: every search still walks them, so a rebuild
    /// is due before the hourly one.
    pub fn stale(&self) -> bool {
        self.gone * 4 > self.nodes.len()
    }

    /// One directory level, without excluded directories.
    fn scan_one(&self, dir: &Path) -> Vec<Scanned> {
        // Other apps' data on a Mac is never opened: its folder is a name, empty.
        if crate::fs::protected(dir) {
            return vec![];
        }
        let Ok(rd) = crate::fs::read_dir(dir) else {
            return vec![];
        };
        rd.flatten()
            // A name that is no text is left out: a hit would lead to the file it looks like.
            .filter_map(|de| Some(Scanned {
                name: de.file_name().into_string().ok()?,
                // d_type from readdir: no stat, and symlinks are not followed.
                is_dir: de.file_type().is_ok_and(|t| t.is_dir()),
                children: vec![],
                stamp: None,
            }))
            .filter(|s| !(s.is_dir && self.excluded(&dir.join(&s.name), &s.name)))
            .collect()
    }

    /// Add directory hashes for nodes appended from `start` on.
    fn hash_new(&mut self, start: usize) {
        let mut h: HashMap<u32, u64> = HashMap::new();
        for i in start..self.nodes.len() {
            let n = self.nodes[i];
            let ph = match h.get(&n.parent) {
                Some(&ph) => ph,
                None => self
                    .path(n.parent)
                    .and_then(|p| self.find_dir(&p))
                    .map_or(0, |x| x.1),
            };
            let hi = self.hash_of(i as u32, ph);
            if holds(n.flags) {
                h.insert(i as u32, hi);
                self.dirs.insert(hi, i as u32);
            }
        }
    }

    fn remove(&mut self, id: u32, hash: u64) {
        let n = &mut self.nodes[id as usize];
        if n.flags & GONE == 0 {
            n.flags |= GONE;
            self.gone += 1;
            if holds(n.flags) {
                self.dirs.remove(&hash);
            }
            self.stamps.remove(&id);
        }
    }

    pub fn search(&self, query: &str, scope: Option<&Path>, max: usize) -> Results {
        let t = Instant::now();
        let q = Query::parse(query);
        if q.terms.is_empty() {
            return Results::default();
        }
        let scope = match scope {
            Some(p) => match self.find_dir(p) {
                Some((id, _)) => Some(id),
                None => return Results::default(),
            },
            None => None,
        };
        let hay = if q.case { &self.names } else { &self.lower };
        let check = |id: u32| self.matches(id, &q, scope);

        let ids: Vec<u32> = match q.anchor() {
            // Scan the whole name buffer once, in parallel chunks cut at name boundaries.
            Some(finder) => {
                let chunks = rayon::current_num_threads() * 8;
                let step = hay.len() / chunks + 1;
                let mut cuts = vec![0];
                while *cuts.last().unwrap() < hay.len() {
                    let from = (cuts.last().unwrap() + step).min(hay.len());
                    cuts.push(memchr::memchr(0, &hay[from..]).map_or(hay.len(), |i| from + i + 1));
                }
                cuts.par_windows(2)
                    .flat_map_iter(|w| {
                        let mut last = NONE;
                        finder.find_iter(&hay[w[0]..w[1]]).filter_map(move |pos| {
                            let pos = (w[0] + pos) as u32;
                            let id = self.nodes.partition_point(|n| n.off <= pos) as u32 - 1;
                            (id != last).then(|| {
                                last = id;
                                id
                            })
                        })
                    })
                    .filter(|&id| check(id))
                    .collect()
            }
            None => (0..self.nodes.len() as u32)
                .into_par_iter()
                .filter(|&id| check(id))
                .collect(),
        };
        // Best first: a name that is the whole query, then what is in the home folder; else as
        // the index holds them. Before the cut at `max`, so those are never the ones left out.
        // One stable pass into four buckets, each in the index's order: exact and at home,
        // exact, at home, the rest.
        let exact = lowercase(query.trim());
        let mut buckets: [Vec<u32>; 4] = Default::default();
        for id in ids {
            let n = self.nodes[id as usize];
            let name = &self.lower[n.off as usize..n.off as usize + n.len as usize];
            let away = !self.home.is_some_and(|h| self.below(id, h));
            buckets[(name != exact) as usize * 2 + away as usize].push(id);
        }
        let total = buckets.iter().map(Vec::len).sum();
        let hits = buckets
            .into_iter()
            .flatten()
            .take(max)
            .filter_map(|id| {
                Some(Hit {
                    path: self.path(id)?,
                    is_dir: self.nodes[id as usize].flags & DIR != 0,
                    snippet: None,
                    similar: None,
                    game: None,
                    away: None,
                })
            })
            .collect();
        Results {
            hits,
            total,
            micros: t.elapsed().as_micros() as u64,
        }
    }

    /// Whether `id` is somewhere below the folder `dir`.
    fn below(&self, id: u32, dir: u32) -> bool {
        let mut cur = self.nodes[id as usize].parent;
        while cur != NONE {
            if cur == dir {
                return true;
            }
            cur = self.nodes[cur as usize].parent;
        }
        false
    }

    fn matches(&self, id: u32, q: &Query, scope: Option<u32>) -> bool {
        let n = self.nodes[id as usize];
        if n.flags & GONE != 0 || n.parent == NONE {
            return false;
        }
        let buf = if q.case { &self.names } else { &self.lower };
        let name = &buf[n.off as usize..n.off as usize + n.len as usize];
        let full = || {
            let s = self
                .path(id)
                .map(|p| p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
                .unwrap_or_default();
            if q.case { s.into_bytes() } else { lowercase(&s) }
        };
        if !q.takes(name, n.flags & DIR != 0, full) {
            return false;
        }
        if scope.is_none() && self.gone == 0 {
            return true;
        }
        // Reject children of deleted directories, and anything outside `scope`.
        let (mut cur, mut inside) = (n.parent, scope.is_none());
        while cur != NONE {
            let p = self.nodes[cur as usize];
            if p.flags & GONE != 0 {
                return false;
            }
            inside |= Some(cur) == scope;
            cur = p.parent;
        }
        inside
    }

    // ------------------------------------------------------------ persistence

    pub fn save(&self, path: &Path) -> io::Result<()> {
        Index::put(&self.write_beside(path)?, path)
    }

    /// The index written whole beside `path`, for `put`: apart, so the wait for a program that
    /// holds the old one (Windows) is not under the index's lock.
    fn write_beside(&self, path: &Path) -> io::Result<PathBuf> {
        crate::fs::private(path.parent().unwrap_or(Path::new(".")), None)?;
        let tmp = crate::fs::passing(path);
        self.write_to(&tmp, path).inspect_err(|_| drop(fs::remove_file(&tmp)))?;
        Ok(tmp)
    }

    fn put(tmp: &Path, path: &Path) -> io::Result<()> {
        crate::fs::while_held(crate::fs::SHORT, || fs::rename(tmp, path)).inspect_err(|_| drop(fs::remove_file(tmp)))
    }

    fn write_to(&self, tmp: &Path, path: &Path) -> io::Result<()> {
        let mut w = io::BufWriter::new(fs::File::create(tmp)?);
        w.write_all(MAGIC)?;
        let roots = self
            .roots
            .iter()
            .map(|r| r.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\0");
        let excl = self.exclude.join("\0");
        for s in [&roots, &excl] {
            w.write_all(&(s.len() as u32).to_le_bytes())?;
            w.write_all(s.as_bytes())?;
        }
        // Tombstones are kept so ids stay dense; the next rebuild clears them.
        w.write_all(&(self.nodes.len() as u32).to_le_bytes())?;
        w.write_all(&(self.names.len() as u32).to_le_bytes())?;
        for n in &self.nodes {
            w.write_all(&n.parent.to_le_bytes())?;
            w.write_all(&n.off.to_le_bytes())?;
            w.write_all(&n.len.to_le_bytes())?;
            w.write_all(&[n.flags, 0])?;
        }
        w.write_all(&self.names)?;
        // Then the archives looked into, as they were: a rebuild takes their entries from here.
        w.write_all(&(self.stamps.len() as u32).to_le_bytes())?;
        for (id, (size, modified)) in &self.stamps {
            w.write_all(&id.to_le_bytes())?;
            w.write_all(&size.to_le_bytes())?;
            w.write_all(&modified.to_le_bytes())?;
        }
        // Then when it was built and how long that took; an index of before ends above.
        let (at, ms) = self.built.unwrap_or_default();
        w.write_all(&at.to_le_bytes())?;
        w.write_all(&ms.to_le_bytes())?;
        w.into_inner()?.sync_all()?;
        crate::fs::private(path.parent().unwrap_or(Path::new(".")), Some(tmp))
    }

    pub fn load(path: &Path) -> io::Result<Index> {
        let mut file = fs::File::open(path)?;
        if !Index::fits(&mut file)? {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad index file"));
        }
        let mut buf = vec![];
        file.read_to_end(&mut buf)?;
        // Closed before the parse: on Windows an open file cannot be replaced by `save`.
        drop(file);
        let mut r = Reader { buf: &buf, at: 0 };
        if r.take(8)? != MAGIC {
            return Err(r.bad());
        }
        let mut strs = vec![];
        for _ in 0..2 {
            let n = r.u32()? as usize;
            let s = String::from_utf8_lossy(r.take(n)?);
            strs.push(
                s.split('\0')
                    .filter(|x| !x.is_empty())
                    .map(String::from)
                    .collect::<Vec<_>>(),
            );
        }
        let (n_nodes, n_names) = (r.u32()? as usize, r.u32()? as usize);
        let nodes: Vec<Node> = r
            .take(n_nodes * 12)?
            .chunks_exact(12)
            .map(|c| Node {
                parent: u32::from_le_bytes(c[0..4].try_into().unwrap()),
                off: u32::from_le_bytes(c[4..8].try_into().unwrap()),
                len: u16::from_le_bytes(c[8..10].try_into().unwrap()),
                flags: c[10],
            })
            .collect();
        let names = r.take(n_names)?.to_vec();
        // An index from before archives were looked into ends here.
        let mut stamps = HashMap::new();
        if let Ok(n) = r.u32() {
            for c in r.take(n as usize * 20)?.chunks_exact(20) {
                let id = u32::from_le_bytes(c[0..4].try_into().unwrap());
                if (id as usize) < nodes.len() {
                    stamps.insert(
                        id,
                        (
                            u64::from_le_bytes(c[4..12].try_into().unwrap()),
                            u64::from_le_bytes(c[12..20].try_into().unwrap()),
                        ),
                    );
                }
            }
        }
        // One from before its build was timed ends here.
        let built = r
            .take(16)
            .ok()
            .map(|b| {
                (
                    u64::from_le_bytes(b[0..8].try_into().unwrap()),
                    u64::from_le_bytes(b[8..16].try_into().unwrap()),
                )
            })
            .filter(|b| b.0 > 0);
        // A damaged file must not take the helper down at every start: every name inside the
        // buffer, every parent an earlier node (so no cycles), the names in order.
        let sound = |(i, n): (usize, &Node)| {
            (n.off as usize + n.len as usize) < names.len()
                && (n.parent == NONE || (n.parent as usize) < i)
                && if i == 0 { n.off == 0 } else { n.off > nodes[i - 1].off }
        };
        // No names without nodes: a search's hit in them would find no node.
        if !nodes.iter().enumerate().all(sound) || (nodes.is_empty() && !names.is_empty()) {
            return Err(r.bad());
        }
        let mut lower = Vec::with_capacity(names.len());
        for n in &nodes {
            let name =
                String::from_utf8_lossy(&names[n.off as usize..n.off as usize + n.len as usize])
                    .into_owned();
            lower.resize(n.off as usize, 0);
            lower.extend_from_slice(&lowercase(&name)[..n.len as usize]);
            lower.push(0);
        }
        let exclude = strs.pop().unwrap();
        let mut ix = Index {
            roots: strs.pop().unwrap().into_iter().map(PathBuf::from).collect(),
            exclude,
            gone: nodes.iter().filter(|n| n.flags & GONE != 0).count(),
            stamps,
            built,
            names,
            lower,
            nodes,
            ..Default::default()
        };
        ix.rehash();
        Ok(ix)
    }
}

impl Index {
    /// Whether `file` is as long as its header says, read from its start and left there: the
    /// sizes before the names, then the archives' stamps and the build's time, one or both of
    /// them missing in an index of before. Nothing is read whole that is not an index (#1804).
    fn fits(file: &mut fs::File) -> io::Result<bool> {
        let len = file.metadata()?.len();
        let mut r = io::BufReader::new(&mut *file);
        let mut head = [0u8; 8];
        if r.read_exact(&mut head).is_err() || &head != MAGIC {
            return Ok(false);
        }
        let word = |r: &mut io::BufReader<&mut fs::File>| -> io::Result<u64> {
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            Ok(u32::from_le_bytes(b) as u64)
        };
        let mut at = 8u64;
        let mut fits = || -> io::Result<Option<u64>> {
            // The roots and the exclusions, each its length and its bytes.
            for _ in 0..2 {
                let n = word(&mut r)?;
                at += 4 + n;
                if at > len {
                    return Ok(None);
                }
                r.seek_relative(n as i64)?;
            }
            let (nodes, names) = (word(&mut r)?, word(&mut r)?);
            at += 8 + nodes * 12 + names;
            if at > len {
                return Ok(None);
            }
            if at == len {
                return Ok(Some(len));
            }
            r.seek_relative((nodes * 12 + names) as i64)?;
            let stamps = word(&mut r)?;
            Ok(Some(at + 4 + stamps * 20 + 16))
        };
        let most = match fits() {
            Ok(most) => most,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
            Err(e) => return Err(e),
        };
        drop(r);
        file.seek(io::SeekFrom::Start(0))?;
        Ok(most.is_some_and(|most| len <= most))
    }
}

/// Whether a file that starts with `head` is a name index.
pub fn is_index(head: &[u8]) -> bool {
    head.starts_with(MAGIC)
}

/// What an index file holds, for its preview: entries, roots, the build, the folders with the
/// most entries, what is left out.
#[derive(Debug, Default)]
pub struct Facts {
    pub files: usize,
    pub folders: usize,
    /// Archives looked into, and the entries inside them.
    pub archives: usize,
    pub inside: usize,
    pub roots: Vec<PathBuf>,
    pub exclude: Vec<String>,
    /// When the build began (seconds since 1970) and how long it took (milliseconds).
    pub built: Option<(u64, u64)>,
    /// The folders with the most entries below them, most first: a folder that is mostly one of
    /// its own folders gives way to that one.
    pub largest: Vec<(PathBuf, usize)>,
    /// Folders holding `.nosearch`: named here, their text not read. `NOSEARCH_MOST` at most.
    pub nosearch: Vec<PathBuf>,
}

/// The most folders holding `.nosearch` that `Facts` names.
const NOSEARCH_MOST: usize = 100;

impl Index {
    /// The facts of the index in `path`: an error when it is no index.
    pub fn facts(path: &Path) -> io::Result<Facts> {
        let ix = Index::load(path)?;
        let n = ix.nodes.len();
        // Parents come before their children, so one pass from the end sums every subtree.
        let (mut below, mut most_in_one) = (vec![0usize; n], vec![0usize; n]);
        let mut f = Facts {
            roots: ix.roots.clone(),
            exclude: ix.exclude.clone(),
            built: ix.built,
            ..Default::default()
        };
        // Below an archive, in one pass: every parent comes before its children (`load`).
        let mut inside = vec![false; n];
        for i in 0..n {
            let p = ix.nodes[i].parent;
            if p != NONE {
                let p = p as usize;
                inside[i] = inside[p] || ix.nodes[p].flags & ARC != 0;
            }
        }
        for i in (0..n).rev() {
            let node = ix.nodes[i];
            if node.flags & GONE != 0 {
                continue;
            }
            if node.parent != NONE {
                let p = node.parent as usize;
                below[p] += below[i] + 1;
                if node.flags & DIR != 0 {
                    most_in_one[p] = most_in_one[p].max(below[i] + 1);
                }
            }
            if node.flags & ARC != 0 {
                f.archives += 1;
            }
            if node.parent == NONE {
                continue;
            }
            // Each path is a walk to the root: a crafted chain of them must not cost its square.
            if f.nosearch.len() < NOSEARCH_MOST && ix.name(i as u32) == b".nosearch" {
                f.nosearch.extend(ix.path(node.parent));
            }
            match node.flags & DIR != 0 {
                true => f.folders += 1,
                false => f.files += 1,
            }
        }
        f.inside = (0..n)
            .filter(|&i| ix.nodes[i].flags & GONE == 0 && inside[i])
            .count();
        let mut dirs: Vec<u32> = (0..n as u32)
            .filter(|&i| {
                let x = ix.nodes[i as usize];
                x.flags & DIR != 0
                    && x.flags & GONE == 0
                    && x.parent != NONE
                    && most_in_one[i as usize] * 10 < (below[i as usize] + 1) * 9
            })
            .collect();
        dirs.sort_by_key(|&i| std::cmp::Reverse(below[i as usize]));
        f.largest = dirs
            .into_iter()
            .filter_map(|i| Some((ix.path(i)?, below[i as usize])))
            .take(10)
            .collect();
        f.nosearch.sort();
        Ok(f)
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bad(&self) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, "bad index file")
    }
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let s = self
            .buf
            .get(self.at..self.at + n)
            .ok_or_else(|| self.bad())?;
        self.at += n;
        Ok(s)
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
}

// ---------------------------------------------------------------- query

enum Pat {
    /// Substring; `true` = match against the full path.
    Sub(Finder<'static>, bool),
    Glob(Vec<u8>, bool),
    Ext(Vec<Vec<u8>>),
    File,
    Folder,
}

struct Term {
    neg: bool,
    alts: Vec<Pat>,
}

struct Query {
    case: bool,
    terms: Vec<Term>,
}

impl Query {
    /// Everything syntax subset: `a b` AND, `a|b` OR, `!a` NOT, `*`/`?` wildcards (whole
    /// name), `ext:rs;toml`, `file:`, `folder:`, `case:`, a term with a path separator
    /// matches the full path, `"quoted phrase"` keeps spaces.
    fn parse(q: &str) -> Query {
        let mut case = false;
        let mut words = vec![];
        let mut cur = String::new();
        let mut quoted = false;
        for c in q.chars() {
            match c {
                '"' => quoted = !quoted,
                c if c.is_whitespace() && !quoted => words.push(std::mem::take(&mut cur)),
                c => cur.push(c),
            }
        }
        words.push(cur);
        let mut terms = vec![];
        for w in words.into_iter().filter(|w| !w.is_empty()) {
            let (neg, w) = match w.strip_prefix('!') {
                Some(r) => (true, r.to_string()),
                None => (false, w),
            };
            if w.eq_ignore_ascii_case("case:") {
                case = true;
                continue;
            }
            let alts = w
                .split('|')
                .filter(|a| !a.is_empty())
                .map(|a| (a, a.to_ascii_lowercase()))
                .map(|(a, l)| {
                    if l == "file:" {
                        Pat::File
                    } else if l == "folder:" {
                        Pat::Folder
                    } else if let Some(e) = l.strip_prefix("ext:") {
                        Pat::Ext(
                            e.split(';')
                                .filter(|x| !x.is_empty())
                                .map(|x| x.as_bytes().to_vec())
                                .collect(),
                        )
                    } else {
                        // Paths are matched with `/` everywhere, so `src/ui` works on Windows too.
                        let a = &a.replace(std::path::MAIN_SEPARATOR, "/");
                        let path = a.contains('/');
                        // Case folding happens at compile time of the finder; see Query::fold.
                        if a.contains(['*', '?']) {
                            Pat::Glob(a.as_bytes().to_vec(), path)
                        } else {
                            Pat::Sub(Finder::new(a.as_bytes()).into_owned(), path)
                        }
                    }
                });
            let alts: Vec<Pat> = alts.collect();
            if !alts.is_empty() {
                terms.push(Term { neg, alts });
            }
        }
        let mut q = Query { case, terms };
        if !q.case {
            q.fold();
        }
        q
    }

    /// Whether a name (lowercased unless `case:`) matches; `full` gives the whole path, with
    /// `/` between its parts, for the terms that need it.
    fn takes(&self, name: &[u8], is_dir: bool, full: impl FnOnce() -> Vec<u8>) -> bool {
        let mut full = Some(full);
        let mut path: Option<Vec<u8>> = None;
        for term in &self.terms {
            let hit = term.alts.iter().any(|pat| match pat {
                Pat::File => !is_dir,
                Pat::Folder => is_dir,
                Pat::Ext(exts) => {
                    !is_dir
                        && exts.iter().any(|e| {
                            name.len() > e.len()
                                && name.ends_with(e)
                                && name[name.len() - e.len() - 1] == b'.'
                        })
                }
                Pat::Sub(f, false) => f.find(name).is_some(),
                Pat::Glob(g, false) => glob(g, name),
                Pat::Sub(f, true) => f.find(path.get_or_insert_with(|| full.take().map(|f| f()).unwrap_or_default())).is_some(),
                Pat::Glob(g, true) => glob(g, path.get_or_insert_with(|| full.take().map(|f| f()).unwrap_or_default())),
            });
            if hit == term.neg {
                return false;
            }
        }
        true
    }

    fn fold(&mut self) {
        for t in &mut self.terms {
            for p in &mut t.alts {
                match p {
                    Pat::Sub(f, path) => {
                        *p = Pat::Sub(
                            Finder::new(&lowercase(&String::from_utf8_lossy(f.needle())))
                                .into_owned(),
                            *path,
                        )
                    }
                    Pat::Glob(g, _) => *g = lowercase(&String::from_utf8_lossy(g)),
                    Pat::Ext(es) => es
                        .iter_mut()
                        .for_each(|e| *e = lowercase(&String::from_utf8_lossy(e))),
                    _ => {}
                }
            }
        }
    }

    /// The first positive, single, name-substring term: it drives the buffer scan.
    fn anchor(&self) -> Option<&Finder<'static>> {
        self.terms
            .iter()
            .find_map(|t| match (t.neg, t.alts.as_slice()) {
                (false, [Pat::Sub(f, false)]) => Some(f),
                _ => None,
            })
    }
}

/// Whether a file's path matches `query` as `Index::search` matches names: for the files of
/// disks that are not plugged in, which the store keeps and the names index has lost.
pub fn matcher(query: &str) -> Option<impl Fn(&Path) -> bool> {
    let q = Query::parse(query);
    (!q.terms.is_empty()).then(move || {
        move |p: &Path| {
            let fold = |s: &str| if q.case { s.as_bytes().to_vec() } else { lowercase(s) };
            let name = p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
            q.takes(&fold(&name), false, || fold(&p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")))
        }
    })
}

/// `*` any run, `?` any one item (a byte, or a character when given chars); anchored at both
/// ends.
pub fn glob<T: PartialEq + Copy + From<u8>>(p: &[T], s: &[T]) -> bool {
    let (any, run) = (T::from(b'?'), T::from(b'*'));
    let (mut pi, mut si, mut star, mut mark) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == any || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == run {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == run)
}

// ---------------------------------------------------------------- service

/// Shared, live index for a UI: loads the cache, rebuilds in the background, follows
/// file system changes, and saves itself.
pub struct Service {
    index: RwLock<Index>,
    state: AtomicU8,
    /// Who else follows the watcher: each burst of changed paths is sent to them.
    listeners: Mutex<Vec<std::sync::mpsc::Sender<Vec<PathBuf>>>>,
    /// No longer wanted (an app back on the helper): it stops watching and saving.
    pub(crate) stopped: AtomicBool,
    /// Its roots are Windows's drives as found at its start (no `name_roots`): a drive away then
    /// is one of them when it comes, so `cover` names every drive.
    every_drive: bool,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Serving a cached index while a fresh one is built.
    Stale,
    Building,
    #[default]
    Ready,
}

impl Service {
    /// `cache`: the file the index is kept in between starts, the helper's folder's
    /// `index.bin` (`Index::cache_path`); a test's own, never the user's.
    pub fn start(cfg: &SearchConfig, cache: Option<PathBuf>) -> Arc<Service> {
        let roots = if cfg.roots.is_empty() {
            Index::default_roots()
        } else {
            cfg.roots.clone()
        };
        let cached = cache
            .as_deref()
            .and_then(|p| Index::load(p).ok())
            .filter(|ix| ix.roots == roots && ix.exclude == cfg.exclude)
            .map(|ix| Index {
                archives: cfg
                    .archives
                    .then(|| (cfg.clone(), crate::store::roots(cfg))),
                ..ix
            });
        let state = if cached.is_some() {
            State::Stale
        } else {
            State::Building
        };
        let svc = Arc::new(Service {
            index: RwLock::new(cached.unwrap_or_default()),
            state: AtomicU8::new(state as u8),
            listeners: Mutex::default(),
            stopped: AtomicBool::new(false),
            every_drive: cfg!(windows) && cfg.roots.is_empty(),
        });
        let (s, exclude, watch, archives) = (
            svc.clone(),
            cfg.exclude.clone(),
            cfg.watch,
            cfg.archives.then(|| cfg.clone()),
        );
        std::thread::spawn(move || s.run(roots, exclude, cache, watch, archives));
        svc
    }

    /// Stop watching and saving, within a minute: searches still answer from what it has.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    pub fn state(&self) -> State {
        match self.state.load(Ordering::Relaxed) {
            0 => State::Stale,
            1 => State::Building,
            _ => State::Ready,
        }
    }

    pub fn len(&self) -> usize {
        self.index.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn search(&self, query: &str, scope: Option<&Path>, max: usize) -> Results {
        self.index.read().unwrap().search(query, scope, max)
    }

    /// The folders this index walks and what it leaves out, for `walk_reaches`.
    pub fn cover(&self) -> (Vec<PathBuf>, Vec<String>) {
        let ix = self.index.read().unwrap();
        let roots = if self.every_drive {
            (b'A'..=b'Z').map(|d| PathBuf::from(format!("{}:\\", d as char))).collect()
        } else {
            ix.roots.clone()
        };
        (roots, ix.exclude.clone())
    }

    /// The paths the watcher sees change, a burst at a time.
    pub fn changes(&self) -> std::sync::mpsc::Receiver<Vec<PathBuf>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.listeners.lock().unwrap().push(tx);
        rx
    }

    fn run(
        &self,
        roots: Vec<PathBuf>,
        exclude: Vec<String>,
        cache: Option<PathBuf>,
        watch: bool,
        archives: Option<SearchConfig>,
    ) {
        use notify::{RecursiveMode, Watcher};
        let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
        let mut watcher: Option<crate::DirWatcher> = None;
        // Folders kqueue may still watch: new ones take from it.
        let mut left = 0;
        // The folders this index took from the process's budget, given back when it stops.
        let mut claimed = 0;
        let mut rebuild_at = Instant::now();
        while !self.stopped.load(Ordering::Relaxed) {
            // The hourly look at the whole disk waits for an idle machine, a day at most; not the
            // first, nor where it is all that follows the changes.
            let wait = watcher.is_some() && self.state() == State::Ready && (rebuild_at.elapsed() < Duration::from_secs(86_400) && crate::gentle::helper_waits() || crate::gentle::helper_paused());
            if rebuild_at <= Instant::now() && !wait {
                // Archives that have not changed since are not read again.
                let fresh = Index::build(
                    &roots,
                    &exclude,
                    archives.as_ref(),
                    Some(&self.index.read().unwrap()),
                );
                // Stopped while it read the disk: the helper's index is not written over.
                if self.stopped.load(Ordering::Relaxed) {
                    break;
                }
                *self.index.write().unwrap() = fresh;
                // Not saved, the index is built again at every start: helper.log says why.
                let beside = cache.as_ref().map(|c| (c, self.index.read().unwrap().write_beside(c)));
                if let Some((c, made)) = beside
                    && let Err(e) = made.and_then(|tmp| Index::put(&tmp, c))
                    && crate::helper::SERVING.load(Ordering::Relaxed)
                {
                    crate::helper::note_once(format!(
                        "the file-name index is not saved to {}: {e}",
                        c.display()
                    ));
                }
                rebuild_at = Instant::now() + Duration::from_secs(3600);
                if watch && watcher.is_none() {
                    watcher = crate::DirWatcher::new(
                        tx.clone(),
                        notify::Config::default().with_follow_symlinks(false),
                    )
                    .ok();
                    // kqueue (the BSDs) holds an open descriptor for every path it watches, and a
                    // recursive watch opens every file: only folders are watched there, and a
                    // changed folder is looked at again, which is all the index needs. So on
                    // illumos, whose event ports watch a folder at a time.
                    if BY_FOLDER {
                        if let Some(w) = watcher.as_mut() {
                            // One batch: kqueue hands every watch to the kernel on each `watch`.
                            let budget = claim_folders();
                            claimed += budget;
                            let dirs = folders_to_watch(&roots, &exclude, budget);
                            left = budget - watch_folders(w, &dirs);
                        }
                        // Ready once the watcher is in place, so nothing made meanwhile is missed.
                        self.state.store(State::Ready as u8, Ordering::Relaxed);
                        continue;
                    }
                    for root in &roots {
                        let Some(w) = watcher.as_mut() else { break };
                        // Watch top-level children one by one so excluded trees (/proc) are skipped.
                        // ponytail: inotify needs one watch per directory; past max_user_watches
                        // the rest go unwatched until the hourly rebuild. fanotify is the upgrade.
                        let kids = fs::read_dir(root)
                            .map(|rd| rd.flatten().map(|d| d.path()).collect::<Vec<_>>())
                            .unwrap_or_default();
                        for k in kids.iter().filter(|k| {
                            k.is_dir()
                                && !k.is_symlink()
                                && !excluded(
                                    &exclude,
                                    k,
                                    &k.file_name()
                                        .map(|n| n.to_string_lossy())
                                        .unwrap_or_default(),
                                )
                                && !crate::fs::protected(k)
                        }) {
                            let _ = w.watch(k, RecursiveMode::Recursive);
                        }
                        let _ = w.watch(root, RecursiveMode::NonRecursive);
                    }
                }
                self.state.store(State::Ready as u8, Ordering::Relaxed);
            }
            // Gather a burst of events, then apply them in one pass.
            let (mut dirty, mut paths) = (HashSet::new(), vec![]);
            let Ok(first) = rx.recv_timeout(Duration::from_secs(60)) else {
                continue;
            };
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut ev = Some(first);
            while let Some(e) = ev {
                if let Ok(e) = e {
                    dirty.extend(
                        e.paths
                            .iter()
                            .filter_map(|p| p.parent().map(Path::to_path_buf)),
                    );
                    paths.extend(e.paths);
                }
                ev = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .ok();
            }
            if !dirty.is_empty() {
                // The disk is read under a read lock: searches go on meanwhile.
                let mut looked = self.index.read().unwrap().look(&dirty);
                let mut new_dirs = std::mem::take(&mut looked.new_dirs);
                self.index.write().unwrap().apply(looked);
                // A folder made since the watcher started is watched too, with what is below
                // it, and read once more for what came into it before its watch did. A folder
                // made in it meanwhile is found by that read, and watched in turn.
                for _ in 0..8 {
                    let Some(w) = watcher.as_mut() else { break };
                    if new_dirs.is_empty() || !watch_new(w, &new_dirs, &roots, &exclude, &mut left) {
                        break;
                    }
                    let again: HashSet<PathBuf> = new_dirs.into_iter().collect();
                    let mut looked = self.index.read().unwrap().look(&again);
                    new_dirs = std::mem::take(&mut looked.new_dirs);
                    self.index.write().unwrap().apply(looked);
                }
                self.listeners
                    .lock()
                    .unwrap()
                    .retain(|l| l.send(paths.clone()).is_ok());
                // Archives edited over and over leave their old entries behind: compacted.
                if self.index.read().unwrap().stale() {
                    rebuild_at = Instant::now();
                }
            }
        }
        // Its watches go, and a later index in this process may watch those folders.
        drop(watcher);
        folders_left().fetch_add(claimed, Ordering::Relaxed);
    }
}

/// Watch `new_dirs`, folders that appeared since the watcher started. kqueue and event ports
/// watch folder by folder: each, and the folders below it, while `left` lasts. notify's
/// recursive watches (inotify, FSEvents) follow new folders below them themselves, but a root
/// is watched alone: a folder made right in it gets a recursive watch of its own. True when
/// something was watched.
fn watch_new(
    w: &mut crate::DirWatcher,
    new_dirs: &[PathBuf],
    roots: &[PathBuf],
    exclude: &[String],
    left: &mut usize,
) -> bool {
    use notify::{RecursiveMode, Watcher};
    if BY_FOLDER {
        let watched = watch_folders(w, &folders_to_watch(new_dirs, exclude, *left));
        *left -= watched;
        return watched > 0;
    }
    let mut any = false;
    for d in new_dirs.iter().filter(|d| {
        d.parent().is_some_and(|p| roots.iter().any(|r| r == p))
            && !d.is_symlink()
            && !crate::fs::protected(d)
    }) {
        any |= w.watch(d, RecursiveMode::Recursive).is_ok();
    }
    any
}

/// Watch `dirs` one by one, handed to the kernel together: how many are watched. One that
/// cannot be (out of descriptors, gone meanwhile) costs nothing of the budget; the first such
/// failure is said in helper.log, as it means changes there wait for the hourly rebuild.
fn watch_folders(w: &mut crate::DirWatcher, dirs: &[PathBuf]) -> usize {
    use notify::{PathOp, Watcher};
    let mut ops: Vec<_> = dirs.iter().map(PathOp::watch_non_recursive).collect();
    let mut watched = dirs.len();
    while !ops.is_empty() {
        let Err(e) = w.update_paths(ops) else { break };
        not_watched(&e.source);
        if e.origin.is_none() {
            break;
        }
        watched -= 1;
        ops = e.remaining;
    }
    watched
}

fn not_watched(e: &notify::Error) {
    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if crate::helper::SERVING.load(Ordering::Relaxed) && !TOLD.swap(true, Ordering::Relaxed) {
        crate::helper::note_once(format!(
            "a folder is not watched, its changes show at the hourly rebuild (said once): {e}"
        ));
    }
}

/// The file watcher is kqueue, which needs an open descriptor per watched path, or illumos's
/// event ports (`ports`), which watch folders one by one.
const BY_FOLDER: bool = cfg!(any(
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "illumos",
    target_os = "solaris"
));
/// Folders watched at most under kqueue: each holds a descriptor of the system's file table
/// (an event port association costs kernel memory instead).
// ponytail: a fixed share of kern.maxfiles; past it the deepest folders wait for the hourly rebuild.
const WATCHED_FOLDERS: usize = 20_000;

/// How many folders to watch here: kqueue's descriptors count against this process's limit on
/// open files, which is raised to its hard limit first. OpenBSD allows 512 by default (1024 at
/// most) and NetBSD about a thousand: a watch per folder would leave none for reading files, so
/// a quarter of what is allowed stays free. Event ports need no descriptors.
fn watched_folders() -> usize {
    #[cfg(all(unix, not(any(target_os = "illumos", target_os = "solaris"))))]
    {
        // SAFETY: getrlimit and setrlimit read and write the struct they are given.
        let mut l = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) } == 0 {
            if l.rlim_cur < l.rlim_max {
                let raised = libc::rlimit {
                    rlim_cur: l.rlim_max,
                    rlim_max: l.rlim_max,
                };
                if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } == 0 {
                    l = raised;
                }
            }
            #[allow(clippy::unnecessary_cast)] // rlim_t is not u64 everywhere
            return folder_share(l.rlim_cur as u64);
        }
    }
    WATCHED_FOLDERS
}

/// The folders this index may watch: the process's budget is shared, so a second index in the
/// same process (as in tests) gets what the first left, not a budget of its own.
fn claim_folders() -> usize {
    folders_left().swap(0, Ordering::Relaxed)
}

fn folders_left() -> &'static std::sync::atomic::AtomicUsize {
    static LEFT: std::sync::OnceLock<std::sync::atomic::AtomicUsize> = std::sync::OnceLock::new();
    LEFT.get_or_init(|| std::sync::atomic::AtomicUsize::new(watched_folders()))
}

/// Three quarters of `open_files`, less 64 for the rest of the helper, at most `WATCHED_FOLDERS`.
#[cfg_attr(
    any(windows, target_os = "illumos", target_os = "solaris"),
    allow(dead_code)
)]
fn folder_share(open_files: u64) -> usize {
    (open_files.min(u32::MAX as u64) as usize / 4 * 3)
        .saturating_sub(64)
        .min(WATCHED_FOLDERS)
}

/// Whether `exclude` leaves out `path`, named `name`: an entry with a slash is a path and leaves
/// out its tree, a bare name leaves out every folder of that name. A running AppImage's own
/// mount in the temporary folder is always left out: it is the app, and gone when it quits. So is a
/// folder a copy or an extract fills under a passing name: one that is being listed cannot be renamed
/// on Windows, and it is read under its own name then.
fn excluded(exclude: &[String], path: &Path, name: &str) -> bool {
    exclude.iter().any(|e| {
        if e.contains(['/', '\\']) {
            path.starts_with(e)
        } else {
            e == name
        }
    }) || (name.starts_with(".mount_") && crate::machine::appimage_mount(path, true)) || crate::spill::ours(name, None)
}

/// Whether a walk of `roots` leaving out `exclude` reaches the folder `path`: a root, or below
/// one with no folder on the way left out (the root itself is walked whatever `exclude` says).
pub(crate) fn walk_reaches(roots: &[PathBuf], exclude: &[String], path: &Path) -> bool {
    roots.iter().any(|r| {
        path.starts_with(r)
            && path.ancestors().take_while(|a| a != r).all(|a| {
                !excluded(exclude, a, &a.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
            })
    })
}

/// The folders under `roots`, shallowest first, at most `max`, leaving out `exclude` and links.
fn folders_to_watch(roots: &[PathBuf], exclude: &[String], max: usize) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    let mut next: std::collections::VecDeque<PathBuf> =
        roots.iter().filter(|r| r.is_dir()).cloned().collect();
    while let Some(dir) = next.pop_front() {
        if out.len() >= max {
            break;
        }
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir())
                    && !excluded(exclude, &p, &e.file_name().to_string_lossy())
                {
                    next.push_back(p);
                }
            }
        }
        out.push(dir);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appimage_mounts_are_never_indexed() {
        assert!(excluded(
            &[],
            Path::new("/tmp/.mount_coxswaDnLNBP"),
            ".mount_coxswaDnLNBP"
        ));
        assert!(
            !excluded(&[], Path::new("/home/me/.mount_notes"), ".mount_notes"),
            "only in the temporary folder"
        );
        assert!(!excluded(&[], Path::new("/tmp/build"), "build"));
    }

    #[test]
    // FSEvents reports nothing for the temporary folders of GitHub's macOS runners, so this is not
    // run there; a real Mac is checked by hand (issue #222).
    #[cfg_attr(target_os = "macos", ignore)]
    fn a_folder_made_after_the_start_is_watched_too() {
        let d = std::env::temp_dir().join(format!("coxswain-ix-new-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("old")).unwrap();
        // FSEvents names /private/var for macOS's /var.
        let d = d.canonicalize().unwrap();
        let svc = Arc::new(Service {
            index: RwLock::default(),
            state: AtomicU8::new(State::Building as u8),
            listeners: Mutex::default(),
            stopped: AtomicBool::new(false),
            every_drive: false,
        });
        let s = svc.clone();
        let root = d.clone();
        std::thread::spawn(move || s.run(vec![root], vec![], None, true, None));
        let found = |q: &str| {
            let until = Instant::now() + crate::test_limit(Duration::from_secs(10));
            while Instant::now() < until {
                if svc.search(q, None, 10).total > 0 {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            false
        };
        while svc.state() != State::Ready {
            std::thread::sleep(Duration::from_millis(50));
        }
        // Right in the root, and below a watched folder.
        for top in ["made", "old/made"] {
            fs::create_dir_all(d.join(top)).unwrap();
            assert!(found("made"), "{top} itself");
            std::thread::sleep(Duration::from_millis(800));
            fs::create_dir_all(d.join(top).join("deeper")).unwrap();
            assert!(found("deeper"), "a folder in {top}");
            std::thread::sleep(Duration::from_millis(800));
            fs::write(d.join(top).join("deeper/note-in-new.txt"), "x").unwrap();
            assert!(found("note-in-new"), "a file in {top}/deeper");
            fs::remove_dir_all(d.join(top)).unwrap();
            let until = Instant::now() + crate::test_limit(Duration::from_secs(10));
            while svc.search("note-in-new", None, 10).total > 0 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn kqueue_watches_folders_only_shallowest_first() {
        let d = tree("kq");
        let all = folders_to_watch(
            std::slice::from_ref(&d),
            &[d.join("skip").to_string_lossy().into_owned(), "ui".into()],
            usize::MAX,
        );
        // Breadth first: the root, then docs and src in the order the disk lists them; skip by
        // its path and ui by its name are left out.
        assert_eq!(all.len(), 3);
        assert_eq!(all[0], d);
        assert!(all.contains(&d.join("docs")) && all.contains(&d.join("src")));
        assert_eq!(
            folders_to_watch(std::slice::from_ref(&d), &[], usize::MAX).last(),
            Some(&d.join("src/ui"))
        );
        assert_eq!(folders_to_watch(std::slice::from_ref(&d), &[], 2).len(), 2);
        fs::remove_dir_all(d).unwrap();
    }

    fn name_of(p: &Path) -> String {
        p.file_name().unwrap().to_string_lossy().into_owned()
    }

    fn tree(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-ix-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for f in [
            "src/main.rs",
            "src/lib.rs",
            "src/ui/App.svelte",
            "docs/README.md",
            "Cargo.toml",
            "skip/secret.rs",
            "Ærø.txt",
        ] {
            let p = d.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        }
        d
    }

    fn names(ix: &Index, q: &str) -> Vec<String> {
        let mut v: Vec<_> = ix
            .search(q, None, 100)
            .hits
            .into_iter()
            .map(|h| name_of(&h.path))
            .collect();
        v.sort();
        v
    }

    /// Two programs saving the same index file at once (an app on its own index beside the
    /// helper) each write a file of their own: what is left loads, as one of the two (#962).
    #[test]
    fn saves_at_once_leave_one_whole_index() {
        let d = tree("two-saves");
        let a = Index::build(std::slice::from_ref(&d), &[], None, None);
        let b = Index::build(std::slice::from_ref(&d), &["skip".into(), "docs".into()], None, None);
        assert_ne!(a.len(), b.len());
        let p = Path::new("cache/index.bin");
        let (one, two) = (crate::fs::passing(p), crate::fs::passing(p));
        assert!(one != two && one.to_string_lossy().contains(crate::spill::run()));
        let file = d.join("cache").join("index.bin");
        std::thread::scope(|s| {
            for ix in [&a, &b] {
                let file = &file;
                s.spawn(move || {
                    // On Windows a rename onto a file another rename just put there can be
                    // refused: what is promised is a whole index, not every save.
                    for _ in 0..20 {
                        let _ = ix.save(file);
                    }
                });
            }
        });
        let back = Index::load(&file).unwrap();
        assert!(back.len() == a.len() || back.len() == b.len());
        let left: Vec<_> = fs::read_dir(d.join("cache"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, ["index.bin"]);
        fs::remove_dir_all(d).unwrap();
    }

    /// A path kept elsewhere (a disk that is not plugged in) is matched as the index matches
    /// names: words, wildcards, endings, a path part, not, and case.
    #[test]
    fn a_kept_path_matches_as_a_name() {
        let p = Path::new("/media/BACKUP1/Papers/Tax 2024.PDF");
        let m = |q: &str| matcher(q).is_some_and(|f| f(p));
        assert!(m("tax") && m("tax 2024") && m("*.pdf") && m("ext:pdf") && m("papers/ tax"));
        assert!(!m("!tax") && !m("invoice") && !m("case: tax") && !m("folder:"));
        assert!(m("case: Tax") && m("file:"));
        assert!(matcher("  ").is_none());
    }

    /// A hit is a path as text: a file or folder whose name is none is left out, as it would lead
    /// to the one it looks like.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_name_that_is_no_text_is_no_hit() {
        let d = tree("odd-name");
        let odd = d.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"walrus\xff"));
        fs::create_dir(&odd).unwrap();
        fs::write(odd.join("walrus-in"), "").unwrap();
        fs::write(d.join("walrus"), "").unwrap();
        let ix = Index::build(std::slice::from_ref(&d), &[], None, None);
        assert_eq!(names(&ix, "walrus"), ["walrus"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn index_query_syntax() {
        let d = tree("q");
        let ix = Index::build(std::slice::from_ref(&d), &["skip".into()], None, None);
        assert_eq!(names(&ix, "main"), ["main.rs"]);
        assert_eq!(names(&ix, "MAIN"), ["main.rs"]);
        assert_eq!(names(&ix, "case: MAIN"), Vec::<String>::new());
        assert_eq!(names(&ix, "ext:rs"), ["lib.rs", "main.rs"]);
        assert_eq!(
            names(&ix, "ext:rs;toml"),
            ["Cargo.toml", "lib.rs", "main.rs"]
        );
        assert_eq!(names(&ix, "*.rs"), ["lib.rs", "main.rs"]);
        assert_eq!(names(&ix, "s !ui folder:"), ["docs", "src"]);
        assert_eq!(names(&ix, "main|readme"), ["README.md", "main.rs"]);
        assert_eq!(names(&ix, "src/ui app"), ["App.svelte"]);
        assert_eq!(names(&ix, "ærø"), ["Ærø.txt"]);
        assert_eq!(names(&ix, "secret"), Vec::<String>::new());
        let scoped: Vec<_> = ix
            .search("rs", Some(&d.join("src")), 10)
            .hits
            .into_iter()
            .map(|h| name_of(&h.path))
            .collect();
        assert_eq!(scoped.len(), 2);
        assert_eq!(ix.search("rs", None, 1).total, 2);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_name_that_is_the_whole_query_comes_first() {
        let d = std::env::temp_dir().join(format!("coxswain-ix-exact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for (i, f) in ["a/zebra-notes.txt", "b/zebra.tar", "c/old-zebra", "z/Zebra"]
            .iter()
            .enumerate()
        {
            let p = d.join(format!("{i}{f}"));
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let ix = Index::build(std::slice::from_ref(&d), &[], None, None);
        for q in ["zebra", "ZEBRA"] {
            let r = ix.search(q, None, 1);
            assert_eq!(
                (r.total, name_of(&r.hits[0].path)),
                (4, "Zebra".into()),
                "{q}"
            );
        }
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn ranking_keeps_the_index_order_within_each_bucket() {
        let d = std::env::temp_dir().join(format!("coxswain-ix-order-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for f in [
            "a/x/kiwi",
            "a/kiwi-1",
            "b/kiwi-2",
            "home/kiwi-3",
            "home/y/kiwi",
            "c/kiwi-4",
        ] {
            let p = d.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let mut ix = Index::build(std::slice::from_ref(&d), &[], None, None);
        ix.home = ix.find_dir(&d.join("home")).map(|(id, _)| id);
        // The index's own order: every match by node id.
        let all: Vec<PathBuf> = (0..ix.nodes.len() as u32)
            .filter(|&id| ix.name(id).starts_with(b"kiwi"))
            .filter_map(|id| ix.path(id))
            .collect();
        let at_home = |p: &PathBuf| p.starts_with(d.join("home"));
        let exact = |p: &PathBuf| name_of(p) == "kiwi";
        let mut want = vec![];
        for (e, h) in [(true, true), (true, false), (false, true), (false, false)] {
            want.extend(
                all.iter()
                    .filter(|p| exact(p) == e && at_home(p) == h)
                    .cloned(),
            );
        }
        let got: Vec<PathBuf> = ix
            .search("kiwi", None, 100)
            .hits
            .into_iter()
            .map(|h| h.path)
            .collect();
        assert_eq!(got, want);
        assert_eq!(name_of(&got[0]), "kiwi");
        assert!(at_home(&got[0]) && !at_home(&got[1]) && at_home(&got[2]));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn index_refresh_and_persist() {
        let d = tree("r");
        let mut ix = Index::build(std::slice::from_ref(&d), &[], None, None);
        fs::remove_file(d.join("src/lib.rs")).unwrap();
        fs::remove_dir_all(d.join("docs")).unwrap();
        fs::create_dir_all(d.join("src/new/deep")).unwrap();
        fs::write(d.join("src/new/deep/fresh.rs"), "").unwrap();
        // A folder an extract fills is not opened under its passing name.
        let passing = d.join(".out.coxswain-tmp-77-0-1f/out");
        fs::create_dir_all(&passing).unwrap();
        fs::write(passing.join("passing.rs"), "").unwrap();
        ix.refresh(&[d.join("src"), d.clone()].into_iter().collect());
        assert_eq!(names(&ix, "ext:rs"), ["fresh.rs", "main.rs", "secret.rs"]);
        fs::rename(&passing, d.join("out")).unwrap();
        ix.refresh(&[d.clone()].into_iter().collect());
        assert_eq!(names(&ix, "passing"), ["passing.rs"]);
        fs::remove_dir_all(d.join("out")).unwrap();
        ix.refresh(&[d.clone()].into_iter().collect());
        assert_eq!(names(&ix, "readme"), Vec::<String>::new());
        assert!(!ix.stale());
        // Written again and again (an archive edited): the entries left behind add up.
        for _ in 0..3 {
            fs::write(d.join("src/new/deep/fresh.rs"), "").unwrap();
            fs::remove_file(d.join("src/new/deep/fresh.rs")).unwrap();
            ix.refresh(&[d.join("src/new/deep")].into_iter().collect());
            fs::write(d.join("src/new/deep/fresh.rs"), "").unwrap();
            ix.refresh(&[d.join("src/new/deep")].into_iter().collect());
        }
        assert!(ix.stale(), "{} of {} gone", ix.gone, ix.nodes.len());
        // The new directory is findable for later events.
        fs::write(d.join("src/new/deep/later.rs"), "").unwrap();
        ix.refresh(&[d.join("src/new/deep")].into_iter().collect());
        assert_eq!(names(&ix, "later"), ["later.rs"]);

        let file = d.join("ix.bin");
        ix.save(&file).unwrap();
        let back = Index::load(&file).unwrap();
        assert_eq!(names(&back, "ext:rs"), names(&ix, "ext:rs"));
        assert_eq!(back.len(), ix.len());
        // A damaged cache is an error, never a crash: a node whose parent comes after it (a
        // parent past the end), and one whose name lies outside the buffer.
        let good = fs::read(&file).unwrap();
        let at = 8
            + 4
            + (good[8..12]
                .iter()
                .rev()
                .fold(0usize, |a, &b| a << 8 | b as usize))
            + 4;
        let excl = u32::from_le_bytes(good[at - 4..at].try_into().unwrap()) as usize;
        let nodes_at = at + excl + 8 + 12;
        // The first node's name not at the buffer's start: a search's hit before it would find
        // no node (#1804).
        for (off, bytes) in [
            (nodes_at, (u32::MAX - 1).to_le_bytes()),
            (nodes_at + 4, u32::MAX.to_le_bytes()),
            (nodes_at - 12 + 4, 1u32.to_le_bytes()),
        ] {
            let mut bad = good.clone();
            bad[off..off + 4].copy_from_slice(&bytes);
            fs::write(&file, &bad).unwrap();
            assert!(Index::load(&file).is_err());
        }
        // Longer than its header says, or shorter, or a header that claims more than the file
        // holds: refused before it is read whole (#1804).
        let mut long = good.clone();
        long.extend_from_slice(&[0; 64]);
        let mut claims = MAGIC.to_vec();
        claims.extend_from_slice(&u32::MAX.to_le_bytes());
        claims.extend_from_slice(&[0; 64]);
        let names_end = good.len() - 16 - 4 - 20 * ix.stamps.len();
        for bad in [long, good[..names_end - 1].to_vec(), claims] {
            fs::write(&file, &bad).unwrap();
            assert!(Index::load(&file).is_err());
        }
        // An index of before, which ends after its names or its archives, is still read.
        for end in [names_end, good.len() - 16] {
            fs::write(&file, &good[..end]).unwrap();
            assert_eq!(Index::load(&file).unwrap().len(), ix.len());
        }
        fs::remove_dir_all(d).unwrap();
    }

    /// An index file of `n` folders named `name` (one letter or `.nosearch`), each in the one
    /// before, the first an archive.
    fn chain(n: u32, name: &str) -> Vec<u8> {
        let step = name.len() as u32 + 1;
        let mut b = MAGIC.to_vec();
        for s in ["/r", ""] {
            b.extend_from_slice(&(s.len() as u32).to_le_bytes());
            b.extend_from_slice(s.as_bytes());
        }
        b.extend_from_slice(&n.to_le_bytes());
        b.extend_from_slice(&(n * step).to_le_bytes());
        for i in 0..n {
            b.extend_from_slice(&(if i == 0 { NONE } else { i - 1 }).to_le_bytes());
            b.extend_from_slice(&(i * step).to_le_bytes());
            b.extend_from_slice(&(step as u16 - 1).to_le_bytes());
            b.extend_from_slice(&[if i == 0 { DIR | ARC } else { DIR }, 0]);
        }
        for _ in 0..n {
            b.extend_from_slice(name.as_bytes());
            b.push(0);
        }
        b
    }

    /// What lies inside an archive is counted in one pass, not by walking up from every entry:
    /// a deep chain of folders costs no more than its length (#1804).
    #[test]
    fn facts_of_a_deep_index_cost_its_length() {
        let d = std::env::temp_dir().join(format!("coxswain-ix-deep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let (short, long) = (d.join("short.bin"), d.join("long.bin"));
        // Plain names, and every one `.nosearch`, whose folders are named by their paths.
        for name in ["a", ".nosearch"] {
            fs::write(&short, chain(10_000, name)).unwrap();
            fs::write(&long, chain(80_000, name)).unwrap();
            let f = Index::facts(&short).unwrap();
            assert_eq!((f.archives, f.inside, f.folders), (1, 9_999, 9_999));
            assert!(f.nosearch.len() <= NOSEARCH_MOST);
            crate::assert_costs_at_most(
                20,
                || drop(Index::facts(&short).unwrap()),
                || drop(Index::facts(&long).unwrap()),
            );
        }
        // Names but no node to hold them.
        let mut empty = chain(0, "a");
        let at = empty.len() - 4;
        empty[at..].copy_from_slice(&4u32.to_le_bytes());
        empty.extend_from_slice(b"abc\0");
        fs::write(&short, &empty).unwrap();
        assert!(Index::load(&short).is_err());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn index_looks_inside_archives_and_follows_their_changes() {
        let d = std::env::temp_dir().join(format!("coxswain-ix-arc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let home = d.join("home");
        for (f, text) in [
            ("src/main.rs", "fn main() {}"),
            ("src/ui/App.svelte", "<p/>"),
            ("docs/notes.txt", "notes"),
            ("launch.rs", ""),
            ("secret-plan.txt", "x"),
        ] {
            fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            fs::write(d.join(f), text).unwrap();
        }
        fs::create_dir_all(&home).unwrap();
        let (tgz, zip, seven) = (
            home.join("website.tar.gz"),
            home.join("docs.zip"),
            home.join("locked.7z"),
        );
        crate::archive::create(&tgz, &[d.join("src")]).unwrap();
        crate::archive::create(&zip, &[d.join("docs")]).unwrap();
        // A 7z whose names are locked too. Its password, given in this run, is not used.
        let mut w = sevenz_rust2::ArchiveWriter::create(&seven).unwrap();
        w.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new(sevenz_rust2::Password::from(
                "hunter2",
            ))
            .into(),
            sevenz_rust2::EncoderMethod::LZMA2.into(),
        ]);
        w.push_archive_entry(
            sevenz_rust2::ArchiveEntry::from_path(
                d.join("secret-plan.txt"),
                "secret-plan.txt".into(),
            ),
            Some(fs::File::open(d.join("secret-plan.txt")).unwrap()),
        )
        .unwrap();
        w.finish().unwrap();
        crate::archive::remember(&seven, "hunter2");

        let paths = |ix: &Index, q: &str, scope: Option<&Path>| {
            let mut v: Vec<PathBuf> = ix
                .search(q, scope, 100)
                .hits
                .into_iter()
                .map(|h| h.path)
                .collect();
            v.sort();
            v
        };
        // Hidden folders, like the others whose text is not read, are not looked into.
        fs::create_dir_all(home.join(".cache")).unwrap();
        crate::archive::create(&home.join(".cache/old.zip"), &[d.join("launch.rs")]).unwrap();
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let mut ix = Index::build(std::slice::from_ref(&home), &[], Some(&cfg), None);
        assert_eq!(paths(&ix, "launch", None), Vec::<PathBuf>::new());
        assert_eq!(
            paths(&ix, "main.rs", None),
            [tgz.join("src").join("main.rs")]
        );
        assert!(
            ix.search("ui", None, 10)
                .hits
                .iter()
                .any(|h| h.is_dir && h.path == tgz.join("src").join("ui")),
            "a folder only named in paths is one"
        );
        assert_eq!(
            paths(&ix, "secret", None),
            Vec::<PathBuf>::new(),
            "a locked 7z keeps its names"
        );
        assert_eq!(
            paths(&ix, "website", None),
            std::slice::from_ref(&tgz),
            "an archive is still a file"
        );
        // In this folder: the folder an archive is in, and a folder inside one.
        assert_eq!(
            paths(&ix, "svelte", Some(&home)),
            [tgz.join("src").join("ui").join("App.svelte")]
        );
        assert_eq!(paths(&ix, "svelte", Some(&tgz.join("src"))).len(), 1);
        assert_eq!(paths(&ix, "notes", Some(&tgz)), Vec::<PathBuf>::new());
        assert_eq!(
            paths(
                &Index::build(std::slice::from_ref(&home), &[], None, None),
                "main",
                None
            ),
            Vec::<PathBuf>::new(),
            "switched off"
        );
        let elsewhere = SearchConfig {
            text_roots: vec![d.join("src")],
            ..SearchConfig::default()
        };
        assert_eq!(
            paths(
                &Index::build(std::slice::from_ref(&home), &[], Some(&elsewhere), None),
                "main",
                None
            ),
            Vec::<PathBuf>::new(),
            "not a folder read"
        );

        // Changed by Coxswain: a file in, a folder out, one renamed. The watcher's folder is read again.
        crate::archive::add(&tgz, &[("src/launch.rs".into(), d.join("launch.rs"))], None).unwrap();
        crate::archive::remove(&tgz, &["src/ui".into()], None).unwrap();
        crate::archive::rename_in(&zip, "docs/notes.txt", "docs/minutes.txt", None).unwrap();
        ix.refresh(&[home.clone()].into_iter().collect());
        assert_eq!(
            paths(&ix, "ext:rs", None),
            [
                tgz.join("src").join("launch.rs"),
                tgz.join("src").join("main.rs")
            ]
        );
        assert_eq!(
            (paths(&ix, "svelte", None), paths(&ix, "notes", None)),
            (vec![], vec![])
        );
        assert_eq!(
            paths(&ix, "minutes", Some(&zip.join("docs"))),
            [zip.join("docs").join("minutes.txt")]
        );
        // Changed by anything else: written anew.
        fs::remove_file(&zip).unwrap();
        crate::archive::create(&zip, &[d.join("launch.rs")]).unwrap();
        ix.refresh(&[home.clone()].into_iter().collect());
        assert_eq!(paths(&ix, "minutes", None), Vec::<PathBuf>::new());
        assert_eq!(paths(&ix, "launch", Some(&zip)), [zip.join("launch.rs")]);

        // Saved and loaded with what it knows of each archive: a rebuild takes the entries of an
        // archive that has not changed from it, without reading the archive.
        let file = d.join("ix.bin");
        ix.save(&file).unwrap();
        let back = Index::load(&file).unwrap();
        assert_eq!(paths(&back, "ext:rs", None), paths(&ix, "ext:rs", None));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tgz, fs::Permissions::from_mode(0o000)).unwrap();
            if fs::File::open(&tgz).is_err() {
                assert_eq!(
                    paths(
                        &Index::build(std::slice::from_ref(&home), &[], Some(&cfg), Some(&back)),
                        "main",
                        None
                    ),
                    [tgz.join("src").join("main.rs")]
                );
                assert_eq!(
                    paths(
                        &Index::build(std::slice::from_ref(&home), &[], Some(&cfg), None),
                        "main",
                        None
                    ),
                    Vec::<PathBuf>::new()
                );
            }
            fs::set_permissions(&tgz, fs::Permissions::from_mode(0o644)).unwrap();
        }
        // Caches and build output are not looked into, even with `text_exclude` emptied, nor
        // a folder read that is one; everywhere, every archive is.
        fs::write(d.join("cached.rs"), "").unwrap();
        for dir in [".cache", "app/target", "app/node_modules/x"] {
            fs::create_dir_all(home.join(dir)).unwrap();
            crate::archive::create(&home.join(dir).join("a.zip"), &[d.join("cached.rs")]).unwrap();
        }
        let bare = SearchConfig {
            text_exclude: vec![],
            ..cfg.clone()
        };
        assert_eq!(
            paths(
                &Index::build(std::slice::from_ref(&home), &[], Some(&bare), None),
                "cached",
                None
            ),
            Vec::<PathBuf>::new()
        );
        let cache_read = SearchConfig {
            text_roots: vec![home.join("app/target")],
            ..bare.clone()
        };
        assert_eq!(
            paths(
                &Index::build(std::slice::from_ref(&home), &[], Some(&cache_read), None),
                "cached",
                None
            ),
            Vec::<PathBuf>::new()
        );
        let everywhere = SearchConfig {
            archives_everywhere: true,
            text_roots: vec![d.join("src")],
            ..cfg.clone()
        };
        let mut all = Index::build(std::slice::from_ref(&home), &[], Some(&everywhere), None);
        let want: Vec<PathBuf> = [".cache", "app/node_modules/x", "app/target"]
            .iter()
            .map(|dir| home.join(dir).join("a.zip").join("cached.rs"))
            .collect();
        assert_eq!(paths(&all, "cached", None), want);
        fs::create_dir_all(home.join(".m2")).unwrap();
        crate::archive::create(&home.join(".m2/b.zip"), &[d.join("cached.rs")]).unwrap();
        all.refresh(&[home.clone()].into_iter().collect());
        assert_eq!(
            paths(&all, "cached", Some(&home.join(".m2"))),
            [home.join(".m2/b.zip/cached.rs")],
            "and follows their changes"
        );
        crate::archive::forget(&seven);
        fs::remove_dir_all(d).unwrap();
    }

    /// On a Mac the name index lists the folders in ~/Library but opens none of other apps' data.
    #[cfg(target_os = "macos")]
    #[test]
    fn index_leaves_other_apps_data_alone() {
        // The test home's ~/Library, filled as a Mac's is.
        let lib = crate::dirs::home_dir().unwrap().join("Library");
        for d in ["Containers/com.x/Data", "Caches/app/blobs", "Mail/V10/box", "CloudStorage/a/b"] {
            fs::create_dir_all(lib.join(d)).unwrap();
        }
        let ix = Index::build(std::slice::from_ref(&lib), &[], None, None);
        assert!(ix.len() > 1, "~/Library is listed");
        for id in 0..ix.nodes.len() as u32 {
            let Some(rest) = ix
                .path(id)
                .and_then(|p| p.strip_prefix(&lib).ok().map(Path::to_path_buf))
            else {
                continue;
            };
            let cloud = rest.components().next().is_some_and(|c| {
                c.as_os_str() == "CloudStorage" || c.as_os_str() == "Mobile Documents"
            });
            assert!(
                rest.components().count() <= 1 || cloud,
                "{}",
                rest.display()
            );
        }
    }

    /// A tree thousands of folders deep is walked whole without overflowing a thread's stack:
    /// below `sizes::DEEP` levels one thread goes on alone.
    #[test]
    fn index_walks_a_very_deep_tree() {
        let d = crate::fs::Scratch::named("index-deep");
        // As deep as the system's longest path allows, up to 1500 levels (illumos and the Macs
        // stop near 500, Windows far sooner).
        let mut at = d.to_path_buf();
        let mut deep = 0;
        while deep < 1500 && fs::create_dir(at.join("d")).is_ok() {
            at.push("d");
            deep += 1;
        }
        let ix = Index::build(&[d.to_path_buf()], &[], None, None);
        assert!(ix.len() > deep, "{} of {deep}", ix.len());
    }

    #[test]
    fn index_leaves_descriptors_free_under_kqueue() {
        assert_eq!(
            folder_share(512),
            320,
            "OpenBSD's default: room left for reading files"
        );
        assert_eq!(folder_share(1024), 704);
        assert_eq!(folder_share(64), 0);
        assert_eq!(folder_share(1 << 20), WATCHED_FOLDERS);
        assert_eq!(folder_share(u64::MAX), WATCHED_FOLDERS, "unlimited");
        assert!(watched_folders() <= WATCHED_FOLDERS);
    }

    #[test]
    fn index_glob() {
        assert!(glob(b"*.rs", b"main.rs"));
        assert!(glob(b"m?in*", b"main.rs"));
        assert!(!glob(b"*.rs", b"main.rsx"));
        assert!(glob(b"*a*b*", b"xxaxxbxx"));
        // On chars, `?` is one character, whatever its length in bytes.
        let chars = |s: &str| s.chars().collect::<Vec<_>>();
        assert!(glob(&chars("?.txt"), &chars("é.txt")));
        assert!(!glob(b"?.txt", "é.txt".as_bytes()));
    }
}
