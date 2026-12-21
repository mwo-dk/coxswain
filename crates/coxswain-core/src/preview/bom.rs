//! A CycloneDX BOM on the blocks (`docs/plugins/interactive.md`, row 29): the rated tree by
//! parent and range, the sunburst as a picture whose arcs can be picked, the details of what was
//! picked as fields, its JSON as text, the filters as buttons, the grouping as a choice, and a
//! compare with an older version by `pick-file`. Reading and rating are [`crate::bom`]'s, as
//! before: the file is read once, at most [`crate::bom::MAX_SIZE`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{
    Arena, Block, Button, Count, Error, Event, Files, Kind, Next, Offer, PictureSource, Preview,
    Region, Role, Source, Span, Target, Want,
};
use crate::bom::assess::{Reason, Unresolved};
use crate::bom::diff::{self, Change, Diff};
use crate::bom::policy::{Family, Param, policy};
use crate::bom::status::Color;
use crate::bom::view::{self as bv, Arc, Filter, Loaded};
use crate::bom::{self, EdgeKind, NodeKind, Status, TreeMode, tree};
use crate::{t, tn};

/// The statuses the buttons 1 to 7 filter by, worst first.
const STATUSES: [Status; 7] = [
    Status::Broken,
    Status::Disallowed,
    Status::Deprecated,
    Status::Unknown,
    Status::Acceptable,
    Status::Safe,
    Status::NotRated,
];
/// The kind chips, each shown when the BOM has one.
const KINDS: [NodeKind; 5] = [
    NodeKind::Algorithm,
    NodeKind::Certificate,
    NodeKind::Protocol,
    NodeKind::Material,
    NodeKind::Component,
];
/// The family chips, each shown when the BOM has one.
const FAMILIES: [Family; 6] = [
    Family::Signature,
    Family::Asymmetric,
    Family::Kem,
    Family::Symmetric,
    Family::Hash,
    Family::Mac,
];
/// The kinds of change the compare can keep, as the buttons name them.
const CHANGES: [&str; 4] = ["risk", "added", "worsened", "improved"];
/// The sunburst's size in pixels.
const SUN: u32 = 480;
/// The most arcs of the sunburst that can be picked (a view sends at most 2,000 regions): the
/// inner rings first.
const MOST_REGIONS: usize = 1500;
/// The most of a node's JSON shown, as the desktop app showed it.
const RAW_LIMIT: usize = 64 * 1024;
/// The most problems of the file listed.
const MOST_ISSUES: usize = 200;
/// The most removed assets listed.
const MOST_REMOVED: usize = 500;

/// Block ids, added to the session's base (an embedded BOM has its own).
const SPLIT: u32 = 1;
const BUTTONS: u32 = 2;
const MODE: u32 = 3;
const COMPARE: u32 = 4;
const MAIN: u32 = 5;
const TREE: u32 = 6;
const SUNBURST: u32 = 7;
const DETAILS: u32 = 8;
const FIELDS: u32 = 9;
const RAW: u32 = 10;
const RATINGS: u32 = 11;
const CHANGED: u32 = 12;
const LINKS: u32 = 13;
const DETAIL_SPLIT: u32 = 14;
const CRUMBS: u32 = 15;
const SUN_SPLIT: u32 = 16;
const KIND_CHIPS: u32 = 17;
const BESIDE: u32 = 18;

/// Lines of runs, each in its role.
type DetailLines = Vec<Vec<(String, Role)>>;

struct Compared {
    name: String,
    /// The session's file number of the older version.
    file: u32,
    result: Result<Diff, String>,
}

/// What `fetch` got ready for `chunk`.
enum Got {
    None,
    Nodes(Vec<u32>),
    Tile(Vec<u8>),
    Lines(std::ops::Range<usize>),
    /// Lines of the details, in roles.
    Details(Vec<Vec<(String, Role)>>),
}

/// One BOM open.
pub struct BomPreview {
    path: PathBuf,
    files: Files,
    l: Loaded,
    /// Per tree node: its name as shown, and what the search looks in.
    labels: Vec<String>,
    search: Vec<String>,
    filter: Filter,
    /// How many nodes of each of `KINDS`, and how many assets of each of `FAMILIES`: the chips'
    /// counts, made with the tree.
    kinds: [usize; 5],
    families: [usize; 6],
    hide: bool,
    /// The kinds of change kept (`CHANGES`).
    changes: HashSet<&'static str>,
    compare: Option<Compared>,
    removed: bool,
    matches: Vec<bool>,
    keep: Vec<bool>,
    selected: u32,
    zoom: u32,
    arcs: Vec<Arc>,
    /// Assets beneath each tree node, as the sunburst counts them.
    leaves: Vec<f64>,
    /// The arcs that can be picked, by region.
    regions: Vec<usize>,
    /// The selected node's JSON, line by line.
    raw: Vec<String>,
    /// The tree's revision: filters, grouping or compare changed.
    revision: u32,
    /// The sunburst's: those, the zoom or the selection changed.
    sun_revision: u32,
    /// The JSON's: the selection changed.
    raw_revision: u32,
    /// Bumped when the tree should open `opened` and put its cursor on the selected node.
    reveal: u32,
    /// The nodes open when the tree is laid out: its first two levels.
    opened: Vec<u32>,
    /// What the next reveal opens.
    to_open: Vec<u32>,
    /// Added to every block id.
    base: u32,
    /// Shown from a provenance file: a button goes back to it.
    pub(super) back: bool,
    /// Wide enough for the details beside the tree (`provenance::wide`).
    pub(super) wide: bool,
    got: Got,
    /// The details' lines, made once per revision of the details' block (they look on the
    /// disk for each place a node is found in).
    detail_cache: std::cell::RefCell<Option<((u32, u32), DetailLines)>>,
    /// How many times the details were made.
    #[cfg(test)]
    details_made: std::cell::Cell<u32>,
}

impl BomPreview {
    /// Opens the BOM at file 0 of `files`.
    pub fn open(files: Files) -> Result<BomPreview, Error> {
        let Some(Source::Path(path)) = files.source(0) else {
            return Err(Error::Failed("no file".into()));
        };
        Self::open_path(&path, files, 0)
    }

    /// Opens the BOM at `path`, its blocks numbered from `base`.
    pub(super) fn open_path(path: &Path, files: Files, base: u32) -> Result<BomPreview, Error> {
        let l = Loaded::open(path, None).map_err(|e| Error::Failed(e.to_string()))?;
        let mut b = BomPreview {
            path: path.to_path_buf(),
            files,
            l,
            labels: vec![],
            search: vec![],
            filter: Filter::default(),
            kinds: [0; 5],
            families: [0; 6],
            hide: false,
            changes: HashSet::new(),
            compare: None,
            removed: false,
            matches: vec![],
            keep: vec![],
            selected: 0,
            zoom: 0,
            arcs: vec![],
            leaves: vec![],
            regions: vec![],
            raw: vec![],
            revision: 0,
            sun_revision: 0,
            raw_revision: 0,
            base,
            reveal: 0,
            opened: vec![],
            to_open: vec![],
            back: false,
            wide: false,
            got: Got::None,
            detail_cache: std::cell::RefCell::new(None),
            #[cfg(test)]
            details_made: std::cell::Cell::new(0),
        };
        b.laid_out();
        Ok(b)
    }

    /// After the tree changed (a new grouping): names, filters, the root selected.
    fn laid_out(&mut self) {
        let n = self.l.tree.len() as u32;
        self.labels = (0..n).map(|i| self.label(i)).collect();
        self.search = (0..n)
            .map(|i| {
                format!(
                    "{}\n{}",
                    self.l.search_text(i),
                    self.labels[i as usize].to_lowercase()
                )
            })
            .collect();
        // The chips' counts, as the desktop app's chips had them: kinds of every node but the
        // groups and the root, families of the assets.
        (self.kinds, self.families) = ([0; 5], [0; 6]);
        for i in 1..n {
            let node = self.l.node(i);
            if let Some(k) = KINDS.iter().position(|&k| k == node.kind) {
                self.kinds[k] += 1;
            }
            if bv::is_crypto(node.kind) {
                for f in self.l.families(i) {
                    if let Some(k) = FAMILIES.iter().position(|&x| x == f) {
                        self.families[k] += 1;
                    }
                }
            }
        }
        self.zoom = 0;
        self.select(0);
        self.refresh();
        // The first two levels open, unless that makes a long list (as the views had it).
        let kids = &self.l.tree.children[0];
        let second: usize = kids.len()
            + kids
                .iter()
                .map(|&c| self.l.tree.children[c as usize].len().min(500))
                .sum::<usize>();
        self.opened = if second <= 1000 {
            std::iter::once(0).chain(kids.iter().copied()).collect()
        } else {
            vec![0]
        };
        self.to_open = self.opened.clone();
    }

    fn label(&self, i: u32) -> String {
        if let Some((kind, alg)) = self.l.key_of(i) {
            let key = format!("bom.material.{kind}");
            let name = t!(&key);
            let name = if name == key {
                t!("bom.material.key")
            } else {
                name
            };
            return t!("bom.key_of", "type" => name, "algorithm" => alg);
        }
        if let Some(k) = self.l.group_kind(i) {
            return t!(&format!("bom.kind.{}", kind_key(k)));
        }
        self.l.node(i).label.clone()
    }

    fn change(&self, i: u32) -> Change {
        match &self.compare {
            Some(Compared { result: Ok(d), .. }) => {
                d.change.get(i as usize).copied().unwrap_or_default()
            }
            _ => Change::Unchanged,
        }
    }

    fn filtering(&self) -> bool {
        self.filter.is_active() || !self.changes.is_empty()
    }

    fn hiding(&self) -> bool {
        self.hide && self.filtering()
    }

    /// Whether a change is one the compare keeps: as the desktop app had it, a new risk is
    /// anything worse, or added and not green.
    fn change_kept(&self, i: u32) -> bool {
        let c = self.change(i);
        let name = match c {
            Change::Unchanged => return false,
            Change::Added => "added",
            Change::Improved => "improved",
            Change::Worsened => "worsened",
        };
        self.changes.contains(name)
            || (self.changes.contains("risk")
                && (c == Change::Worsened
                    || (c == Change::Added && self.l.status(i).color() != Color::Green)))
    }

    /// Filters again: what matches, what stays, and new revisions.
    fn refresh(&mut self) {
        let (mut matches, mut keep) = bv::mask(&self.l, &self.filter, &self.search);
        if !self.changes.is_empty() {
            for (i, m) in matches.iter_mut().enumerate() {
                *m = *m && self.change_kept(i as u32);
            }
            keep = matches.clone();
            for &i in self.l.tree.order.iter().rev() {
                if keep[i as usize]
                    && let Some(p) = self.l.tree.parent[i as usize]
                {
                    keep[p as usize] = true;
                }
            }
        }
        (self.matches, self.keep) = (matches, keep);
        self.revision += 1;
        // A new revision starts the app's tree afresh: its first levels open again, and the way
        // to the selected node.
        self.to_open = self.opened.clone();
        self.to_open.extend(self.ancestors(self.selected));
        self.reveal += 1;
        self.drawn();
    }

    /// The sunburst again, for a new zoom, selection or filter.
    fn drawn(&mut self) {
        self.leaves = bv::leaf_counts(&self.l.tree, self.hiding().then_some(self.keep.as_slice()));
        self.arcs = bv::sunburst(&self.l, &self.leaves, self.zoom, bv::RINGS, bv::MIN_ANGLE);
        // Every arc can be picked, the thin ones merged into "n more" too (they zoom into what
        // they sit in).
        let mut picked: Vec<usize> = (0..self.arcs.len()).collect();
        picked.sort_by_key(|&k| (self.arcs[k].depth, (self.arcs[k].a0 * 1000.0) as i64));
        picked.truncate(MOST_REGIONS);
        self.regions = picked;
        self.sun_revision += 1;
    }

    fn select(&mut self, i: u32) {
        self.selected = i;
        let raw = &self.l.node(i).raw;
        self.raw = if raw.is_null() {
            vec![]
        } else {
            let mut s = serde_json::to_string_pretty(raw).unwrap_or_default();
            if s.len() > RAW_LIMIT {
                let mut cut = RAW_LIMIT;
                while !s.is_char_boundary(cut) {
                    cut -= 1;
                }
                s.truncate(cut);
                s.push_str("\n…");
            }
            s.lines().map(str::to_string).collect()
        };
        self.raw_revision += 1;
        self.sun_revision += 1;
    }

    /// The children a tree node shows: those that stay when hiding.
    fn children(&self, i: u32) -> Vec<u32> {
        self.l.tree.children[i as usize]
            .iter()
            .copied()
            .filter(|&c| !self.hiding() || self.keep[c as usize])
            .collect()
    }

    fn set_mode(&mut self, mode: TreeMode) {
        let key = self.l.node(self.selected).key.clone();
        let old = self.compare.take();
        self.l = Loaded::new(self.l.bom.clone(), Some(mode));
        self.laid_out();
        if let Some(i) = (0..self.l.tree.len() as u32).find(|&i| self.l.node(i).key == key) {
            self.select(i);
        }
        // A compare is by tree node, so it is made again for the new tree.
        if let Some(c) = old {
            self.compare_with(c.file);
        }
        self.refresh();
    }

    /// Compares with file `n` of the session, the older version.
    fn compare_with(&mut self, n: u32) {
        let Some(Source::Path(old)) = self.files.source(n) else {
            return;
        };
        let name = compared_name(&old, &self.path);
        let result = if crate::cloud::unasked(&old) {
            Err(format!("{}: {}", old.display(), t!("cloud.online_only")))
        } else {
            Loaded::open(&old, Some(self.l.mode))
                .map_err(|e| e.to_string())
                .map(|before| diff::diff(&before.side(), &self.l.side()))
        };
        self.compare = Some(Compared {
            name,
            file: n,
            result,
        });
    }

    fn stop_compare(&mut self) {
        self.compare = None;
        self.changes.clear();
        self.removed = false;
    }

    fn id(&self, n: u32) -> u32 {
        self.base + n
    }

    fn counts(&self) -> [usize; 7] {
        let mut by = [0; 7];
        for i in 0..self.l.bom.nodes.len() as u32 {
            if bv::is_crypto(self.l.node(i).kind) {
                let s = self.l.status(i);
                if let Some(k) = STATUSES.iter().position(|&x| x == s) {
                    by[k] += 1;
                }
            }
        }
        by
    }

    /// One reason, in words (the catalogue's keys, as both apps had them).
    fn why(&self, r: &Reason) -> String {
        let name = |i: &u32| self.labels.get(*i as usize).cloned().unwrap_or_default();
        match r {
            Reason::Rule { params, evaluation } => {
                let p = policy();
                let algorithm = p
                    .algorithm(&params.algorithm_id)
                    .map_or_else(|| params.algorithm_id.clone(), |a| a.name.clone());
                if !evaluation.missing.is_empty() {
                    let what: Vec<String> = evaluation
                        .missing
                        .iter()
                        .map(|m| t!(&format!("bom.missing.{}", param_key(*m))))
                        .collect();
                    return t!("bom.why.missing", "algorithm" => algorithm, "what" => what.join(", "));
                }
                let mut parts = vec![];
                if let Some(b) = params.key_bits {
                    parts.push(t!("bom.why.key_bits", "bits" => b));
                }
                if let Some(b) = params.security_bits {
                    parts.push(t!("bom.why.security_bits", "bits" => b));
                }
                if let Some(s) = &params.param_set {
                    parts.push(t!("bom.why.param_set", "set" => s));
                }
                let algorithm = if parts.is_empty() {
                    algorithm
                } else {
                    format!("{algorithm} ({})", parts.join(", "))
                };
                t!("bom.why.rule", "algorithm" => algorithm, "status" => word(evaluation.status))
            }
            Reason::NotRated { primitive: Some(p) } => {
                t!("bom.why.not_rated_primitive", "primitive" => p)
            }
            Reason::NotRated { primitive: None } => t!("bom.why.not_rated"),
            Reason::Unresolved { why } => t!(match why {
                Unresolved::UnknownAlgorithm => "bom.why.unknown-algorithm",
                Unresolved::KeyNamesNoAlgorithm => "bom.why.key-names-no-algorithm",
                Unresolved::NoCertificateFacts => "bom.why.no-certificate-facts",
                Unresolved::NoCipherSuites => "bom.why.no-cipher-suites",
            }),
            Reason::Inherited { node, status } => {
                t!("bom.why.inherited", "name" => name(node), "status" => word(*status))
            }
            Reason::Reference { edge, node, status } => {
                let key = match edge {
                    EdgeKind::SignedWith => "bom.why.signedWith",
                    EdgeKind::HasKey => "bom.why.hasKey",
                    _ => "bom.why.uses",
                };
                t!(key, "name" => name(node), "status" => word(*status))
            }
            Reason::Lifecycle { days_left, .. } if *days_left < 0 => {
                tn!("bom.why.expired", -days_left)
            }
            Reason::Lifecycle { days_left, .. } => tn!("bom.why.expires", *days_left),
            Reason::Rollup { node, status } => {
                t!("bom.why.rollup", "name" => name(node), "status" => word(*status))
            }
        }
    }

    /// The details' lines, made again only when the block's revision changed.
    fn details(&self) -> std::cell::Ref<'_, Vec<Vec<(String, Role)>>> {
        let key = (self.revision, self.raw_revision);
        if self.detail_cache.borrow().as_ref().is_none_or(|(k, _)| *k != key) {
            *self.detail_cache.borrow_mut() = Some((key, self.make_details()));
            #[cfg(test)]
            self.details_made.set(self.details_made.get() + 1);
        }
        std::cell::Ref::map(self.detail_cache.borrow(), |c| &c.as_ref().expect("made above").1)
    }

    /// The details of the selected node, line by line in roles, or the removed assets: why it
    /// has its rating, what to do, where it is found; the application's also its catalogue and
    /// the file's problems.
    fn make_details(&self) -> Vec<Vec<(String, Role)>> {
        let mut out: Vec<Vec<(String, Role)>> = vec![];
        let dim = |s: String| vec![(s, Role::Dim)];
        if self.removed
            && let Some(Compared { result: Ok(d), .. }) = &self.compare
        {
            out.push(dim(tn!("bom.change.removed", d.removed.len())));
            for r in d.removed.iter().take(MOST_REMOVED) {
                out.push(vec![
                    ("● ".into(), role(r.status)),
                    (r.label.clone(), Role::Plain),
                    (format!("  {}", word(r.status)), role(r.status)),
                    (format!("  {}", r.place), Role::Dim),
                ]);
            }
            return out;
        }
        let i = self.selected;
        let node = self.l.node(i);
        let a = self.l.assessed.explain(i);
        out.push(vec![
            ("● ".into(), role(a.status)),
            (self.labels[i as usize].clone(), Role::Strong),
            (format!(" · {}", word(a.status)), Role::Dim),
        ]);
        let p = policy();
        let mut advice = vec![];
        if !a.reasons.is_empty() {
            out.push(dim(t!("bom.why")));
        }
        for r in &a.reasons {
            out.push(vec![(format!("  • {}", self.why(r)), Role::Plain)]);
            if let Reason::Rule { params, evaluation } = r {
                if let Some(s) = &evaluation.source {
                    out.push(dim(format!(
                        "    {}",
                        t!("bom.why.source", "source" => s.text)
                    )));
                }
                if let Some(n) = &evaluation.note {
                    out.push(dim(format!("    {n}")));
                }
                if !matches!(evaluation.status, Status::Safe | Status::Acceptable) {
                    advice.extend(
                        p.remediation(params, &self.l.ctx.profile)
                            .into_iter()
                            .map(|x| x.summary.clone()),
                    );
                }
            }
        }
        let mut seen = HashSet::new();
        advice.retain(|a| seen.insert(a.clone()));
        if !advice.is_empty() {
            out.push(dim(t!("bom.advice")));
            out.extend(
                advice
                    .into_iter()
                    .map(|x| vec![(format!("  • {x}"), Role::Plain)]),
            );
        }
        if !node.occurrences.is_empty() {
            out.push(dim(t!("bom.found_in")));
        }
        for o in &node.occurrences {
            let place = o
                .line
                .map_or_else(|| o.location.clone(), |l| format!("{}:{l}", o.location));
            // Each place next to the BOM is a link to its file, shown in the panel.
            // A place that reads as a web address stays text: only files are followed.
            let line = if bv::on_disk(&self.path, &o.location).is_some() && !super::weblink::is_web(&place) {
                vec![("  ".into(), Role::Plain), (place, Role::Link)]
            } else {
                vec![(format!("  {place}"), Role::Plain), (format!("  ({})", t!("bom.not_next_to_bom")), Role::Dim)]
            };
            out.push(line);
            if let Some(c) = &o.context {
                out.push(dim(format!("    {c}")));
            }
        }
        if i == 0 {
            let catalog = p.catalog();
            let profile = catalog
                .profiles
                .get(&self.l.ctx.profile)
                .map_or(self.l.ctx.profile.clone(), |x| x.name.clone());
            let key = if catalog.last_reviewed.is_some() {
                "bom.ratings_note_reviewed"
            } else {
                "bom.ratings_note"
            };
            if self.counts().iter().all(|&n| n == 0) {
                out.push(vec![(t!("bom.no_crypto"), Role::Plain)]);
            }
            out.push(dim(
                t!(key, "profile" => profile, "year" => self.l.ctx.year),
            ));
            let issues: Vec<_> = self.l.bom.issues.iter().chain(&self.l.issues).collect();
            if !issues.is_empty() {
                out.push(dim(tn!("bom.issues", issues.len())));
            }
            for x in issues.iter().take(MOST_ISSUES) {
                let r = match x.severity {
                    bom::Severity::Error => Role::Error,
                    bom::Severity::Warning => Role::Warning,
                    bom::Severity::Info => Role::Dim,
                };
                out.push(vec![(format!("  {}", x.message), r)]);
            }
        }
        out
    }

    /// Selects `i`, opens what it sits in, and moves the tree's cursor there.
    fn reveal_node(&mut self, i: u32) {
        self.select(i);
        self.to_open = self.ancestors(i);
        self.reveal += 1;
    }

    /// What a node sits in, the root last.
    fn ancestors(&self, i: u32) -> Vec<u32> {
        std::iter::successors(self.l.tree.parent[i as usize], |&p| {
            self.l.tree.parent[p as usize]
        })
        .collect()
    }

    /// Where a node sits in the tree as shown: its parent and its index among the children
    /// shown; none when it is hidden.
    fn place(&self, i: u32) -> Option<(Option<u64>, u64)> {
        match self.l.tree.parent[i as usize] {
            None => Some((None, 0)),
            Some(p) => {
                let at = self.children(p).iter().position(|&c| c == i)?;
                Some((Some(p as u64), at as u64))
            }
        }
    }

    /// The nodes the selected node's reasons name, each once: the details' links.
    fn linked(&self) -> Vec<u32> {
        let mut v = vec![];
        for r in self.l.assessed.explain(self.selected).reasons {
            if let Reason::Inherited { node, .. }
            | Reason::Reference { node, .. }
            | Reason::Rollup { node, .. } = r
                && (node as usize) < self.l.tree.len()
                && !v.contains(&node)
            {
                v.push(node);
            }
        }
        v
    }

    /// The file the selected node is found in, next to the BOM; or its folder's, for a group.
    fn file_of(&self, i: u32) -> Option<PathBuf> {
        let node = self.l.node(i);
        node.occurrences
            .iter()
            .find_map(|o| bv::on_disk(&self.path, &o.location))
            .or_else(|| {
                node.group
                    .as_ref()
                    .and_then(|g| g.path.as_deref())
                    .and_then(|p| bv::on_disk(&self.path, p))
            })
    }

    /// The picture of the sunburst, as PNG: each arc in its rating's colour, alternate arcs a
    /// little darker, thin ones merged darker still, what is filtered out faint, the selected
    /// arc lighter.
    fn sunburst_png(&self) -> Vec<u8> {
        let rings = self.arcs.iter().map(|a| a.depth).max().unwrap_or(1);
        let mut by_ring: Vec<Vec<&Arc>> = vec![vec![]; rings + 1];
        for a in &self.arcs {
            by_ring[a.depth].push(a);
        }
        for r in &mut by_ring {
            r.sort_by(|a, b| a.a0.total_cmp(&b.a0));
        }
        let c = SUN as f64 / 2.0;
        let r_max = c - 1.0;
        let r0 = r_max * 0.2;
        let ring_w = (r_max - r0) / rings as f64;
        let dimmed = |a: &Arc| {
            self.filtering() && !self.hide && a.node.is_some_and(|i| !self.keep[i as usize])
        };
        let mut img = image::RgbaImage::new(SUN, SUN);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let (dx, dy) = (x as f64 + 0.5 - c, y as f64 + 0.5 - c);
            let r = (dx * dx + dy * dy).sqrt();
            if r > r_max {
                continue;
            }
            let rgb = if r < r0 {
                rgb(self.l.status(self.zoom))
            } else {
                let ring = (((r - r0) / ring_w) as usize + 1).min(rings);
                let mut angle = dx.atan2(-dy).to_degrees();
                if angle < 0.0 {
                    angle += 360.0;
                }
                let list = &by_ring[ring];
                let at = list.partition_point(|a| a.a1 <= angle);
                let Some(a) = list.get(at).filter(|a| a.a0 <= angle) else {
                    continue;
                };
                let mut k = 1.0;
                if at % 2 == 1 {
                    k *= 0.82;
                }
                if a.node.is_none() {
                    k *= 0.6;
                }
                if dimmed(a) {
                    k *= 0.3;
                }
                let (r, g, b) = rgb(a.status);
                let (r, g, b) = (r as f64 * k, g as f64 * k, b as f64 * k);
                if a.node == Some(self.selected) {
                    ((r + 255.0) / 2.0, (g + 255.0) / 2.0, (b + 255.0) / 2.0)
                } else {
                    (r, g, b)
                }
                .into_u8()
            };
            *px = image::Rgba([rgb.0, rgb.1, rgb.2, 255]);
        }
        let mut png = vec![];
        let _ = img.write_with_encoder(image::codecs::png::PngEncoder::new(&mut png));
        png
    }

    /// The region of an arc: a square at its middle, as wide as its ring where the arc is long
    /// enough, in the picture's pixels: x, y, width, height.
    fn region(&self, a: &Arc) -> (u32, u32, u32) {
        let rings = self.arcs.iter().map(|a| a.depth).max().unwrap_or(1) as f64;
        let c = SUN as f64 / 2.0;
        let r_max = c - 1.0;
        let r0 = r_max * 0.2;
        let ring_w = (r_max - r0) / rings;
        let r = r0 + ring_w * (a.depth as f64 - 0.5);
        let angle = ((a.a0 + a.a1) / 2.0).to_radians();
        // The chord at the ring's middle, so the square stays inside the arc.
        let chord = 2.0
            * r
            * ((a.a1 - a.a0).to_radians() / 2.0)
                .min(std::f64::consts::FRAC_PI_2)
                .sin();
        let side = (ring_w * 0.7).min(chord * 0.7).max(4.0);
        let (x, y) = (c + r * angle.sin(), c - r * angle.cos());
        (
            (x - side / 2.0).clamp(0.0, SUN as f64 - side) as u32,
            (y - side / 2.0).clamp(0.0, SUN as f64 - side) as u32,
            side as u32,
        )
    }

    /// The crumbs from the root to the zoomed node: "keycloak › core › jose".
    fn crumbs(&self) -> String {
        let mut v = vec![];
        let mut at = Some(self.zoom);
        while let Some(i) = at {
            v.push(self.labels[i as usize].as_str());
            at = self.l.tree.parent[i as usize];
        }
        v.reverse();
        v.join(" › ")
    }
}

trait IntoU8 {
    fn into_u8(self) -> (u8, u8, u8);
}

impl IntoU8 for (f64, f64, f64) {
    fn into_u8(self) -> (u8, u8, u8) {
        (self.0 as u8, self.1 as u8, self.2 as u8)
    }
}

/// A rating's colour in the sunburst, as the apps' rating colours.
fn rgb(s: Status) -> (u8, u8, u8) {
    match s.color() {
        Color::Green => (0x43, 0xa0, 0x47),
        Color::Yellow => (0xf9, 0xa8, 0x25),
        Color::Red => (0xe5, 0x39, 0x35),
        Color::Grey => (0x9e, 0x9e, 0x9e),
        Color::Muted => (0x61, 0x61, 0x61),
    }
}

/// A rating's role in text: green, yellow, red, or faint.
fn role(s: Status) -> Role {
    match s.color() {
        Color::Green => Role::Added,
        Color::Yellow => Role::Warning,
        Color::Red => Role::Error,
        Color::Grey | Color::Muted => Role::Dim,
    }
}

fn word(s: Status) -> String {
    t!(&format!("bom.status.{}", s.name()))
}

fn kind_key(k: NodeKind) -> &'static str {
    match k {
        NodeKind::Application => "application",
        NodeKind::Group => "group",
        NodeKind::Component => "component",
        NodeKind::Algorithm => "algorithm",
        NodeKind::Certificate => "certificate",
        NodeKind::Protocol => "protocol",
        NodeKind::Material => "material",
    }
}

fn family_key(f: Family) -> &'static str {
    match f {
        Family::Hash => "hash",
        Family::Symmetric => "symmetric",
        Family::Asymmetric => "asymmetric",
        Family::Kem => "kem",
        Family::Signature => "signature",
        Family::Mac => "mac",
    }
}

fn param_key(p: Param) -> &'static str {
    match p {
        Param::KeyBits => "keyBits",
        Param::SecurityBits => "securityBits",
        Param::ParamSet => "paramSet",
    }
}

fn mode_key(m: TreeMode) -> &'static str {
    match m {
        TreeMode::Dependencies => "dependencies",
        TreeMode::Files => "files",
        TreeMode::Flat => "flat",
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The older version's name, with its folder when it has the same name as the BOM in view.
fn compared_name(old: &Path, current: &Path) -> String {
    let name = file_name(old);
    match old.parent().and_then(Path::file_name) {
        Some(dir) if old.file_name() == current.file_name() => {
            format!("{}/{name}", dir.to_string_lossy())
        }
        _ => name,
    }
}

impl Preview for BomPreview {
    fn open(files: Files, _: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let mut b = BomPreview::open(files)?;
        b.wide = super::provenance::wide(offer);
        Ok((b, Kind::Blocks))
    }

    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        // Search reads BOMs with their own reader (`extract`), as before.
        Err(Error::Failed("no text".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        match event {
            Event::Press(id, text) => {
                if let Some(k) = id.strip_prefix('s').and_then(|k| k.parse::<usize>().ok())
                    && let Some(&s) = STATUSES.get(k)
                {
                    if !self.filter.status.remove(&s) {
                        self.filter.status.insert(s);
                    }
                    self.refresh();
                    return Ok(Next::View);
                }
                // A kind or family chip: on or off, several at once.
                if let Some(&k) = id.strip_prefix("kind:").and_then(|k| k.parse::<usize>().ok()).and_then(|k| KINDS.get(k)) {
                    if !self.filter.kind.remove(&k) {
                        self.filter.kind.insert(k);
                    }
                    self.refresh();
                    return Ok(Next::View);
                }
                if let Some(&f) = id.strip_prefix("family:").and_then(|k| k.parse::<usize>().ok()).and_then(|k| FAMILIES.get(k)) {
                    if !self.filter.family.remove(&f) {
                        self.filter.family.insert(f);
                    }
                    self.refresh();
                    return Ok(Next::View);
                }
                if let Some(&c) = CHANGES.iter().find(|&&c| c == id) {
                    if !self.changes.remove(c) {
                        self.changes.insert(c);
                    }
                    self.refresh();
                    return Ok(Next::View);
                }
                match id {
                    "search" => self.filter.query = text.unwrap_or("").to_lowercase(),
                    "hide" => self.hide = !self.hide,
                    "clear" => {
                        self.filter = Filter::default();
                        self.changes.clear();
                    }
                    "compare" if self.compare.is_some() => self.stop_compare(),
                    "compare" => return Ok(Next::PickFile(t!("bom.pick_older"))),
                    "removed" => {
                        self.removed = !self.removed;
                        self.raw_revision += 1;
                        return Ok(Next::View);
                    }
                    "show" => {
                        return Ok(self.file_of(self.selected).map_or(Next::Same, Next::Show));
                    }
                    "zoom_out" => {
                        if let Some(p) = self.l.tree.parent[self.zoom as usize] {
                            self.zoom = p;
                            self.drawn();
                        }
                        return Ok(Next::View);
                    }
                    _ => {
                        let Some(n) = id
                            .strip_prefix("goto:")
                            .and_then(|n| n.parse::<u32>().ok())
                            .filter(|&n| (n as usize) < self.l.tree.len())
                        else {
                            return Ok(Next::Same);
                        };
                        // The tree opens to it, and the cursor goes there.
                        self.reveal_node(n);
                        self.drawn();
                        return Ok(Next::View);
                    }
                }
                self.refresh();
                Ok(Next::View)
            }
            // A place the details name: its file in the panel.
            Event::Follow(place) => Ok(self
                .l
                .node(self.selected)
                .occurrences
                .iter()
                .find(|o| o.line.map_or_else(|| o.location.clone(), |l| format!("{}:{l}", o.location)) == place)
                .and_then(|o| bv::on_disk(&self.path, &o.location))
                .map_or(Next::Same, Next::Show)),
            Event::Choose("crumbs", option) => {
                // The zoomed node's ancestors, the root first.
                let mut path = vec![];
                let mut at = Some(self.zoom);
                while let Some(i) = at {
                    path.push(i);
                    at = self.l.tree.parent[i as usize];
                }
                path.reverse();
                match path.get(option as usize) {
                    Some(&i) if i != self.zoom => {
                        self.zoom = i;
                        self.drawn();
                        Ok(Next::View)
                    }
                    _ => Ok(Next::Same),
                }
            }
            Event::Choose("mode", option) => {
                let modes = tree::modes(&self.l.bom);
                match modes.get(option as usize) {
                    Some(&m) if m != self.l.mode => {
                        self.set_mode(m);
                        Ok(Next::View)
                    }
                    _ => Ok(Next::Same),
                }
            }
            Event::Picked(Some(n)) => {
                self.compare_with(n);
                self.refresh();
                Ok(Next::View)
            }
            // The cursor rests on a row: its details, as the cursor moves.
            Event::Point(block, Target::Node(i))
                if block == self.id(TREE) && (i as usize) < self.l.tree.len() =>
            {
                if i as u32 == self.selected {
                    return Ok(Next::Same);
                }
                self.select(i as u32);
                Ok(Next::View)
            }
            // Enter: the file the row is found in, in the panel.
            Event::Pick(block, Target::Node(i))
                if block == self.id(TREE) && (i as usize) < self.l.tree.len() =>
            {
                // Nothing to show: the app opens or closes the row, as Enter did.
                Ok(self.file_of(i as u32).map_or(Next::Same, Next::Show))
            }
            Event::Pick(block, Target::Region(r)) if block == self.id(SUNBURST) => {
                let Some(i) = self
                    .regions
                    .get(r as usize)
                    .and_then(|&k| self.arcs.get(k))
                    .and_then(|a| a.node.or((a.parent != self.zoom).then_some(a.parent)))
                else {
                    // Merged arcs around the middle: nothing further to zoom into.
                    return Ok(Next::Same);
                };
                self.reveal_node(i);
                if !self.children(i).is_empty() {
                    self.zoom = i;
                }
                self.drawn();
                Ok(Next::View)
            }
            _ => Ok(Next::Same),
        }
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        let comparing = self.compare.is_some();
        let modes = tree::modes(&self.l.bom);
        let root = out.block(
            self.id(SPLIT),
            0,
            Block::Split {
                across: false,
                children: 0..0,
                shares: 0..0,
            },
        );
        let mut kids = vec![];
        let mut shares = vec![];

        // The filters, and the compare.
        let counts = self.counts();
        let start = out.buttons.len() as u32;
        for (k, s) in STATUSES.iter().enumerate() {
            if counts[k] == 0 {
                continue;
            }
            let on = if self.filter.status.contains(s) {
                "✓ "
            } else {
                ""
            };
            let id = out.make(format_args!("s{k}"));
            let label = out.make(format_args!("{on}{} {}", word(*s), counts[k]));
            let key = out.make(format_args!("{}", k + 1));
            out.buttons.push(Button {
                id,
                label,
                key,
                enabled: true,
                prompt: "".into(),
                ..Default::default()
            });
        }
        if out.buttons.len() as u32 > start {
            let buttons = start..out.buttons.len() as u32;
            kids.push(out.block(self.id(RATINGS), 0, Block::Buttons { buttons }));
            shares.push(4);
        }
        // The kind and family chips, each with its count, as many on as wanted.
        let start = out.buttons.len() as u32;
        let chips = KINDS
            .iter()
            .zip(self.kinds)
            .enumerate()
            .map(|(k, (&x, n))| (format!("kind:{k}"), t!(&format!("bom.kind.{}", kind_key(x))), n, self.filter.kind.contains(&x)))
            .chain(FAMILIES.iter().zip(self.families).enumerate().map(|(k, (&x, n))| {
                (format!("family:{k}"), t!(&format!("bom.family.{}", family_key(x))), n, self.filter.family.contains(&x))
            }));
        for (id, name, n, on) in chips {
            if n == 0 {
                continue;
            }
            let on = if on { "✓ " } else { "" };
            let id = out.make(format_args!("{id}"));
            let label = out.make(format_args!("{on}{name} {n}"));
            out.buttons.push(Button {
                id,
                label,
                key: "".into(),
                enabled: true,
                prompt: "".into(),
                ..Default::default()
            });
        }
        if out.buttons.len() as u32 > start {
            let buttons = start..out.buttons.len() as u32;
            kids.push(out.block(self.id(KIND_CHIPS), 0, Block::Buttons { buttons }));
            shares.push(4);
        }
        let start = out.buttons.len() as u32;
        let search = if self.filter.query.is_empty() {
            t!("bom.search")
        } else {
            format!("“{}”", self.filter.query)
        };
        let hide = if self.hide {
            t!("bom.hide")
        } else {
            t!("bom.dim")
        };
        let compare = if comparing {
            t!("bom.stop_compare")
        } else {
            t!("bom.compare")
        };
        fn push<'s>(
            out: &mut Arena<'s>,
            id: &'static str,
            label: String,
            key: &'static str,
            enabled: bool,
            prompt: String,
        ) {
            let label = out.make(format_args!("{label}"));
            let prompt = out.make(format_args!("{prompt}"));
            out.buttons.push(Button {
                id: id.into(),
                label,
                key: key.into(),
                enabled,
                prompt,
                ..Default::default()
            });
        }
        push(out, "search", search, "f", true, t!("bom.search"));
        push(out, "hide", hide, "h", true, String::new());
        push(
            out,
            "clear",
            t!("bom.clear"),
            "0",
            self.filtering(),
            String::new(),
        );
        push(out, "compare", compare, "c", true, String::new());
        push(
            out,
            "zoom_out",
            t!("bom.zoom_out"),
            "z",
            self.zoom != 0,
            String::new(),
        );
        if self.back {
            push(out, "back", t!("provenance.back"), "b", true, String::new());
        }
        let buttons = start..out.buttons.len() as u32;
        kids.push(out.block(self.id(BUTTONS), 0, Block::Buttons { buttons }));
        shares.push(4);

        if modes.len() > 1 {
            let id = out.text("mode");
            let label = out.make(format_args!("{}", t!("bom.mode")));
            let label = out.text(label);
            let start = out.texts.len() as u32;
            for m in &modes {
                let t = out.make(format_args!(
                    "{}",
                    t!(&format!("bom.mode.{}", mode_key(*m)))
                ));
                out.texts.push(t);
            }
            let options = start..out.texts.len() as u32;
            let chosen = modes.iter().position(|&m| m == self.l.mode).unwrap_or(0) as u32;
            kids.push(out.block(
                self.id(MODE),
                0,
                Block::Choice {
                    id,
                    label,
                    options,
                    chosen,
                },
            ));
            shares.push(5);
        }

        if let Some(c) = &self.compare {
            let line = match &c.result {
                Err(e) => {
                    let head = out.make(format_args!("{} ", t!("bom.compared", "name" => c.name)));
                    let e = out.make(format_args!("{e}"));
                    out.line([
                        Span {
                            text: head,
                            ..Span::default()
                        },
                        Span {
                            text: e,
                            role: Role::Error,
                            link: None,
                        },
                    ])
                }
                Ok(d) => {
                    let k = d.counts;
                    let head = out.make(format_args!("{} ", t!("bom.compared", "name" => c.name)));
                    let risk = out.make(format_args!("{}", tn!("bom.change.risk", k.new_risks)));
                    let rest = out.make(format_args!(
                        " · {} · {} · {} · {} · {}",
                        tn!("bom.change.fixed", k.fixed),
                        tn!("bom.change.added", k.added),
                        tn!("bom.change.worsened", k.worsened),
                        tn!("bom.change.improved", k.improved),
                        tn!("bom.change.removed", k.removed)
                    ));
                    out.line([
                        Span {
                            text: head,
                            ..Span::default()
                        },
                        Span {
                            text: risk,
                            role: Role::Error,
                            link: None,
                        },
                        Span {
                            text: rest,
                            ..Span::default()
                        },
                    ])
                }
            };
            kids.push(out.block(
                self.id(COMPARE),
                self.revision,
                Block::Note {
                    lines: line..line + 1,
                },
            ));
            shares.push(4);
            if let Ok(d) = &c.result {
                let start = out.buttons.len() as u32;
                let k = d.counts;
                for (c, n) in CHANGES
                    .iter()
                    .zip([k.new_risks, k.added, k.worsened, k.improved])
                {
                    let on = if self.changes.contains(c) { "✓ " } else { "" };
                    let key = if *c == "risk" { "x" } else { "" };
                    push(
                        out,
                        c,
                        format!("{on}{}", tn!(&format!("bom.change.{c}"), n)),
                        key,
                        n > 0,
                        String::new(),
                    );
                }
                let on = if self.removed { "✓ " } else { "" };
                push(
                    out,
                    "removed",
                    format!("{on}{}", tn!("bom.change.removed", k.removed)),
                    "r",
                    k.removed > 0,
                    String::new(),
                );
                let buttons = start..out.buttons.len() as u32;
                kids.push(out.block(self.id(CHANGED), 0, Block::Buttons { buttons }));
                shares.push(4);
            }
        }

        // Wide, the details sit beside the tree and the sunburst, as the old window had them.
        let beside = self.wide.then(|| {
            out.block(
                self.id(BESIDE),
                0,
                Block::Split {
                    across: true,
                    children: 0..0,
                    shares: 0..0,
                },
            )
        });
        // The tree and the sunburst.
        let main_labels = two(out, t!("preview.tree"), t!("bom.sunburst"));
        let main = out.block(
            self.id(MAIN),
            0,
            Block::Tabs {
                labels: main_labels,
                children: 0..0,
                shown: 0,
            },
        );
        if beside.is_none() {
            kids.push(main);
            shares.push(50);
        }
        let columns = two(out, t!("bom.rating"), t!("bom.found_in"));
        let tree = out.block(
            self.id(TREE),
            self.revision,
            Block::Tree {
                columns,
                roots: Count::Exact(1),
                sorted: None,
            },
        );
        let sun_split = out.block(
            self.id(SUN_SPLIT),
            0,
            Block::Split {
                across: false,
                children: 0..0,
                shares: 0..0,
            },
        );
        // Where the sunburst is zoomed: each step from the root can be chosen.
        let id = out.text("crumbs");
        let label = out.make(format_args!("{}", t!("bom.zoomed")));
        let label = out.text(label);
        let start = out.texts.len() as u32;
        let mut path = vec![];
        let mut at = Some(self.zoom);
        while let Some(i) = at {
            path.push(i);
            at = self.l.tree.parent[i as usize];
        }
        path.reverse();
        for &i in &path {
            out.texts.push(self.labels[i as usize].as_str().into());
        }
        let options = start..out.texts.len() as u32;
        let crumbs = out.block(
            self.id(CRUMBS),
            self.sun_revision,
            Block::Choice {
                id,
                label,
                options,
                chosen: path.len() as u32 - 1,
            },
        );
        let alt = out.make(format_args!("{}", self.crumbs()));
        let alt = out.text(alt);
        let start = out.regions.len() as u32;
        for &k in &self.regions {
            let a = &self.arcs[k];
            let (x, y, side) = self.region(a);
            let tip = match a.node {
                Some(i) => out.make(format_args!(
                    "{} · {} · {}",
                    self.labels[i as usize],
                    word(self.l.status(i)),
                    tn!(
                        "bom.assets",
                        self.leaves.get(i as usize).copied().unwrap_or(0.0) as u64
                    )
                )),
                None => out.make(format_args!("{} · {}", tn!("bom.more", a.count), word(a.status))),
            };
            out.regions.push(Region {
                x,
                y,
                width: side,
                height: side,
                tip,
            });
        }
        let regions = start..out.regions.len() as u32;
        let sun = out.block(
            self.id(SUNBURST),
            self.sun_revision,
            Block::Picture {
                width: SUN,
                height: SUN,
                source: PictureSource::Tiles(None),
                alt,
                regions,
            },
        );
        let at = out.children.len() as u32;
        out.children.extend([crumbs, sun]);
        let sh = out.shares.len() as u32;
        out.shares.extend([8, 92]);
        if let Block::Split {
            children, shares, ..
        } = &mut out.blocks[sun_split as usize].block
        {
            *children = at..at + 2;
            *shares = sh..sh + 2;
        }
        let at = out.children.len() as u32;
        out.children.extend([tree, sun_split]);
        if let Block::Tabs { children, .. } = &mut out.blocks[main as usize].block {
            *children = at..at + 2;
        }

        // The details of what was picked, and its JSON.
        let detail_labels = two(out, t!("bom.details"), t!("bom.as_in_file"));
        let details = out.block(
            self.id(DETAILS),
            0,
            Block::Tabs {
                labels: detail_labels,
                children: 0..0,
                shown: 0,
            },
        );
        match beside {
            Some(beside) => {
                let at = out.children.len() as u32;
                out.children.extend([main, details]);
                let sh = out.shares.len() as u32;
                out.shares.extend([60, 40]);
                if let Block::Split {
                    children, shares, ..
                } = &mut out.blocks[beside as usize].block
                {
                    *children = at..at + 2;
                    *shares = sh..sh + 2;
                }
                kids.push(beside);
                shares.push(80);
            }
            None => {
                kids.push(details);
                shares.push(30);
            }
        }
        // The details: buttons for the file it is found in and the assets its reasons name,
        // then its lines, fetched by range.
        let start = out.buttons.len() as u32;
        if self.file_of(self.selected).is_some() {
            push(out, "show", t!("bom.show_file"), "v", true, String::new());
        }
        for n in self.linked() {
            let id = out.make(format_args!("goto:{n}"));
            let label = out.make(format_args!("→ {}", self.labels[n as usize]));
            out.buttons.push(Button {
                id,
                label,
                key: "".into(),
                enabled: true,
                prompt: "".into(),
                ..Default::default()
            });
        }
        let buttons = start..out.buttons.len() as u32;
        let split = (!buttons.is_empty()).then(|| {
            out.block(
                self.id(DETAIL_SPLIT),
                0,
                Block::Split {
                    across: false,
                    children: 0..0,
                    shares: 0..0,
                },
            )
        });
        let links = split.map(|_| out.block(self.id(LINKS), 0, Block::Buttons { buttons }));
        let none = out.text("");
        let text = out.block(
            self.id(FIELDS),
            self.raw_revision + self.revision,
            Block::Text {
                lines: Count::Exact(self.details().len() as u64),
                language: none,
                wrap: true,
                header: None,
            },
        );
        let fields = match (split, links) {
            (Some(split), Some(links)) => {
                let at = out.children.len() as u32;
                out.children.extend([links, text]);
                let sh = out.shares.len() as u32;
                out.shares.extend([15, 85]);
                if let Block::Split {
                    children, shares, ..
                } = &mut out.blocks[split as usize].block
                {
                    *children = at..at + 2;
                    *shares = sh..sh + 2;
                }
                split
            }
            _ => text,
        };
        let json = out.text("json");
        let raw = out.block(
            self.id(RAW),
            self.raw_revision,
            Block::Text {
                lines: Count::Exact(self.raw.len() as u64),
                language: json,
                wrap: false,
                header: None,
            },
        );
        let at = out.children.len() as u32;
        out.children.extend([fields, raw]);
        if let Block::Tabs { children, .. } = &mut out.blocks[details as usize].block {
            *children = at..at + 2;
        }

        let at = out.children.len() as u32;
        out.children.extend(kids);
        let sh = out.shares.len() as u32;
        out.shares.extend(fit_shares(&shares));
        if let Block::Split {
            children, shares, ..
        } = &mut out.blocks[root as usize].block
        {
            *children = at..out.children.len() as u32;
            *shares = sh..out.shares.len() as u32;
        }
        if self.filtering() && !self.keep[0] {
            out.head.status = out.make(format_args!("{}", t!("bom.no_match")));
        }
        // The tooltips the desktop app's controls had.
        for k in 0..out.buttons.len() {
            let id = out.str(&out.buttons[k].id).to_string();
            let tip = match id.as_str() {
                "hide" if self.hide => t!("bom.hide_title"),
                "hide" => t!("bom.dim_title"),
                "added" | "worsened" | "improved" => t!(&format!("bom.mark.{id}")),
                _ => continue,
            };
            out.buttons[k].tip = out.make(format_args!("{tip}"));
        }
        // The details follow the tree's cursor; the tree opens what the session opened, and its
        // cursor goes to the selected node, each time `reveal` changes.
        out.head.follow = true;
        out.head.reveal = self.reveal;
        // The tree has the keys first, as the views had it.
        if let Some(i) = out.blocks.iter().position(|p| p.id == self.id(TREE)) {
            out.head.focus = Some((i as u32, Target::Node(0)));
        }
        let tree = self.id(TREE);
        for &n in &self.to_open {
            if let Some((parent, index)) = self.place(n) {
                let children = self.children(n).len() as u64;
                if children > 0 {
                    out.opens.push(super::Open {
                        block: tree,
                        parent,
                        index,
                        node: n as u64,
                        children,
                    });
                }
            }
        }
        out.head.cursor = self
            .place(self.selected)
            .map(|(parent, index)| (tree, parent, index));
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        self.got = match want {
            Want::Children(parent, range) if block == self.id(TREE) => {
                if revision != self.revision {
                    return Err(Error::Stale);
                }
                let all = match parent {
                    None => vec![0],
                    Some(p) if (p as usize) < self.l.tree.len() => self.children(p as u32),
                    Some(_) => vec![],
                };
                let (a, b) = (
                    (range.start as usize).min(all.len()),
                    (range.end.min(range.start.saturating_add(super::MAX_NODES)) as usize)
                        .min(all.len()),
                );
                Got::Nodes(all[a..b.max(a)].to_vec())
            }
            Want::Tile(0, 0, 0) if block == self.id(SUNBURST) => {
                if revision != self.sun_revision {
                    return Err(Error::Stale);
                }
                Got::Tile(self.sunburst_png())
            }
            Want::Lines(range) if block == self.id(FIELDS) => {
                if revision != self.raw_revision + self.revision {
                    return Err(Error::Stale);
                }
                let all = self.details();
                let a = (range.start as usize).min(all.len());
                let b = (range.end.min(range.start.saturating_add(super::MAX_LINES)) as usize)
                    .min(all.len());
                Got::Details(all[a..b.max(a)].to_vec())
            }
            Want::Lines(range) if block == self.id(RAW) => {
                if revision != self.raw_revision {
                    return Err(Error::Stale);
                }
                let n = self.raw.len();
                let a = (range.start as usize).min(n);
                let b =
                    (range.end.min(range.start.saturating_add(super::MAX_LINES)) as usize).min(n);
                Got::Lines(a..b.max(a))
            }
            _ => return Err(Error::Failed("nothing to fetch".into())),
        };
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.got {
            Got::None => {}
            Got::Nodes(nodes) => {
                out.got = super::Got::Nodes;
                for &i in nodes {
                    let node = self.l.node(i);
                    let s = self.l.status(i);
                    let mut spans = vec![Span {
                        text: "● ".into(),
                        role: role(s),
                        link: None,
                    }];
                    match self.change(i) {
                        Change::Added => spans.push(Span {
                            text: "+ ".into(),
                            role: Role::Strong,
                            link: None,
                        }),
                        Change::Worsened => spans.push(Span {
                            text: "▲ ".into(),
                            role: Role::Error,
                            link: None,
                        }),
                        Change::Improved => spans.push(Span {
                            text: "▼ ".into(),
                            role: Role::Added,
                            link: None,
                        }),
                        Change::Unchanged => {}
                    }
                    let group = matches!(
                        node.kind,
                        NodeKind::Group | NodeKind::Application | NodeKind::Component
                    );
                    let faded = self.filtering() && !self.hide && !self.matches[i as usize];
                    let label_role = if faded {
                        Role::Dim
                    } else if group {
                        Role::Strong
                    } else {
                        Role::Plain
                    };
                    spans.push(Span {
                        text: self.labels[i as usize].as_str().into(),
                        role: label_role,
                        link: None,
                    });
                    let start = out.spans.len() as u32;
                    out.spans.extend(spans);
                    let label = start..out.spans.len() as u32;
                    // A group's rating is the worst below it, as its dot shows (#1573); a
                    // plain component or group with nothing rated below says nothing.
                    let rating = if bv::is_crypto(node.kind) || s != Status::NotRated {
                        out.make(format_args!("{}", word(s)))
                    } else {
                        "".into()
                    };
                    let place = match node.occurrences.first() {
                        Some(o) => {
                            let file = o.location.rsplit(['/', '\\']).next().unwrap_or(&o.location);
                            match o.line {
                                Some(l) => out.make(format_args!("{file}:{l}")),
                                None => file.into(),
                            }
                        }
                        None => "".into(),
                    };
                    let cells = out.texts([rating, place]);
                    out.nodes.push(super::Node {
                        id: i as u64,
                        label,
                        cells,
                        children: Count::Exact(self.children(i).len() as u64),
                    });
                    if self.filtering() && self.matches[i as usize] {
                        out.marks.push((Target::Node(i as u64), super::Marks::HIT));
                    }
                }
            }
            Got::Tile(png) => out.got = super::Got::Tile(png),
            Got::Details(lines) => {
                out.got = super::Got::Lines;
                for l in lines {
                    let spans: Vec<Span<'s>> = l
                        .iter()
                        .map(|(t, r)| Span {
                            text: t.as_str().into(),
                            role: *r,
                            link: (*r == Role::Link).then(|| t.as_str().into()),
                        })
                        .collect();
                    out.line(spans);
                }
            }
            Got::Lines(r) => {
                out.got = super::Got::Lines;
                for l in &self.raw[r.clone()] {
                    out.line([Span {
                        text: l.as_str().into(),
                        ..Span::default()
                    }]);
                }
            }
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

/// Two texts made now, as a range of texts.
pub(super) fn two(out: &mut Arena<'_>, a: String, b: String) -> std::ops::Range<u32> {
    let a = out.make(format_args!("{a}"));
    let b = out.make(format_args!("{b}"));
    out.texts([a, b])
}

impl std::fmt::Debug for BomPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BomPreview")
            .field("path", &self.path)
            .finish()
    }
}

/// Shares that add up to 100.
fn fit_shares(shares: &[u8]) -> Vec<u8> {
    let total: u32 = shares.iter().map(|&s| u32::from(s)).sum();
    let mut out: Vec<u8> = shares
        .iter()
        .map(|&s| (u32::from(s) * 100 / total.max(1)).max(1) as u8)
        .collect();
    let sum: u32 = out.iter().map(|&s| u32::from(s)).sum();
    if let Some(last) = out.iter_mut().max() {
        *last = (i64::from(*last) + 100 - i64::from(sum)).clamp(1, 100) as u8;
    }
    out
}

#[cfg(test)]
mod tests;
