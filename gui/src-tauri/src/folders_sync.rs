//! Make one side like the other (coxswain-core's `compare::sync`), from Compare folders' menu:
//! the plan, then the run, each on a thread, one at a time; the page asks how far it is and can
//! stop it. The two folders are the compare's own, never the page's.

use coxswain_core::compare::sync::{self, Plan, Progress};
use serde::Serialize;
use std::sync::atomic::Ordering;

use crate::Res;
use crate::runs::{Planned, Runs, Turn};

static RUN: Runs<Progress> = Runs::new();
static PLAN: Planned<Plan> = Planned::new();

fn begin() -> Res<Turn<Progress>> {
    RUN.begin(Progress::default(), coxswain_core::t!("sync.busy"))
}

/// A plan as the page shows it: its line, and each step's word, path, and whether it is a
/// folder or replaces something newer.
#[derive(Serialize)]
pub struct Shown {
    plan: Plan,
    summary: String,
    rows: Vec<(String, String, bool, bool)>,
}

/// Why the side `to` (0 left, 1 right) cannot be made like the other, if it cannot.
#[tauri::command]
pub async fn sync_check(to: usize) -> Res<()> {
    let f = crate::compare::folders()?;
    let to = to.min(1);
    crate::blocking(move || sync::check(&f.roots[1 - to], &f.roots[to])).await
}

/// Plan making side `to` like the other; with `delete`, what is only on `to` goes too.
#[tauri::command]
pub async fn sync_plan(to: usize, delete: bool) -> Res<Shown> {
    let f = crate::compare::folders()?;
    let to = to.min(1);
    let (from, dest, mode) = (f.roots[1 - to].clone(), f.roots[to].clone(), f.mode);
    let plan = begin()?.run(move |r| sync::plan(&from, &dest, mode, delete, &r.stop, &r.at)).await??;
    PLAN.keep(&plan);
    let rows = plan.rows.iter().map(|r| (r.act.label(), r.shown(), r.older, r.act == sync::Act::Delete)).collect();
    Ok(Shown { summary: plan.summary(), plan, rows })
}

#[derive(Serialize)]
pub struct Done {
    summary: String,
    failed: Vec<String>,
}

#[tauri::command]
pub async fn sync_apply(token: u64, ctx: tauri::State<'_, crate::Ctx>) -> Res<Done> {
    let turn = begin()?;
    let plan = PLAN.take(|p| p.token == token)?;
    let done = turn.run(move |r| sync::apply(&plan, &r.stop, &r.at)).await??;
    let mut summary = done.summary();
    if let Some(k) = done.kept_text() {
        summary += &format!(" · {k}");
    }
    let out = Done { summary, failed: done.failed.clone() };
    if !done.record.is_empty() {
        ctx.remember(done.record);
    }
    Ok(out)
}

#[tauri::command]
pub fn sync_progress() -> Option<usize> {
    RUN.now().map(|r| r.at.files.load(Ordering::Relaxed))
}

#[tauri::command]
pub fn sync_stop() {
    RUN.stop();
}
