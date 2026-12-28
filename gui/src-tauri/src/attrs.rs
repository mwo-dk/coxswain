//! Permissions and dates in bulk (coxswain-core's `attrs`): the plan, then the run, each on a
//! thread, one at a time; the page asks how far it is and can stop it.

use coxswain_core::attrs::{self, Plan, Progress, Spec};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use crate::Res;
use crate::runs::{Planned, Runs, Turn};

static RUN: Runs<Progress> = Runs::new();
static PLAN: Planned<Plan> = Planned::new();

fn begin() -> Res<Turn<Progress>> {
    RUN.begin(Progress::default(), coxswain_core::t!("attrs.busy"))
}

/// A plan's rows as the page shows them: the path, and before → after as text.
#[derive(Serialize)]
pub struct Shown {
    plan: Plan,
    rows: Vec<(String, String, String)>,
}

#[tauri::command]
pub async fn attrs_plan(roots: Vec<PathBuf>, spec: Spec, base: PathBuf) -> Res<Shown> {
    let plan = begin()?.run(move |r| attrs::plan(&roots, &spec, &base, &r.stop, &r.at)).await??;
    PLAN.keep(&plan);
    let rows = plan
        .rows
        .iter()
        .map(|r| {
            let mode = if r.before.mode != r.after.mode { format!("{} → {}", attrs::show_mode(r.before.mode), attrs::show_mode(r.after.mode)) } else { String::new() };
            let date = if r.before.modified != r.after.modified { format!("{} → {}", attrs::show_date(r.before.modified), attrs::show_date(r.after.modified)) } else { String::new() };
            (r.path.to_string_lossy().into_owned(), mode, date)
        })
        .collect();
    Ok(Shown { plan, rows })
}

#[derive(Serialize)]
pub struct Changed {
    summary: String,
    failed: Vec<String>,
}

#[tauri::command]
pub async fn attrs_apply(token: u64, ctx: tauri::State<'_, crate::Ctx>) -> Res<Changed> {
    let turn = begin()?;
    let plan = PLAN.take(|p| p.token == token)?;
    let done = turn.run(move |r| attrs::apply(&plan, &r.stop, &r.at)).await??;
    let out = Changed { summary: done.summary(), failed: done.failed.clone() };
    if !done.record.is_empty() {
        ctx.remember(done.record);
    }
    Ok(out)
}

#[tauri::command]
pub fn attrs_progress() -> Option<usize> {
    RUN.now().map(|r| r.at.files.load(Ordering::Relaxed))
}

#[tauri::command]
pub fn attrs_stop() {
    RUN.stop();
}
