//! *Scan for viruses* in the desktop app (coxswain-core's `viruses`): the question before it,
//! the scan on a thread with its progress for the status line and Stop, and what to do with
//! each file found.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use coxswain_core::t;
use coxswain_core::viruses::{self, Choice, Finding, Report, Said};
use serde::Serialize;

use crate::Res;
use crate::runs::Runs;

/// What a scan of `paths` would do, for the question before it; or why it cannot run.
#[derive(Serialize)]
pub struct Plan {
    files: usize,
    text: String,
    missing: Option<String>,
    /// Scanning is off in Settings.
    off: bool,
}

#[tauri::command]
pub async fn viruses_plan(paths: Vec<PathBuf>, ctx: tauri::State<'_, crate::Ctx>) -> Res<Plan> {
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || match viruses::plan(&cfg, &paths) {
        Ok(p) => Plan { files: p.files, text: p.text, missing: None, off: false },
        Err(e) => Plan { files: 0, text: String::new(), missing: Some(e), off: !cfg.virus_scan },
    })
    .await
    .map_err(|e| e.to_string())
}

/// What a scan under way said last, for the status line.
pub static SCAN: Runs<Mutex<String>> = Runs::new();

/// Scan `paths`; one scan at a time in the app. The report, with the database it used.
#[tauri::command]
pub async fn viruses_run(paths: Vec<PathBuf>, ctx: tauri::State<'_, crate::Ctx>) -> Res<Report> {
    let cfg = ctx.cfg().preview.clone();
    let turn = SCAN.begin(Mutex::new(t!("viruses.busy_start")), t!("viruses.busy_already"))?;
    let run = turn.run.clone();
    let image = cfg.images.get(viruses::TOOL).cloned().unwrap_or_default();
    let result = turn
        .run(move |r| {
            viruses::scan(&cfg, &paths, &r.stop, |s| {
                let line = match s {
                    Said::Pulling(l) => coxswain_core::images::pulling_line(&image, l),
                    Said::Updating(l) => format!("{} · {l}", t!("viruses.updating")),
                    Said::Scanned(n, all) => t!("viruses.busy", "n" => n, "all" => all),
                };
                r.set(|p| *p = line);
            })
        })
        .await;
    if let Ok((_, _, image)) = viruses::how(&ctx.cfg().preview) {
        let now = coxswain_core::fs::now();
        let _ = ctx.edit(|st| coxswain_core::images::used(st, &image, now));
    }
    if run.stop.load(Ordering::Relaxed) {
        return Err(t!("viruses.stopped"));
    }
    let report = result??;
    // What was found, each file as it was then, kept here: what is done to them is chosen in
    // the window, but which files they are is never taken from it.
    *FOUND.lock().unwrap() = report.found.clone();
    Ok(report)
}

/// The files the last scan found, with their identity (`Finding::id`).
static FOUND: Mutex<Vec<Finding>> = Mutex::new(Vec::new());

#[tauri::command]
pub fn viruses_progress() -> Option<String> {
    SCAN.progress()
}

/// Stop the scan under way: its container is killed.
#[tauri::command]
pub fn viruses_stop() {
    SCAN.stop();
}

/// What was done with the files found.
#[derive(Serialize)]
pub struct Done {
    bin: usize,
    quarantine: usize,
    left: usize,
    failed: Vec<String>,
}

/// Do with each file the last scan found what the user chose for it, by its place in the list.
#[tauri::command]
pub async fn viruses_act(choices: Vec<Choice>) -> Res<Done> {
    let found = std::mem::take(&mut *FOUND.lock().unwrap());
    crate::blocking(move || {
        let mut d = Done { bin: 0, quarantine: 0, left: 0, failed: vec![] };
        coxswain_core::fs::waits_once(|| {
            for (f, c) in found.iter().zip(&choices) {
                match viruses::act(f, *c) {
                    Ok(_) if *c == Choice::Bin => d.bin += 1,
                    Ok(_) if *c == Choice::Quarantine => d.quarantine += 1,
                    Ok(_) => d.left += 1,
                    Err(e) => {
                        d.left += 1;
                        d.failed.push(e);
                    }
                }
            }
        });
        Ok(d)
    })
    .await
}

/// What a report comes to (`viruses::summary`), its notes (`viruses::notes`) and the
/// quarantine folder, for the status line and the dialog of what was found.
#[tauri::command]
pub fn viruses_facts(report: Report) -> (String, Vec<String>, String) {
    (viruses::summary(&report), viruses::notes(&report), viruses::quarantine_dir().map(|d| d.display().to_string()).unwrap_or_default())
}
