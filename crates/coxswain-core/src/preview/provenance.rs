//! Build provenance on the blocks (`docs/plugins/interactive.md`, row 30): the inputs, the build
//! and the outputs as three tables side by side, the statement as JSON text, the details of the
//! row picked as fields, and the statements, the compare and the embedded BOM as buttons. The
//! checks against the disk run on threads, as before, and the view is busy until they are done.
//! Reading and checking are [`crate::provenance`]'s; nothing is verified.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use super::{
    Arena, Block, Button, Count, Error, Event, Files, Kind, Next, Offer, Preview, Role, Source,
    Span, Target, Want,
};
use crate::bom::status::Color as Tone;
use crate::provenance::check::{self, CannotCheck, Subject};
use crate::provenance::diff::{self, Area, Diff, Kind as ChangeKind};
use crate::provenance::view::{self, Fact};
use crate::provenance::{self, Attestations, Entry, Predicate, Provenance, Resource};
use crate::{t, tn};

/// A detail: its name (empty for none) and its value's runs, each in its role.
type Detail = (String, Vec<(String, Role)>);

/// The most lines of a build's parameters shown, each set.
const MOST_PARAMETER_LINES: usize = 400;
/// The most problems of the file listed, as the desktop app listed them.
const MOST_ISSUES: usize = 200;
/// The most changes of a compare listed.
const MOST_CHANGES: usize = 500;
/// From this width (terminal cells, or the desktop app's pixels) the tables sit side by side.
const WIDE_CELLS: u32 = 100;
const WIDE_PIXELS: u32 = 640;
/// Whether the offer is wide enough for parts side by side (`WIDE_CELLS`, `WIDE_PIXELS`).
pub(super) fn wide(offer: &Offer) -> bool {
    match offer.app {
        super::App::Terminal => offer.width >= WIDE_CELLS,
        super::App::Desktop => offer.width == 0 || offer.width >= WIDE_PIXELS,
    }
}

/// Where an embedded BOM's block ids start.
const BOM_BASE: u32 = 100;

const SPLIT: u32 = 1;
const HEAD: u32 = 2;
const BUTTONS: u32 = 3;
const MAIN: u32 = 4;
const FLOW: u32 = 5;
const INPUTS: u32 = 6;
const BUILD: u32 = 7;
const OUTPUTS: u32 = 8;
const STATEMENT: u32 = 9;
const FIELDS: u32 = 10;
const DECODED: u32 = 11;
/// The longest value a node of the decoded statements shows.
const LONGEST_VALUE: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Col {
    In,
    Build,
    Out,
}

enum Msg {
    Subject(usize, Subject),
    Sources(Vec<Option<check::Source>>),
}

struct Compared {
    name: String,
    result: Result<Diff, String>,
}

/// A node of the decoded statements: its key (or index), its value when it is no object or
/// array, and its children.
struct JsonNode {
    key: String,
    value: String,
    children: Vec<u32>,
}

/// `v` as tree nodes under `key`, depth first without recursion; returns the node's index.
fn flatten(key: String, v: &serde_json::Value, out: &mut Vec<JsonNode>) -> u32 {
    use serde_json::Value;
    let root = out.len() as u32;
    let mut todo = vec![(key, v, None::<u32>)];
    while let Some((key, v, parent)) = todo.pop() {
        let at = out.len() as u32;
        let value = match v {
            Value::Object(m) => format!("{{{}}}", m.len()),
            Value::Array(a) => format!("[{}]", a.len()),
            Value::String(s) => {
                let mut s = format!("\"{s}\"");
                if s.len() > LONGEST_VALUE {
                    let mut cut = LONGEST_VALUE;
                    while !s.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    s.truncate(cut);
                    s.push('…');
                }
                s
            }
            other => other.to_string(),
        };
        out.push(JsonNode {
            key,
            value,
            children: vec![],
        });
        if let Some(p) = parent {
            out[p as usize].children.push(at);
        }
        let kids: Vec<(String, &Value)> = match v {
            Value::Object(m) => m.iter().map(|(k, v)| (k.clone(), v)).collect(),
            Value::Array(a) => a
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("[{i}]"), v))
                .collect(),
            _ => vec![],
        };
        // Pushed in reverse, so the children come out in their order.
        todo.extend(kids.into_iter().rev().map(|(k, v)| (k, v, Some(at))));
    }
    root
}

/// What `fetch` got ready.
enum Got {
    None,
    Rows(Col, std::ops::Range<usize>),
    Lines(std::ops::Range<usize>),
    Details(Vec<Vec<(String, Role)>>),
    /// Nodes of the decoded statements, by index.
    Decoded(Vec<u32>),
}

/// One provenance file open.
pub struct ProvenancePreview {
    path: PathBuf,
    /// The other pane's folder, where outputs and checkouts are looked for too.
    other: Option<PathBuf>,
    files: Files,
    a: Attestations,
    at: usize,
    col: Col,
    row: usize,
    wide: bool,
    /// Shown by the desktop app.
    desktop: bool,
    subjects: Vec<Option<Subject>>,
    /// Per dependency: where its commit is, once looked up.
    sources: Option<Vec<Option<check::Source>>>,
    facts: Vec<Fact>,
    tx: Sender<(u64, Msg)>,
    rx: Receiver<(u64, Msg)>,
    /// Results of an earlier statement's checks are dropped.
    generation: u64,
    cancel: Arc<AtomicBool>,
    statement: Vec<String>,
    /// Every statement decoded, as a tree, made when first shown.
    decoded: std::cell::OnceCell<(Vec<JsonNode>, Vec<u32>)>,
    compare: Option<Compared>,
    /// The details show the compare's changes.
    changes: bool,
    /// The details list the file's problems.
    problems: bool,
    /// The areas of change the list keeps; none: all.
    areas: std::collections::HashSet<&'static str>,
    /// Revisions: the tables' rows change as checks come in.
    revision: u32,
    /// The details': another row picked.
    detail_revision: u32,
    got: Got,
    /// The statement's CycloneDX BOM, shown in place of the flow.
    #[cfg(feature = "bom")]
    bom: Option<Box<super::bom::BomPreview>>,
}

impl Drop for ProvenancePreview {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl ProvenancePreview {
    /// Opens the provenance at file 0 of `files`.
    pub fn open(files: Files, offer: &Offer) -> Result<ProvenancePreview, Error> {
        let Some(Source::Path(path)) = files.source(0) else {
            return Err(Error::Failed("no file".into()));
        };
        let a = provenance::load(&path).map_err(|e| Error::Failed(e.to_string()))?;
        let (tx, rx) = mpsc::channel();
        let wide = wide(offer);
        // The other pane's folder, when it is one on this machine (not only in the cloud).
        let other = offer.beside.clone().filter(|d| {
            Some(d.as_path()) != path.parent() && d.is_dir() && !crate::cloud::unasked(d)
        });
        let desktop = offer.app == super::App::Desktop;
        let mut p = ProvenancePreview {
            desktop,
            path,
            other,
            files,
            a,
            at: 0,
            col: Col::Build,
            row: 0,
            wide,
            subjects: vec![],
            sources: None,
            facts: vec![],
            tx,
            rx,
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            statement: vec![],
            decoded: std::cell::OnceCell::new(),
            compare: None,
            changes: false,
            problems: false,
            areas: Default::default(),
            revision: 0,
            detail_revision: 0,
            got: Got::None,
            #[cfg(feature = "bom")]
            bom: None,
        };
        p.show(0);
        Ok(p)
    }

    fn entry(&self) -> &Entry {
        &self.a.entries[self.at]
    }

    fn prov(&self) -> Option<&Provenance> {
        match &self.entry().statement.predicate {
            Predicate::Provenance(p) => Some(p),
            _ => None,
        }
    }

    /// Shows statement `at` and starts its checks; those of the last one stop.
    fn show(&mut self, at: usize) {
        self.at = at;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.generation += 1;
        self.revision += 1;
        let e = self.entry().clone();
        self.facts = view::facts(&e);
        self.statement = serde_json::to_string_pretty(&e.statement.raw)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        self.col = if self.prov().is_some() {
            Col::Build
        } else {
            Col::Out
        };
        self.row = 0;
        self.subjects = vec![None; e.statement.subjects.len()];
        self.sources = None;
        let (path, other, cancel, tx, generation) = (
            self.path.clone(),
            self.other.clone(),
            self.cancel.clone(),
            self.tx.clone(),
            self.generation,
        );
        let subjects = e.statement.subjects.clone();
        std::thread::spawn(move || {
            for (i, s) in subjects.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let r =
                    check::subject(&path, other.as_deref(), s, Some(check::AUTO_LIMIT), &cancel);
                if tx.send((generation, Msg::Subject(i, r))).is_err() {
                    return;
                }
            }
        });
        match self.prov().cloned() {
            Some(p) => {
                let (path, other, tx) = (self.path.clone(), self.other.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    let s = p
                        .dependencies
                        .iter()
                        .map(|d| {
                            check::git_source(d).map(|g| check::source(&path, other.as_deref(), &g))
                        })
                        .collect();
                    let _ = tx.send((generation, Msg::Sources(s)));
                });
            }
            None => self.sources = Some(vec![]),
        }
    }

    /// A large subject, checked because the user asked.
    fn check_now(&mut self, i: usize) {
        self.subjects[i] = None;
        self.revision += 1;
        let (path, other, cancel, tx, generation) = (
            self.path.clone(),
            self.other.clone(),
            self.cancel.clone(),
            self.tx.clone(),
            self.generation,
        );
        let s = self.entry().statement.subjects[i].clone();
        std::thread::spawn(move || {
            let r = check::subject(&path, other.as_deref(), &s, None, &cancel);
            let _ = tx.send((generation, Msg::Subject(i, r)));
        });
    }

    /// Results of the checks: whether any came.
    fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((generation, msg)) = self.rx.try_recv() {
            if generation != self.generation {
                continue;
            }
            any = true;
            match msg {
                Msg::Subject(i, r) => {
                    if let Some(slot) = self.subjects.get_mut(i) {
                        *slot = Some(r);
                    }
                }
                Msg::Sources(s) => self.sources = Some(s),
            }
        }
        if any {
            self.revision += 1;
        }
        any
    }

    fn busy(&self) -> bool {
        self.subjects.iter().any(Option::is_none) || self.sources.is_none()
    }

    fn source(&self, d: usize) -> Option<&check::Source> {
        self.sources.as_ref()?.get(d)?.as_ref()
    }

    /// Dependencies by index, git sources first.
    fn inputs(&self) -> Vec<usize> {
        let Some(p) = self.prov() else { return vec![] };
        let git: Vec<bool> = p
            .dependencies
            .iter()
            .map(|d| check::git_source(d).is_some())
            .collect();
        let mut v: Vec<usize> = (0..git.len()).filter(|&i| git[i]).collect();
        v.extend((0..git.len()).filter(|&i| !git[i]));
        v
    }

    /// Outputs: the subjects, then the byproducts (by index into each).
    fn outputs(&self) -> Vec<(bool, usize)> {
        let mut v: Vec<(bool, usize)> = (0..self.entry().statement.subjects.len())
            .map(|i| (false, i))
            .collect();
        v.extend((0..self.prov().map_or(0, |p| p.byproducts.len())).map(|i| (true, i)));
        v
    }

    /// The build's rows: the builder, a few facts, the times, and a warning on conflicts.
    fn build_rows(&self) -> Vec<(String, String, Role)> {
        let Some(p) = self.prov() else { return vec![] };
        let mut out = vec![(
            t!("provenance.fact.builder"),
            view::builder_label(&p.builder.id),
            Role::Strong,
        )];
        for k in ["workflow", "trigger", "runner"] {
            if let Some(f) = self.facts.iter().find(|f| fact_key(f) == k) {
                let v = if k == "workflow" {
                    f.value
                        .split('@')
                        .next()
                        .unwrap_or(&f.value)
                        .rsplit('/')
                        .next()
                        .unwrap_or("")
                        .to_string()
                } else {
                    f.value.clone()
                };
                out.push((t!(&format!("provenance.fact.{k}")), v, Role::Plain));
            }
        }
        if let Some(s) = &p.started {
            // The finish without its date when it is the start's.
            let (s, f) = (when(s), p.finished.as_deref().map(when));
            let f = f.map(|f| match (s.split_once(' '), f.split_once(' ')) {
                (Some((d1, _)), Some((d2, t2))) if d1 == d2 => t2.to_string(),
                _ => f,
            });
            let v = f.map_or_else(|| s.clone(), |f| format!("{s} → {f}"));
            out.push((t!("provenance.fact.started"), v, Role::Dim));
        }
        if self.facts.iter().any(|f| f.conflict.is_some()) {
            out.push((
                String::new(),
                format!("⚠ {}", t!("provenance.conflicts")),
                Role::Error,
            ));
        }
        out
    }

    fn changed(&self, area: Area, key: &str) -> bool {
        let Some(Compared { result: Ok(d), .. }) = &self.compare else {
            return false;
        };
        d.pairs
            .iter()
            .filter(|p| p.after == self.at)
            .flat_map(|p| &p.changes)
            .any(|c| c.area == area && c.key == key)
    }

    /// The head: what the statement is, who signed it, that nothing is verified, the compare.
    fn head(&self) -> Vec<Vec<(String, Role)>> {
        let e = self.entry();
        let kind = match &e.statement.predicate {
            Predicate::Provenance(p) => {
                t!("provenance.kind.slsa", "version" => if p.version == provenance::SlsaVersion::V1 { "1" } else { "0.2" })
            }
            Predicate::Vsa(_) => t!("provenance.kind.vsa"),
            Predicate::Bom { .. } => t!("provenance.kind.bom"),
            Predicate::Other { .. } => {
                t!("provenance.kind.other", "type" => e.statement.predicate_type)
            }
        };
        let mut first = vec![(kind, Role::Strong)];
        if self.a.entries.len() > 1 {
            first.push((
                format!("   {}", t!("provenance.statement_of", "at" => self.at + 1, "total" => self.a.entries.len())),
                Role::Dim,
            ));
        }
        if !self.a.issues.is_empty() {
            first.push((
                format!("   {}", tn!("provenance.issues", self.a.issues.len())),
                Role::Error,
            ));
        }
        let mut signer = vec![];
        if let Some(s) = &e.signer {
            signer.push((
                t!("provenance.signed_by", "identity" => s.identity),
                Role::Plain,
            ));
            if let Some(i) = s.get(provenance::Claim::Issuer) {
                signer.push((
                    format!(" · {}", t!("provenance.via", "issuer" => i)),
                    Role::Dim,
                ));
            }
        } else if let Some(k) = e.signatures.iter().find_map(|s| s.keyid.clone()) {
            signer.push((t!("provenance.signed_key", "key" => k), Role::Plain));
        } else if !e.signatures.is_empty() || e.public_key.is_some() {
            signer.push((t!("provenance.signed_nokey"), Role::Plain));
        } else {
            signer.push((t!("provenance.unsigned"), Role::Plain));
        }
        let mut out = vec![first, signer];
        if let Some(l) = e.log.first() {
            let when = l
                .integrated_time
                .map_or_else(|| "?".to_string(), |s| date(s.max(0)));
            let index = l.index.map_or_else(|| "?".to_string(), |i| i.to_string());
            out.push(vec![(
                t!("provenance.logged", "index" => index, "when" => when),
                Role::Dim,
            )]);
        }
        out.push(vec![
            (
                format!("⚠ {}", t!("provenance.not_verified")),
                Role::Warning,
            ),
            (
                format!("  {}", t!("provenance.not_verified_tip")),
                Role::Dim,
            ),
        ]);
        if let Some(c) = &self.compare {
            out.push(match &c.result {
                Err(e) => vec![(e.clone(), Role::Error)],
                Ok(d) => {
                    let mut line = vec![(
                        format!("{} ", t!("provenance.compared", "name" => c.name)),
                        Role::Plain,
                    )];
                    match d.pairs.iter().find(|p| p.after == self.at) {
                        None => line.push((tn!("provenance.change.unpaired", 1), Role::Dim)),
                        Some(p) if p.changes.is_empty() => {
                            line.push((t!("provenance.change.none"), Role::Plain))
                        }
                        Some(p) => {
                            for (area, key) in AREAS {
                                let n = p.changes.iter().filter(|c| c.area == area).count();
                                if n > 0 {
                                    line.push((
                                        format!(
                                            " · {}",
                                            tn!(&format!("provenance.change.{key}"), n)
                                        ),
                                        Role::Plain,
                                    ));
                                }
                            }
                        }
                    }
                    line
                }
            });
        }
        out
    }

    /// The details of the row picked, or the compare's changes: each a name and its value's
    /// runs, every run in the role its meaning gives it, never one read from the file's text.
    fn details(&self) -> Vec<Detail> {
        let kv = |k: String, v: String| (k, vec![(v, Role::Plain)]);
        let note = |v: String| (String::new(), vec![(v, Role::Dim)]);
        // A list's first item under its name, the next ones dim with none.
        let next = |k: String, v: String| {
            let r = if k.is_empty() { Role::Dim } else { Role::Plain };
            (k, vec![(v, r)])
        };
        let digests = |r: &Resource| {
            r.digest
                .iter()
                .map(|(a, d)| kv(a.clone(), d.clone()))
                .collect::<Vec<_>>()
        };
        if self.problems {
            return self
                .a
                .issues
                .iter()
                .take(MOST_ISSUES)
                // Each with the line it is on, as the old view had it.
                .map(|i| {
                    let at = i.line.map(|l| format!("{l}: ")).unwrap_or_default();
                    (String::new(), vec![(format!("⚠ {at}{}", i.message), Role::Error)])
                })
                .collect();
        }
        if self.changes
            && let Some(Compared { result: Ok(d), .. }) = &self.compare
        {
            let Some(p) = d.pairs.iter().find(|p| p.after == self.at) else {
                return vec![];
            };
            return p
                .changes
                .iter()
                .filter(|c| self.areas.is_empty() || self.areas.contains(area_key(c.area)))
                .take(MOST_CHANGES)
                .map(|c| {
                    let name = format!(
                        "{} {}",
                        t!(&format!("provenance.area.{}", area_key(c.area))),
                        c.key
                    );
                    let what = match c.kind {
                        ChangeKind::Added => (
                            format!("＋ {}", c.after.clone().unwrap_or_default()),
                            Role::Added,
                        ),
                        ChangeKind::Removed => (
                            format!("− {}", c.before.clone().unwrap_or_default()),
                            Role::Error,
                        ),
                        // Each side a run of its own, so an address on either is a link alone.
                        ChangeKind::Changed => {
                            return (
                                name,
                                vec![
                                    (c.before.clone().unwrap_or_default(), Role::Plain),
                                    (" → ".into(), Role::Plain),
                                    (c.after.clone().unwrap_or_default(), Role::Plain),
                                ],
                            );
                        }
                    };
                    (name, vec![what])
                })
                .collect();
        }
        let e = self.entry();
        let mut out = vec![];
        if let Predicate::Vsa(v) = &e.statement.predicate {
            let (mark, word, role) = match v.result.as_deref() {
                Some("PASSED") => ("✓", t!("provenance.vsa.passed"), Role::Added),
                Some("FAILED") => ("✗", t!("provenance.vsa.failed"), Role::Error),
                other => ("?", other.unwrap_or("?").to_string(), Role::Plain),
            };
            // The verdict in its colour, the levels after it.
            out.push((
                String::new(),
                vec![
                    (format!("{mark} {word}"), role),
                    (format!(": {}", v.levels.join(" ")), Role::Plain),
                ],
            ));
            out.push(kv(t!("provenance.vsa.verifier"), v.verifier.clone()));
            for (k, val) in [
                ("resource", &v.resource),
                ("policy", &v.policy),
                ("time", &v.time),
            ] {
                if let Some(val) = val {
                    out.push(kv(t!(&format!("provenance.vsa.{k}")), val.clone()));
                }
            }
            out.push(note(t!("provenance.vsa.note")));
            if self.col != Col::Out {
                return out;
            }
        } else if matches!(e.statement.predicate, Predicate::Other { .. }) && self.col != Col::Out {
            return vec![note(t!("provenance.other_note"))];
        }
        match self.col {
            Col::Build => {
                let Some(p) = self.prov() else { return out };
                for f in &self.facts {
                    let value = if matches!(fact_key(f).as_str(), "started" | "finished") {
                        when(&f.value)
                    } else {
                        f.value.clone()
                    };
                    let mut runs = vec![(value, Role::Plain)];
                    // Where a fact came from matters only when a certificate could have said it.
                    if e.signer.is_some() {
                        runs.push((
                            format!("  ({})", t!(&format!("provenance.from.{}", from_key(f)))),
                            Role::Dim,
                        ));
                    }
                    if let Some(c) = &f.conflict {
                        runs.push((
                            format!("  ⚠ {}", t!("provenance.conflict", "value" => c)),
                            Role::Error,
                        ));
                    }
                    out.push((t!(&format!("provenance.fact.{}", fact_key(f))), runs));
                }
                out.push(kv(t!("provenance.builder_id"), p.builder.id.clone()));
                out.push(kv(t!("provenance.build_type"), p.build_type.clone()));
                for (k, v) in &p.builder.version {
                    out.push(kv(t!("provenance.builder_version"), format!("{k} {v}")));
                }
                for (n, d) in p.builder.dependencies.iter().enumerate() {
                    let name = if n == 0 {
                        tn!("provenance.builder_deps", p.builder.dependencies.len())
                    } else {
                        String::new()
                    };
                    out.push(next(name, d.label().to_string()));
                }
                let mut tags: Vec<String> = [
                    (
                        "parameters",
                        p.completeness.as_ref().is_some_and(|c| c.parameters),
                    ),
                    (
                        "environment",
                        p.completeness.as_ref().is_some_and(|c| c.environment),
                    ),
                    (
                        "materials",
                        p.completeness.as_ref().is_some_and(|c| c.materials),
                    ),
                ]
                .into_iter()
                .filter(|(_, on)| *on)
                .map(|(k, _)| t!(&format!("provenance.complete.{k}")))
                .collect();
                if p.reproducible == Some(true) {
                    tags.push(t!("provenance.reproducible"));
                }
                if !tags.is_empty() {
                    out.push(kv("v0.2".into(), tags.join(" · ")));
                }
                for (k, v) in [("external", &p.external), ("internal", &p.internal)] {
                    if v.as_object().is_some_and(|o| !o.is_empty())
                        || !(v.is_null() || v.is_object())
                    {
                        let pretty = serde_json::to_string_pretty(v).unwrap_or_default();
                        for (n, l) in pretty.lines().take(MOST_PARAMETER_LINES).enumerate() {
                            let name = if n == 0 {
                                t!(&format!("provenance.{k}"))
                            } else {
                                String::new()
                            };
                            out.push(next(name, l.to_string()));
                        }
                    }
                }
            }
            Col::In => {
                let ins = self.inputs();
                let Some(&d) = ins.get(self.row) else {
                    return out;
                };
                let r = &self.prov().expect("inputs are provenance's").dependencies[d];
                out.push(kv(
                    t!("provenance.uri"),
                    r.uri.clone().unwrap_or_else(|| r.label().to_string()),
                ));
                out.extend(digests(r));
                if let Some(ep) = &r.entry_point {
                    out.push(kv(t!("provenance.fact.workflow"), ep.clone()));
                }
                if check::git_source(r).is_some() {
                    let s = self.source(d);
                    let place = s
                        .and_then(checkout)
                        .map(|c| format!(" · {}", c.display()))
                        .unwrap_or_default();
                    out.push(kv(
                        t!("provenance.checkout"),
                        format!("{}{place}", source_word(s)),
                    ));
                }
            }
            Col::Out => {
                let Some(&(by, i)) = self.outputs().get(self.row) else {
                    return out;
                };
                let r = if by {
                    &self.prov().expect("byproducts are provenance's").byproducts[i]
                } else {
                    &e.statement.subjects[i]
                };
                if let Some(u) = &r.uri {
                    out.push(kv(t!("provenance.uri"), u.clone()));
                }
                match self
                    .subjects
                    .get(i)
                    .and_then(|s| s.as_ref())
                    .filter(|_| !by)
                {
                    Some(Subject::Differs {
                        algorithm,
                        expected,
                        actual,
                        path,
                    }) => {
                        out.push(kv(
                            t!("provenance.named"),
                            format!("{algorithm}:{expected}"),
                        ));
                        out.push((
                            t!("provenance.on_disk"),
                            vec![(format!("{algorithm}:{actual}"), Role::Error)],
                        ));
                        out.push((String::new(), vec![(t!("provenance.differs_note"), Role::Error)]));
                        out.push(kv(t!("provenance.file"), path.display().to_string()));
                    }
                    Some(Subject::Matches { path, .. }) => {
                        out.extend(digests(r));
                        out.push(kv(t!("provenance.file"), path.display().to_string()));
                        out.push(note(t!("provenance.matches_note")));
                    }
                    Some(Subject::Large { path, .. } | Subject::Unreadable { path, .. }) => {
                        out.extend(digests(r));
                        out.push(kv(t!("provenance.file"), path.display().to_string()));
                    }
                    _ => out.extend(digests(r)),
                }
            }
        }
        out
    }

    /// The details as lines in roles: a name dim before its value's runs. A run that is a web
    /// address and nothing else is a link (the app shows it whole and asks before opening).
    fn detail_lines(&self) -> Vec<Vec<(String, Role)>> {
        self.details()
            .into_iter()
            .map(|(n, mut runs)| {
                for (v, r) in &mut runs {
                    if *r == Role::Plain
                        && (v.starts_with("https://") || v.starts_with("http://"))
                        && !v.contains(char::is_whitespace)
                    {
                        *r = Role::Link;
                    }
                }
                if n.is_empty() {
                    runs
                } else {
                    std::iter::once((format!("{n}: "), Role::Dim)).chain(runs).collect()
                }
            })
            .collect()
    }

    /// What the picked row can show in the panel: an output's file here, an input's checkout.
    fn target(&self) -> Option<PathBuf> {
        match self.col {
            Col::Out => {
                let &(by, i) = self.outputs().get(self.row)?;
                match self.subjects.get(i)?.as_ref()?.clone() {
                    Subject::Matches { path, .. }
                    | Subject::Differs { path, .. }
                    | Subject::Unreadable { path, .. }
                    | Subject::Large { path, .. }
                        if !by =>
                    {
                        Some(path)
                    }
                    _ => None,
                }
            }
            Col::In => {
                let d = *self.inputs().get(self.row)?;
                self.source(d).and_then(checkout).map(Path::to_path_buf)
            }
            Col::Build => None,
        }
    }

    /// Every statement decoded, as the desktop app's Statement tree had it: one statement's
    /// fields, or the statements as a list.
    fn decoded(&self) -> &(Vec<JsonNode>, Vec<u32>) {
        self.decoded.get_or_init(|| {
            let (mut out, mut roots) = (vec![], vec![]);
            if let [one] = self.a.entries.as_slice()
                && let Some(m) = one.statement.raw.as_object()
            {
                for (k, v) in m {
                    roots.push(flatten(k.clone(), v, &mut out));
                }
            } else {
                for (i, e) in self.a.entries.iter().enumerate() {
                    roots.push(flatten(format!("[{i}]"), &e.statement.raw, &mut out));
                }
            }
            (out, roots)
        })
    }

    /// How many roots the decoded tree has.
    fn decoded_roots(&self) -> u64 {
        if let [one] = self.a.entries.as_slice() {
            one.statement.raw.as_object().map_or(0, |m| m.len()) as u64
        } else {
            self.a.entries.len() as u64
        }
    }

    /// How many rows a table has, without making them.
    fn row_count(&self, col: Col) -> usize {
        match col {
            Col::In => self.inputs().len().max(1),
            Col::Out => self.outputs().len().max(1),
            Col::Build => self.build_rows().len(),
        }
    }

    /// A table's rows in `range`, each its cells as runs: only those are made.
    fn rows(&self, col: Col, range: std::ops::Range<usize>) -> Vec<Vec<Vec<(String, Role)>>> {
        let rows = self.rows_of(col, range.clone());
        if !rows.is_empty() || col == Col::Build || range.start > 0 || range.is_empty() {
            return rows;
        }
        let none = if col == Col::In {
            t!("provenance.no_inputs")
        } else {
            t!("provenance.no_outputs")
        };
        vec![vec![vec![], vec![(none, Role::Dim)]]]
    }

    fn rows_of(&self, col: Col, range: std::ops::Range<usize>) -> Vec<Vec<Vec<(String, Role)>>> {
        let (skip, take) = (range.start, range.len());
        match col {
            Col::In => self
                .inputs()
                .into_iter()
                .skip(skip)
                .take(take)
                .map(|d| {
                    let p = self.prov().expect("inputs are provenance's");
                    let r = &p.dependencies[d];
                    let git = check::git_source(r).is_some();
                    let s = self.source(d);
                    let (mark, tone) = match s {
                        Some(check::Source::OnBranch { .. } | check::Source::Ahead { .. }) => {
                            ("●", Tone::Green)
                        }
                        Some(check::Source::Elsewhere { .. }) => ("◐", Tone::Grey),
                        Some(_) => ("○", Tone::Grey),
                        None => ("·", Tone::Grey),
                    };
                    let mut name = vec![(view::input_label(r), Role::Plain)];
                    if self.changed(Area::Dependency, &diff::dependency_key(r)) {
                        name.push((" Δ".into(), Role::Error));
                    }
                    if r.config_source {
                        name.push((format!("  {}", t!("provenance.config_source")), Role::Dim));
                    }
                    // The word after the name, as the old views had it: a column of its own is
                    // cut short in a narrow table.
                    if git {
                        name.push((format!("  {}", source_word(s)), Role::Dim));
                    }
                    vec![vec![(mark.to_string(), role(tone))], name]
                })
                .collect(),
            Col::Build => self
                .build_rows()
                .into_iter()
                .skip(skip)
                .take(take)
                .map(|(k, v, r)| vec![vec![(k, Role::Dim)], vec![(v, r)]])
                .collect(),
            Col::Out => self
                .outputs()
                .into_iter()
                .skip(skip)
                .take(take)
                .map(|(by, i)| {
                    if by {
                        let r = &self.prov().expect("byproducts are provenance's").byproducts[i];
                        return vec![
                            vec![("·".into(), Role::Dim)],
                            vec![
                                (r.label().to_string(), Role::Plain),
                                (format!("  {}", t!("provenance.byproduct")), Role::Dim),
                            ],
                        ];
                    }
                    let s = &self.entry().statement.subjects[i];
                    let r = self.subjects.get(i).and_then(|r| r.as_ref());
                    let (mark, tone) = match r {
                        None => ("…", Tone::Grey),
                        Some(Subject::Matches { .. }) => ("✓", Tone::Green),
                        Some(Subject::Differs { .. }) => ("✗", Tone::Red),
                        Some(Subject::Unreadable { .. }) => ("!", Tone::Red),
                        Some(Subject::Missing) => ("?", Tone::Grey),
                        Some(Subject::Large { .. }) => ("↵", Tone::Grey),
                        Some(Subject::CannotCheck { .. }) => ("–", Tone::Grey),
                    };
                    let mut name = vec![(s.label().to_string(), Role::Plain)];
                    if self.changed(Area::Subject, s.label()) {
                        name.push((" Δ".into(), Role::Error));
                    }
                    name.push((format!("  {}", subject_word(r, s)), role(tone)));
                    vec![vec![(mark.to_string(), role(tone))], name]
                })
                .collect(),
        }
    }

    fn col_of(&self, block: u32) -> Option<Col> {
        match block {
            INPUTS => Some(Col::In),
            BUILD => Some(Col::Build),
            OUTPUTS => Some(Col::Out),
            _ => None,
        }
    }

    fn compare_with(&mut self, n: u32) {
        let Some(Source::Path(old)) = self.files.source(n) else {
            return;
        };
        let name = old
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let result = if crate::cloud::unasked(&old) {
            Err(format!("{}: {}", old.display(), t!("cloud.online_only")))
        } else {
            provenance::load(&old)
                .map(|before| diff::diff(&before, &self.a))
                .map_err(|e| e.to_string())
        };
        self.compare = Some(Compared { name, result });
        self.changes = true;
        self.revision += 1;
    }

    /// The statement's BOM, in place of the flow, with a button back.
    #[cfg(feature = "bom")]
    fn open_bom(&mut self) -> Result<Next, Error> {
        if !crate::modules::on("bom") {
            return Ok(Next::Same);
        }
        let name = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file = view::bom_file(self.entry(), &name)?;
        let mut b = super::bom::BomPreview::open_path(&file, self.files.clone(), BOM_BASE)?;
        b.back = true;
        b.wide = self.wide;
        self.bom = Some(Box::new(b));
        Ok(Next::View)
    }
}

impl std::fmt::Debug for ProvenancePreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvenancePreview")
            .field("path", &self.path)
            .finish()
    }
}

const AREAS: [(Area, &str); 5] = [
    (Area::Builder, "builder"),
    (Area::Parameter, "parameters"),
    (Area::Dependency, "dependencies"),
    (Area::Subject, "subjects"),
    (Area::Signer, "signer"),
];

fn area_key(a: Area) -> &'static str {
    match a {
        Area::Builder => "builder",
        Area::Parameter => "parameter",
        Area::Dependency => "dependency",
        Area::Subject => "subject",
        Area::Signer => "signer",
    }
}

fn area_id(a: Area) -> &'static str {
    match a {
        Area::Builder => "area:builder",
        Area::Parameter => "area:parameter",
        Area::Dependency => "area:dependency",
        Area::Subject => "area:subject",
        Area::Signer => "area:signer",
    }
}

fn role(t: Tone) -> Role {
    match t {
        Tone::Green => Role::Added,
        Tone::Yellow => Role::Warning,
        Tone::Red => Role::Error,
        Tone::Grey | Tone::Muted => Role::Dim,
    }
}

/// A fact's key as the catalogue names it (`provenance.fact.<key>`), as serde writes it.
fn fact_key(f: &Fact) -> String {
    serde_json::to_value(f.key)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn from_key(f: &Fact) -> String {
    serde_json::to_value(f.from)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Seconds since 1970 as local date and time, in the language's digits.
fn date(secs: i64) -> String {
    crate::i18n::digits(crate::clock::local(secs, "%Y-%m-%d %H:%M").unwrap_or_default())
}

/// An RFC 3339 time as local time, as the panels show dates; anything else as it is.
fn when(s: &str) -> String {
    crate::clock::rfc3339(s).map_or_else(|| s.to_string(), |t| date(t.max(0)))
}

fn checkout(s: &check::Source) -> Option<&Path> {
    match s {
        check::Source::OnBranch { checkout, .. }
        | check::Source::Ahead { checkout, .. }
        | check::Source::Elsewhere { checkout }
        | check::Source::Missing { checkout } => Some(checkout),
        check::Source::NoCheckout => None,
    }
}

fn source_word(s: Option<&check::Source>) -> String {
    match s {
        None => String::new(),
        Some(check::Source::OnBranch { behind: 0, .. }) => t!("provenance.source.on_head"),
        Some(check::Source::OnBranch { behind, .. }) => {
            tn!("provenance.source.behind", *behind)
        }
        Some(check::Source::Ahead { ahead, .. }) => tn!("provenance.source.ahead", *ahead),
        Some(check::Source::Elsewhere { .. }) => t!("provenance.source.elsewhere"),
        Some(check::Source::Missing { .. }) => t!("provenance.source.missing"),
        Some(check::Source::NoCheckout) => t!("provenance.source.no_checkout"),
    }
}

fn subject_word(r: Option<&Subject>, s: &Resource) -> String {
    match r {
        None => t!("provenance.subject.checking"),
        Some(Subject::Matches { .. }) => t!("provenance.subject.matches"),
        Some(Subject::Differs { .. }) => t!("provenance.subject.differs"),
        Some(Subject::Missing) => t!("provenance.subject.missing"),
        Some(Subject::Large { size, .. }) => {
            t!("provenance.subject.large", "size" => crate::settings::human(*size))
        }
        Some(Subject::Unreadable { message, .. }) => {
            t!("provenance.subject.unreadable", "message" => message)
        }
        Some(Subject::CannotCheck {
            why: CannotCheck::Image,
        }) => t!("provenance.subject.image"),
        Some(Subject::CannotCheck {
            why: CannotCheck::NoDigest,
        }) => t!("provenance.subject.no_digest"),
        Some(Subject::CannotCheck {
            why: CannotCheck::Algorithms(a),
        }) => {
            let a = if a.is_empty() {
                s.digest.keys().cloned().collect()
            } else {
                a.clone()
            };
            t!("provenance.subject.algorithms", "algorithms" => a.join(", "))
        }
    }
}

/// Runs of text as a line of the arena.
fn line<'s>(out: &mut Arena<'s>, runs: &[(String, Role)]) -> u32 {
    let spans: Vec<Span<'s>> = runs
        .iter()
        .map(|(t, r)| Span {
            text: out.make(format_args!("{t}")),
            role: *r,
            link: None,
        })
        .collect();
    out.line(spans)
}

impl Preview for ProvenancePreview {
    fn open(files: Files, _: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        Ok((ProvenancePreview::open(files, offer)?, Kind::Blocks))
    }

    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        // Search reads provenance with its own reader, as before.
        Err(Error::Failed("no text".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        #[cfg(feature = "bom")]
        if let Some(b) = &mut self.bom {
            if matches!(event, Event::Press("back", _)) {
                self.bom = None;
                self.revision += 1;
                return Ok(Next::View);
            }
            return b.event(event);
        }
        match event {
            Event::Tick => Ok(if self.poll() { Next::View } else { Next::Same }),
            Event::Press(id, _) => {
                match id {
                    "prev" if self.at > 0 => self.show(self.at - 1),
                    "next" if self.at + 1 < self.a.entries.len() => self.show(self.at + 1),
                    "compare" if self.compare.is_some() => {
                        self.compare = None;
                        self.changes = false;
                        self.revision += 1;
                    }
                    "compare" => return Ok(Next::PickFile(t!("provenance.pick_earlier"))),
                    "changes" if self.compare.is_some() => {
                        self.changes = !self.changes;
                        self.problems = false;
                    }
                    "show" => return Ok(self.target().map_or(Next::Same, Next::Show)),
                    "problems" if !self.a.issues.is_empty() => self.problems = !self.problems,
                    "check" => match self.outputs().get(self.row) {
                        Some(&(false, i))
                            if self.col == Col::Out
                                && matches!(
                                    self.subjects.get(i),
                                    Some(Some(Subject::Large { .. }))
                                ) =>
                        {
                            self.check_now(i)
                        }
                        _ => return Ok(Next::Same),
                    },
                    id if id.starts_with("area:") => {
                        let Some(key) = AREAS
                            .iter()
                            .map(|(a, _)| area_key(*a))
                            .find(|k| Some(*k) == id.strip_prefix("area:"))
                        else {
                            return Ok(Next::Same);
                        };
                        if !self.areas.remove(key) {
                            self.areas.insert(key);
                        }
                        self.changes = true;
                    }
                    #[cfg(feature = "bom")]
                    "bom" if matches!(self.entry().statement.predicate, Predicate::Bom { .. }) => {
                        return self.open_bom();
                    }
                    _ => return Ok(Next::Same),
                }
                self.revision += 1;
                Ok(Next::View)
            }
            Event::Picked(Some(n)) => {
                self.compare_with(n);
                Ok(Next::View)
            }
            // The cursor rests on a row: its details, as the cursor moves.
            Event::Point(block, Target::Row(r)) => {
                let Some(col) = self.col_of(block) else {
                    return Ok(Next::Same);
                };
                if (col, r as usize) == (self.col, self.row) && !self.changes && !self.problems {
                    return Ok(Next::Same);
                }
                (self.col, self.row) = (col, r as usize);
                self.changes = false;
                self.problems = false;
                self.detail_revision += 1;
                Ok(Next::View)
            }
            // Enter, as before: a large output is checked; an output's file or a source's
            // checkout is shown in the panel.
            Event::Pick(block, Target::Row(r)) => {
                let Some(col) = self.col_of(block) else {
                    return Ok(Next::Same);
                };
                (self.col, self.row) = (col, r as usize);
                self.changes = false;
                self.problems = false;
                self.detail_revision += 1;
                if col == Col::Out
                    && let Some(&(false, i)) = self.outputs().get(self.row)
                    && matches!(self.subjects.get(i), Some(Some(Subject::Large { .. })))
                {
                    self.check_now(i);
                    return Ok(Next::View);
                }
                Ok(self.target().map_or(Next::View, Next::Show))
            }
            _ => Ok(Next::Same),
        }
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        #[cfg(feature = "bom")]
        if let Some(b) = &self.bom {
            return b.view(out);
        }
        let rev = self.revision;
        let root = out.block(
            SPLIT,
            rev,
            Block::Split {
                across: false,
                children: 0..0,
                shares: 0..0,
            },
        );
        let mut kids = vec![];

        let start = out.lines.len() as u32;
        for l in self.head() {
            line(out, &l);
        }
        let lines = start..out.lines.len() as u32;
        kids.push(out.block(HEAD, rev, Block::Note { lines }));

        let start = out.buttons.len() as u32;
        let many = self.a.entries.len() > 1;
        let push = |out: &mut Arena<'s>,
                    id: &'static str,
                    label: String,
                    key: &'static str,
                    enabled: bool| {
            let label = out.make(format_args!("{label}"));
            out.buttons.push(Button {
                id: id.into(),
                label,
                key: key.into(),
                enabled,
                prompt: "".into(),
                ..Default::default()
            });
        };
        if many {
            push(out, "prev", t!("provenance.prev"), "[", self.at > 0);
            push(
                out,
                "next",
                t!("provenance.next"),
                "]",
                self.at + 1 < self.a.entries.len(),
            );
        }
        let comparing = self.compare.is_some();
        push(
            out,
            "compare",
            if comparing {
                t!("provenance.stop_compare")
            } else {
                t!("provenance.compare")
            },
            "c",
            true,
        );
        if comparing {
            push(out, "changes", t!("provenance.changes"), "x", true);
        }
        if !self.a.issues.is_empty() {
            let on = if self.problems { "✓ " } else { "" };
            push(
                out,
                "problems",
                format!("{on}{}", tn!("provenance.issues", self.a.issues.len())),
                "i",
                true,
            );
        }
        if let Some(Compared { result: Ok(d), .. }) = &self.compare
            && let Some(p) = d.pairs.iter().find(|p| p.after == self.at)
        {
            for (area, k) in AREAS {
                let n = p.changes.iter().filter(|c| c.area == area).count();
                if n > 0 {
                    let on = if self.areas.contains(area_key(area)) {
                        "✓ "
                    } else {
                        ""
                    };
                    let id = area_id(area);
                    push(
                        out,
                        id,
                        format!("{on}{}", tn!(&format!("provenance.change.{k}"), n)),
                        "",
                        true,
                    );
                }
            }
        }
        if self.col == Col::Out
            && matches!(self.outputs().get(self.row), Some(&(false, i)) if matches!(self.subjects.get(i), Some(Some(Subject::Large { .. }))))
        {
            push(out, "check", t!("provenance.subject.check"), "e", true);
        }
        if self.target().is_some() {
            let label = if self.col == Col::In {
                t!("provenance.open_checkout")
            } else {
                t!("bom.show_file")
            };
            push(out, "show", label, "v", true);
        }
        #[cfg(feature = "bom")]
        if matches!(self.entry().statement.predicate, Predicate::Bom { .. })
            && crate::modules::on("bom")
        {
            push(out, "bom", t!("provenance.open_bom"), "o", true);
        }
        let buttons = start..out.buttons.len() as u32;
        kids.push(out.block(BUTTONS, rev, Block::Buttons { buttons }));

        // The flow: three tables, side by side when there is room; the statement as JSON.
        let labels = {
            let a = out.make(format_args!("{}", t!("provenance.flow")));
            let b = out.make(format_args!("{}", t!("provenance.statement")));
            out.texts([a, b, "JSON".into()])
        };
        let main = out.block(
            MAIN,
            0,
            Block::Tabs {
                labels,
                children: 0..0,
                shown: 0,
            },
        );
        kids.push(main);
        let cols: &[Col] = if self.prov().is_some() {
            &[Col::In, Col::Build, Col::Out]
        } else {
            &[Col::Out]
        };
        let flow = out.block(
            FLOW,
            rev,
            Block::Split {
                across: self.wide,
                children: 0..0,
                shares: 0..0,
            },
        );
        let mut tables = vec![];
        for &c in cols {
            let (id, heads) = match c {
                Col::In => (INPUTS, vec![String::new(), t!("provenance.inputs")]),
                Col::Build => (BUILD, vec![t!("provenance.build"), String::new()]),
                Col::Out => (OUTPUTS, vec![String::new(), t!("provenance.outputs")]),
            };
            let made: Vec<_> = heads
                .iter()
                .map(|h| out.make(format_args!("{h}")))
                .collect();
            let columns = out.texts(made);
            let rows = self.row_count(c) as u64;
            tables.push(out.block(
                id,
                rev,
                Block::Table {
                    columns,
                    rows: Count::Exact(rows),
                    sorted: None,
                    query: None,
                },
            ));
        }
        let at = out.children.len() as u32;
        out.children.extend(tables.iter().copied());
        let sh = out.shares.len() as u32;
        out.shares.extend(match tables.len() {
            3 => vec![34, 30, 36],
            _ => vec![100],
        });
        if let Block::Split {
            children, shares, ..
        } = &mut out.blocks[flow as usize].block
        {
            *children = at..at + tables.len() as u32;
            *shares = sh..out.shares.len() as u32;
        }
        let json = out.text("json");
        let statement = out.block(
            STATEMENT,
            self.generation as u32,
            Block::Text {
                lines: Count::Exact(self.statement.len() as u64),
                language: json,
                wrap: false,
                header: None,
            },
        );
        let value = out.make(format_args!(""));
        let columns = out.texts([value]);
        let tree = out.block(
            DECODED,
            0,
            Block::Tree {
                columns,
                roots: Count::Exact(self.decoded_roots()),
                sorted: None,
            },
        );
        let at = out.children.len() as u32;
        out.children.extend([flow, tree, statement]);
        if let Block::Tabs { children, .. } = &mut out.blocks[main as usize].block {
            *children = at..at + 3;
        }

        let none = out.text("");
        kids.push(out.block(
            FIELDS,
            rev + self.detail_revision,
            Block::Text {
                lines: Count::Exact(self.detail_lines().len() as u64),
                language: none,
                wrap: true,
                header: None,
            },
        ));

        let at = out.children.len() as u32;
        let n = kids.len() as u32;
        out.children.extend(kids);
        let sh = out.shares.len() as u32;
        // The desktop app's lines are taller next to its buttons: more room for the head there.
        out.shares.extend(if self.desktop {
            [20, 8, 42, 30]
        } else {
            [12, 4, 54, 30]
        });
        if let Block::Split {
            children, shares, ..
        } = &mut out.blocks[root as usize].block
        {
            *children = at..at + n;
            *shares = sh..sh + 4;
        }
        out.head.busy = self.busy();
        out.head.follow = true;
        // The table of the row picked has the focus, at that row.
        let focus = match self.col {
            Col::In => INPUTS,
            Col::Build => BUILD,
            Col::Out => OUTPUTS,
        };
        if let Some(i) = out.blocks.iter().position(|p| p.id == focus) {
            out.head.focus = Some((i as u32, Target::Row(self.row as u64)));
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        #[cfg(feature = "bom")]
        if let Some(b) = &mut self.bom {
            return b.fetch(block, revision, want);
        }
        self.got = match want {
            Want::Rows(range) => {
                let col = self
                    .col_of(block)
                    .ok_or(Error::Failed("no such table".into()))?;
                if revision != self.revision {
                    return Err(Error::Stale);
                }
                let n = self.row_count(col);
                let a = (range.start as usize).min(n);
                let b =
                    (range.end.min(range.start.saturating_add(super::MAX_ROWS)) as usize).min(n);
                Got::Rows(col, a..b.max(a))
            }
            Want::Children(parent, range) if block == DECODED => {
                let (nodes, roots) = self.decoded();
                let all: &[u32] = match parent {
                    None => roots,
                    Some(p) => nodes.get(p as usize).map_or(&[], |n| &n.children),
                };
                let a = (range.start as usize).min(all.len());
                let b = (range.end.min(range.start.saturating_add(super::MAX_NODES)) as usize)
                    .min(all.len());
                Got::Decoded(all[a..b.max(a)].to_vec())
            }
            Want::Lines(range) if block == FIELDS => {
                if revision != self.revision + self.detail_revision {
                    return Err(Error::Stale);
                }
                let all = self.detail_lines();
                let a = (range.start as usize).min(all.len());
                let b = (range.end.min(range.start.saturating_add(super::MAX_LINES)) as usize)
                    .min(all.len());
                Got::Details(all[a..b.max(a)].to_vec())
            }
            Want::Lines(range) if block == STATEMENT => {
                if revision != self.generation as u32 {
                    return Err(Error::Stale);
                }
                let n = self.statement.len();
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
        #[cfg(feature = "bom")]
        if let Some(b) = &self.bom {
            return b.chunk(out);
        }
        match &self.got {
            Got::None => {}
            Got::Rows(col, r) => {
                out.got = super::Got::Rows;
                for row in &self.rows(*col, r.clone()) {
                    let start = out.lines.len() as u32;
                    for cell in row {
                        line(out, cell);
                    }
                    out.rows.push(start..out.lines.len() as u32);
                }
            }
            Got::Decoded(ids) => {
                out.got = super::Got::Nodes;
                let nodes = &self.decoded().0;
                for &i in ids {
                    let n = &nodes[i as usize];
                    let start = out.spans.len() as u32;
                    out.spans.push(Span {
                        text: n.key.as_str().into(),
                        role: Role::Strong,
                        link: None,
                    });
                    let label = start..out.spans.len() as u32;
                    let cells = out.texts([n.value.as_str()]);
                    out.nodes.push(super::Node {
                        id: i as u64,
                        label,
                        cells,
                        children: Count::Exact(n.children.len() as u64),
                    });
                }
            }
            Got::Details(lines) => {
                out.got = super::Got::Lines;
                for l in lines {
                    let spans: Vec<Span<'s>> = l
                        .iter()
                        .map(|(t, r)| Span {
                            text: t.as_str().into(),
                            role: *r,
                            link: (*r == Role::Link && t.len() <= 2048).then(|| t.as_str().into()),
                        })
                        .collect();
                    out.line(spans);
                }
            }
            Got::Lines(r) => {
                out.got = super::Got::Lines;
                for l in &self.statement[r.clone()] {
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

#[cfg(test)]
mod tests;
