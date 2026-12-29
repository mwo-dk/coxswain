//! Find and replace across files (coxswain-core's `replace`): the plan, then the run, each on a
//! thread, one at a time; the page asks how far it is and can stop it.

use coxswain_core::replace::{self, Pick, Plan, Progress, Query};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use crate::Res;
use crate::runs::{Planned, Runs, Turn};

static RUN: Runs<Progress> = Runs::new();
static PLAN: Planned<Plan> = Planned::new();

fn begin() -> Res<Turn<Progress>> {
    RUN.begin(Progress::default(), coxswain_core::t!("replace.busy"))
}

/// What `query` would change in `roots` (files, and folders walked through).
#[tauri::command]
pub async fn replace_plan(roots: Vec<PathBuf>, query: Query) -> Res<Plan> {
    let plan = begin()?.run(move |r| replace::plan(&roots, &query, &r.stop, &r.at)).await??;
    PLAN.keep(&plan);
    Ok(plan)
}

#[derive(Serialize)]
pub struct Replaced {
    summary: String,
    failed: Vec<String>,
    files: usize,
}

/// Write the ticked changes; what can be undone is kept for Ctrl+Z.
#[tauri::command]
pub async fn replace_apply(picks: Vec<Pick>, token: u64, ctx: tauri::State<'_, crate::Ctx>) -> Res<Replaced> {
    let turn = begin()?;
    let plan = PLAN.take(|p| p.token == token)?;
    let done = turn.run(move |r| replace::apply(&plan, &picks, &r.stop, &r.at)).await??;
    let out = Replaced { summary: done.summary(), failed: done.failed.clone(), files: done.files };
    if !done.record.is_empty() {
        ctx.remember(done.record);
    }
    Ok(out)
}

/// Files looked at (or written) and changes found (or made) so far; nothing when none runs.
#[tauri::command]
pub fn replace_progress() -> Option<(usize, usize)> {
    RUN.now().map(|r| (r.at.files.load(Ordering::Relaxed), r.at.changes.load(Ordering::Relaxed)))
}

/// Stop the plan or run under way: a plan keeps what it found, a run the files it wrote.
#[tauri::command]
pub fn replace_stop() {
    RUN.stop();
}
