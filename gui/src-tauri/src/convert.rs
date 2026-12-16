//! The desktop app's commands over the previews made by external tools
//! (`coxswain_core::convert`, which runs them for both apps' previews): Settings → Previews →
//! Preview tools, pulls of the images, the thumbnails, and the jobs that make files (*Make PDF
//! searchable*, *Convert video or audio*, *Convert or edit pictures*, the exports).

use coxswain_core::t;
use serde::Serialize;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::Stdio;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

pub(crate) use coxswain_core::convert::{cache_dir, cache_name, previews_dir, USED};
use coxswain_core::convert::{last_lines, made, Converted, Engine};
use coxswain_core::tools::container_runtime as runtime;

type Res<T> = Result<T, String>;

/// The ways `tool` can run here, in the order of preference; the first available one is the
/// default.
#[tauri::command]
pub async fn preview_engines(tool: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<Vec<Engine>> {
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || coxswain_core::convert::engines(&cfg, &tool)).await.map_err(|e| e.to_string())
}

/// Render `path` with `tool` using `engine` (an id from `preview_engines`). With `cached_only`,
/// returns the earlier result if there is one and does nothing otherwise.
#[tauri::command]
pub async fn convert(path: PathBuf, tool: String, engine: String, cached_only: bool, ctx: tauri::State<'_, crate::Ctx>) -> Res<Option<Converted>> {
    crate::here(&path)?;
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || coxswain_core::convert::convert(&cfg, &path, &tool, &engine, cached_only)).await.map_err(|e| e.to_string())?
}

/// While the app runs: once an hour, the pulled images are updated when
/// `[preview] image_updates` says a round is due, and those no preview used for 90 days are
/// removed when `image_prune` is on. Never on battery, never with containers off; the state
/// is not locked over a pull.
pub fn keep(app: tauri::AppHandle) {
    use coxswain_core::images;
    use tauri::Manager;
    std::thread::spawn(move || {
        // Not in the first minutes: the app is starting, and a short run needs none of it.
        let mut wait = 600;
        loop {
            std::thread::sleep(Duration::from_secs(wait));
            wait = 3600;
            // A desktop app open for weeks keeps its preview cache in bounds too.
            coxswain_core::spill::prune_previews();
            let ctx = app.state::<crate::Ctx>();
            let cfg = ctx.cfg().preview.clone();
            // No runtime, or containers off.
            let Some((_, rt)) = runtime(&cfg) else { continue };
            if coxswain_core::machine::on_battery() {
                continue;
            }
            let now = coxswain_core::fs::now();
            // Read again: the terminal app may have kept a round, or pulled, since.
            let Ok(st) = ctx.fresh() else { continue };
            // Ask mode: only look, and let the notice offer the update. A round the terminal
            // app kept while this one looked stands (`keep_found`).
            if let Some(found) = images::ask_round(&cfg, &st, now) {
                let _ = ctx.edit_if(|now_st| ((), images::keep_found(now_st, st.images_checked, found, now)));
            } else if !images::asks(&cfg.image_updates) && images::update_due(&cfg, &st, now) {
                // A new version's pins first: the old copies they replace go.
                let moved = images::superseded(&cfg, &st);
                let gone = images::move_pins(&rt, &moved, |i| pull(&rt, i));
                if !gone.is_empty() {
                    let _ = ctx.edit(|st| st.images_used.retain(|i, _| !gone.contains(i)));
                }
                // Every image is tried; when all fail (offline) the round stays due for the next hour.
                if images::update_round(&rt, &images::pulled(&cfg, &rt), |i| pull(&rt, i)) {
                    let _ = ctx.edit(|st| st.images_checked = now);
                }
            }
            if cfg.image_prune {
                let pulled = images::pulled(&cfg, &rt);
                let stale = ctx.edit_if(|st| {
                    let before = st.images_used.len();
                    let stale = images::stale(st, &pulled, now);
                    (stale, st.images_used.len() != before)
                });
                for image in stale.unwrap_or_default() {
                    if images::remove(&rt, &image).is_ok() {
                        let _ = ctx.edit(|st| (st.images_used.remove(&image), images::updated(st, &image)));
                    }
                }
            }
        }
    });
}

/// Bytes the previews made so far take in the cache.
#[tauri::command]
pub async fn preview_cache() -> Res<u64> {
    tauri::async_runtime::spawn_blocking(|| Ok(coxswain_core::fs::dir_size(&previews_dir()?).0)).await.map_err(|e| e.to_string())?
}

/// Forget every preview made so far: each is made again when next shown.
#[tauri::command]
pub async fn clear_preview_cache() -> Res<()> {
    tauri::async_runtime::spawn_blocking(|| match std::fs::remove_dir_all(previews_dir()?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    })
    .await
    .map_err(|e| e.to_string())?
}


use coxswain_core::images::pull;

/// Settings → Previews → Preview tools: every kind of file, what is installed, its images and
/// whether the runtime has them (with the progress of a pull under way), the choice, and what
/// is used.
#[derive(Serialize)]
pub struct Tools {
    rows: Vec<coxswain_core::preview_tools::Row>,
    pulling: BTreeMap<String, String>,
    /// Images a job could not pull: why, and when the next job tries again.
    failed: BTreeMap<String, String>,
    /// The runtime's own error of each, for *Details*.
    failed_details: BTreeMap<String, String>,
    /// Why no container runs, when none can.
    no_runtime: Option<String>,
    /// Images a check found a newer build of (`AppState::images_newer`).
    newer: BTreeMap<String, String>,
}

#[tauri::command]
pub async fn preview_tools(ctx: tauri::State<'_, crate::Ctx>) -> Res<Tools> {
    let cfg = ctx.cfg().preview.clone();
    let newer = ctx.fresh().map(|st| st.images_newer).unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let rows = coxswain_core::preview_tools::rows(&cfg);
        // Only an image that is not there: a failed update leaves the old one working.
        let failed = coxswain_core::images::pulls::failures()
            .into_iter()
            .filter(|(i, _)| rows.iter().flat_map(|r| &r.images).any(|m| &m.image == i && m.pulled.is_none()))
            .collect::<BTreeMap<_, _>>();
        let failed_details = failed.iter().filter_map(|(i, s)| Some((i.clone(), s.details()?.to_string()))).collect();
        let failed = failed.into_iter().filter_map(|(i, s)| Some((i, s.job_line()?))).collect();
        Tools {
            failed_details,
            pulling: coxswain_core::images::pulling(),
            failed,
            no_runtime: runtime(&cfg).is_none().then(|| if cfg.container == "off" { t!("searchable.containers_off") } else { coxswain_core::tools::no_runtime() }),
            rows,
            newer,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// *Preview with…*: the row of the kind `tool` belongs to.
#[tauri::command]
pub async fn preview_with(tool: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<coxswain_core::preview_tools::Row> {
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || coxswain_core::preview_tools::row_of(&cfg, &tool).ok_or_else(|| t!("ptools.none_here"))).await.map_err(|e| e.to_string())?
}

/// *Try*: the sample of `kind`, written into the cache, for the preview to show.
#[tauri::command]
pub fn preview_sample(kind: String) -> Res<PathBuf> {
    coxswain_core::preview_tools::sample(&kind)
}

/// Pull `image`, or update it to the newest. Poll `pull_progress` meanwhile.
#[tauri::command]
pub async fn pull_image(image: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<()> {
    let cfg = ctx.cfg().preview.clone();
    let name = image.clone();
    tauri::async_runtime::spawn_blocking(move || coxswain_core::images::pulls::retry_job(&runtime(&cfg).ok_or_else(coxswain_core::tools::no_runtime)?.1, &name)).await.map_err(|e| e.to_string())??;
    // Pulled to the newest: no newer build waits for it any more, and its notice goes.
    ctx.edit_if(|st| ((), coxswain_core::images::updated(st, &image)))
}

/// *Update* on the notice of a newer build: `image` is pulled and the copy it replaced removed.
/// Poll `pull_progress` meanwhile.
#[tauri::command]
pub async fn image_update(image: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<()> {
    let cfg = ctx.cfg().preview.clone();
    let pins = coxswain_core::images::superseded(&cfg, &ctx.fresh()?);
    let (rt, name) = (runtime(&cfg).ok_or_else(coxswain_core::tools::no_runtime)?.1, image.clone());
    let gone = tauri::async_runtime::spawn_blocking(move || coxswain_core::images::apply(&rt, &name, &pins, |i| pull(&rt, i))).await.map_err(|e| e.to_string())??;
    ctx.edit(|st| {
        coxswain_core::images::updated(st, &image);
        st.images_used.retain(|i, _| !gone.contains(i));
    })
}

#[tauri::command]
pub async fn remove_image(image: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<()> {
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (_, rt) = runtime(&cfg).ok_or_else(coxswain_core::tools::no_runtime)?;
        let out = coxswain_core::tools::command(rt).args(["image", "rm", &image]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(last_lines(&String::from_utf8_lossy(&out.stderr), 3).unwrap_or_default()) }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// *Stop* beside a pull's progress line (the preview pane, Settings): the pulls of `image`
/// under way end, and the job or *Pull* that started each says it was stopped.
#[tauri::command]
pub fn pull_stop(image: String) {
    coxswain_core::images::stop_pull(&image);
}

/// The latest progress line of every pull under way, by image.
#[tauri::command]
pub fn pull_progress() -> BTreeMap<String, String> {
    coxswain_core::images::pulling()
}

/// *Make PDF searchable* (`coxswain_core::searchable`): what it would do with `paths`, for the
/// question before it. `paths` are the PDFs among what was picked.
#[derive(Serialize)]
pub struct SearchablePlan {
    pdfs: Vec<PathBuf>,
    /// The name of the copy each one gets.
    targets: Vec<String>,
    /// Which program runs, and the first pull with its size.
    about: String,
    pull: bool,
    /// Why it cannot run here: what to install or which setting to change.
    missing: Option<String>,
}

#[tauri::command]
pub async fn searchable_plan(paths: Vec<PathBuf>, ctx: tauri::State<'_, crate::Ctx>) -> Res<SearchablePlan> {
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // A PDF only in the cloud is not fetched to be read: it is left out.
        let pdfs: Vec<PathBuf> = paths.into_iter().filter(|p| coxswain_core::searchable::is_pdf(p) && crate::here(p).is_ok() && p.is_file()).collect();
        let targets = pdfs.iter().map(|p| coxswain_core::searchable::target(p).file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        let (about, pull, missing) = match coxswain_core::searchable::how(&cfg) {
            Ok(how) => {
                let (about, pull) = coxswain_core::searchable::about(&how);
                (about, pull, None)
            }
            Err(e) => (String::new(), false, Some(e)),
        };
        SearchablePlan { pdfs, targets, about, pull, missing }
    })
    .await
    .map_err(|e| e.to_string())
}

/// How far a *Make PDF searchable* run is, for the status line.
#[derive(Serialize, Clone, Default)]
pub struct SearchableProgress {
    /// The PDF being worked on, counted from 0, of `all`.
    at: usize,
    all: usize,
    name: String,
    /// What OCRmyPDF (or the pull) said last.
    line: String,
}

static SEARCHABLE: Mutex<Option<SearchableProgress>> = Mutex::new(None);
static SEARCHABLE_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Make each of `paths` searchable, one after the other; one at a time in the app. The copies
/// made, and what failed (`path: why`, one per line).
#[tauri::command]
pub async fn searchable_run(paths: Vec<PathBuf>, ctx: tauri::State<'_, crate::Ctx>) -> Res<Vec<PathBuf>> {
    use std::sync::atomic::Ordering;
    for p in &paths {
        crate::here(p)?;
    }
    let cfg = ctx.cfg().preview.clone();
    {
        let mut s = SEARCHABLE.lock().unwrap();
        if s.is_some() {
            return Err(t!("searchable.busy_already"));
        }
        *s = Some(SearchableProgress { all: paths.len(), ..Default::default() });
    }
    SEARCHABLE_STOP.store(false, Ordering::Relaxed);
    let result = tauri::async_runtime::spawn_blocking(move || {
        let set = |f: &dyn Fn(&mut SearchableProgress)| {
            if let Some(p) = SEARCHABLE.lock().unwrap().as_mut() {
                f(p)
            }
        };
        let names: Vec<String> = paths.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        let done = coxswain_core::searchable::run_all(&cfg, &paths, &SEARCHABLE_STOP, |i| set(&|p| (p.at, p.name, p.line) = (i, names[i].clone(), String::new())), |said| {
            let line = match said {
                coxswain_core::searchable::Said::Pulling(l) => format!("{} {l}", t!("convert.pulling", "image" => coxswain_core::images::short(&cfg.images.get(coxswain_core::searchable::TOOL).cloned().unwrap_or_default()))),
                coxswain_core::searchable::Said::Line(l) => l.to_string(),
            };
            set(&|p| p.line = line.clone());
        });
        // The image was used only when the container ran, not the installed program.
        if let Ok(coxswain_core::searchable::How::Container { image, .. }) = coxswain_core::searchable::how(&cfg) {
            USED.lock().unwrap().insert(image);
        }
        // Done here, on this thread, so an app that is ending sees it (`searchable_end`).
        *SEARCHABLE.lock().unwrap() = None;
        let (mut made, mut failed) = (vec![], vec![]);
        for (i, r) in done.into_iter().enumerate() {
            match r {
                Ok(p) => made.push(p),
                Err(e) => failed.push(format!("{}: {e}", names.get(i).cloned().unwrap_or_default())),
            }
        }
        if failed.is_empty() { Ok(made) } else { Err(failed.join("\n")) }
    })
    .await
    .map_err(|e| e.to_string());
    *SEARCHABLE.lock().unwrap() = None;
    let used = std::mem::take(&mut *USED.lock().unwrap());
    if !used.is_empty() {
        let now = coxswain_core::fs::now();
        let _ = ctx.edit(|st| used.iter().for_each(|i| coxswain_core::images::used(st, i, now)));
    }
    result?
}

#[tauri::command]
pub fn searchable_progress() -> Option<SearchableProgress> {
    SEARCHABLE.lock().unwrap().clone()
}

/// Stop the run under way: the PDF being worked on gets no copy, the rest are not started.
#[tauri::command]
pub fn searchable_stop() {
    SEARCHABLE_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Stop the run under way and wait for it, ten seconds at most: the app is ending.
pub fn searchable_end() {
    searchable_stop();
    for _ in 0..100 {
        if SEARCHABLE.lock().unwrap().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Has the PDF no text on its pages (a scan)? The preview then offers *Make PDF searchable*.
#[tauri::command]
pub async fn pdf_scanned(path: PathBuf) -> bool {
    // A PDF only in the cloud is not downloaded to be looked at.
    crate::here(&path).is_ok() && tauri::async_runtime::spawn_blocking(move || coxswain_core::searchable::scanned(&path)).await.unwrap_or(false)
}


/// A media preview made without asking (`coxswain_core::convert::thumbnail`): for the
/// thumbnails. One at a time.
#[tauri::command]
pub async fn media_thumbnail(path: PathBuf, tool: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<Option<PathBuf>> {
    crate::here(&path)?;
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || coxswain_core::convert::thumbnail(&cfg, &path, &tool)).await.map_err(|e| e.to_string())?
}


/// *Convert video or audio* or *Convert or edit pictures*: what `op` would do with `paths`, for
/// the question before it. `files` are those of `paths` it takes.
#[derive(Serialize)]
pub struct MediaPlan {
    files: Vec<PathBuf>,
    /// What it writes, which program runs, and the first pull with its size.
    about: String,
    pull: bool,
    /// Why it cannot run here: what to install or which setting to change.
    missing: Option<String>,
}

#[tauri::command]
pub async fn media_plan(paths: Vec<PathBuf>, op: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<MediaPlan> {
    use coxswain_core::media;
    let op = media::Op::parse(&op).ok_or_else(|| t!("convert.unknown_engine"))?;
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // A file only in the cloud is not fetched to be read: it is left out.
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| op.takes(p) && crate::here(p).is_ok() && p.is_file()).collect();
        let (about, pull, missing) = match media::how(&cfg, op.program()) {
            Ok(how) => {
                let (about, pull) = media::about(&how);
                (format!("{} {about}", media::confirm(&op, &files)), pull, None)
            }
            Err(e) => (String::new(), false, Some(e)),
        };
        MediaPlan { files, about, pull, missing }
    })
    .await
    .map_err(|e| e.to_string())
}

static MEDIA: Mutex<Option<SearchableProgress>> = Mutex::new(None);
static MEDIA_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Do `op` on each of `paths`, one after the other, one run at a time in the app: the files
/// made, or what failed (`name: why`, one per line).
#[tauri::command]
pub async fn media_run(paths: Vec<PathBuf>, op: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<Vec<PathBuf>> {
    use coxswain_core::media::{self, Said};
    use std::sync::atomic::Ordering;
    let op = media::Op::parse(&op).ok_or_else(|| t!("convert.unknown_engine"))?;
    for p in &paths {
        crate::here(p)?;
    }
    let cfg = ctx.cfg().preview.clone();
    {
        let mut s = MEDIA.lock().unwrap();
        if s.is_some() {
            return Err(t!("media.busy_already"));
        }
        *s = Some(SearchableProgress { all: paths.len(), ..Default::default() });
    }
    MEDIA_STOP.store(false, Ordering::Relaxed);
    let result = tauri::async_runtime::spawn_blocking(move || {
        let set = |f: &dyn Fn(&mut SearchableProgress)| {
            if let Some(p) = MEDIA.lock().unwrap().as_mut() {
                f(p)
            }
        };
        let tool = op.program().tool();
        let names: Vec<String> = paths.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        let done = media::run_all(&cfg, &op, &paths, &MEDIA_STOP, |i| set(&|p| (p.at, p.name, p.line) = (i, names[i].clone(), String::new())), |said| {
            let line = match said {
                Said::Pulling(l) => format!("{} {l}", t!("convert.pulling", "image" => coxswain_core::images::short(&cfg.images.get(tool).cloned().unwrap_or_default()))),
                Said::Percent(n) => format!("{n} %"),
                Said::Line(l) => l.to_string(),
            };
            set(&|p| p.line = line.clone());
        });
        if let Ok(media::How::Container { image, .. }) = media::how(&cfg, op.program()) {
            USED.lock().unwrap().insert(image);
        }
        *MEDIA.lock().unwrap() = None;
        let (mut made, mut failed) = (vec![], vec![]);
        for (i, r) in done.into_iter().enumerate() {
            match r {
                Ok(p) => made.push(p),
                Err(e) => failed.push(format!("{}: {e}", names.get(i).cloned().unwrap_or_default())),
            }
        }
        if failed.is_empty() { Ok(made) } else { Err(failed.join("\n")) }
    })
    .await
    .map_err(|e| e.to_string());
    *MEDIA.lock().unwrap() = None;
    let used = std::mem::take(&mut *USED.lock().unwrap());
    if !used.is_empty() {
        let now = coxswain_core::fs::now();
        let _ = ctx.edit(|st| used.iter().for_each(|i| coxswain_core::images::used(st, i, now)));
    }
    result?
}

#[tauri::command]
pub fn media_progress() -> Option<SearchableProgress> {
    MEDIA.lock().unwrap().clone()
}

/// Stop the run under way: the file being worked on gets no result, the rest are not started.
#[tauri::command]
pub fn media_stop() {
    MEDIA_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Stop the run under way and wait for it, ten seconds at most: the app is ending.
pub fn media_end() {
    media_stop();
    for _ in 0..100 {
        if MEDIA.lock().unwrap().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A GPX file's map, drawn without GDAL (`coxswain_core::geo::gpx_map`), kept in the preview
/// cache like the others; for its preview and its thumbnail.
#[tauri::command]
pub async fn gpx_map(path: PathBuf) -> Res<Option<PathBuf>> {
    crate::here(&path)?;
    if coxswain_core::cloud::unasked(&path) {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let out = cache_dir(&path, &path, "gpx", "coxswain")?;
        let file = out.join("map.svg");
        if !file.is_file() || coxswain_core::spill::half_made(&out) {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            coxswain_core::spill::begin(&out);
            std::fs::write(&file, coxswain_core::geo::gpx_map(&path)?).map_err(|e| e.to_string())?;
            coxswain_core::spill::whole(&out);
        }
        Ok(Some(file))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// *Build PDF of AsciiDoc* and *Export draw.io diagram* (`coxswain_core::export`): what it
/// would do with `paths`, for the question before it.
#[derive(Serialize)]
pub struct ExportPlan {
    /// The files among those picked it takes.
    files: Vec<PathBuf>,
    /// What it writes, which program runs, and the first pull with its size.
    about: String,
    /// Why it cannot run here: what to install, or which setting to change.
    missing: Option<String>,
    /// draw.io exports are off: Settings opens at their switch.
    off: bool,
}

#[tauri::command]
pub async fn export_plan(paths: Vec<PathBuf>, op: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<ExportPlan> {
    use coxswain_core::export;
    let op = export::Op::from_id(&op).ok_or_else(|| t!("convert.unknown_engine"))?;
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // A file only in the cloud is not fetched to be read: it is left out.
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| op.takes(p) && crate::here(p).is_ok() && p.is_file()).collect();
        let (about, missing) = match export::how(&cfg, op.tool()) {
            Ok(how) => (format!("{} {}", export::confirm(op, &files), export::about(&how).0), None),
            Err(e) => (String::new(), Some(e)),
        };
        ExportPlan { files, about, missing, off: op.tool() == export::DRAWIO && !cfg.drawio }
    })
    .await
    .map_err(|e| e.to_string())
}

static EXPORT: Mutex<Option<SearchableProgress>> = Mutex::new(None);
static EXPORT_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Make `op` of each of `paths`, one after the other; one export at a time in the app. What was
/// written, and what failed (`name: why`, one per line).
#[tauri::command]
pub async fn export_run(paths: Vec<PathBuf>, op: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<Vec<PathBuf>> {
    use coxswain_core::export::{self, Said};
    use std::sync::atomic::Ordering;
    let op = export::Op::from_id(&op).ok_or_else(|| t!("convert.unknown_engine"))?;
    for p in &paths {
        crate::here(p)?;
    }
    let cfg = ctx.cfg().preview.clone();
    {
        let mut s = EXPORT.lock().unwrap();
        if s.is_some() {
            return Err(t!("export.busy_already"));
        }
        *s = Some(SearchableProgress { all: paths.len(), ..Default::default() });
    }
    EXPORT_STOP.store(false, Ordering::Relaxed);
    let result = tauri::async_runtime::spawn_blocking(move || {
        let set = |f: &dyn Fn(&mut SearchableProgress)| {
            if let Some(p) = EXPORT.lock().unwrap().as_mut() {
                f(p)
            }
        };
        let names: Vec<String> = paths.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        let done = export::run_all(&cfg, op, &paths, &EXPORT_STOP, |i| set(&|p| (p.at, p.name, p.line) = (i, names[i].clone(), String::new())), |said| {
            let line = match said {
                Said::Pulling(l) => format!("{} {l}", t!("convert.pulling", "image" => coxswain_core::images::short(&cfg.images.get(op.tool()).cloned().unwrap_or_default()))),
                Said::Line(l) => l.to_string(),
            };
            set(&|p| p.line = line.clone());
        });
        // The image was used only when the container ran, not the installed program.
        if let Ok(export::How::Container { image, .. }) = export::how(&cfg, op.tool()) {
            USED.lock().unwrap().insert(image);
        }
        // Done here, on this thread, so an app that is ending sees it (`export_end`).
        *EXPORT.lock().unwrap() = None;
        let (mut made, mut failed) = (vec![], vec![]);
        for (i, r) in done.into_iter().enumerate() {
            match r {
                Ok(p) => made.extend(p),
                Err(e) => failed.push(format!("{}: {e}", names.get(i).cloned().unwrap_or_default())),
            }
        }
        if failed.is_empty() { Ok(made) } else { Err(failed.join("\n")) }
    })
    .await
    .map_err(|e| e.to_string());
    *EXPORT.lock().unwrap() = None;
    let used = std::mem::take(&mut *USED.lock().unwrap());
    if !used.is_empty() {
        let now = coxswain_core::fs::now();
        let _ = ctx.edit(|st| used.iter().for_each(|i| coxswain_core::images::used(st, i, now)));
    }
    result?
}

#[tauri::command]
pub fn export_progress() -> Option<SearchableProgress> {
    EXPORT.lock().unwrap().clone()
}

/// Stop the export under way: the file being worked on gets nothing, the rest are not started.
#[tauri::command]
pub fn export_stop() {
    EXPORT_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Stop the export under way and wait for it, ten seconds at most: the app is ending.
pub fn export_end() {
    export_stop();
    for _ in 0..100 {
        if EXPORT.lock().unwrap().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The diagram of a draw.io file, a `.drawio.svg` or a `.drawio.png`, as draw.io's XML, for its
/// viewer (`export::drawio_xml`). None for a file without one, or only in the cloud.
#[tauri::command]
pub async fn drawio_xml(path: PathBuf) -> Option<String> {
    if crate::here(&path).is_err() {
        return None;
    }
    tauri::async_runtime::spawn_blocking(move || coxswain_core::export::drawio_xml(&path)).await.ok().flatten()
}

/// The first page of a diagram as a 256-pixel PNG, for the grid view: made once by draw.io and
/// kept in the previews cache. None while draw.io exports are off, before its image is pulled,
/// for a file only in the cloud, or when it cannot be made.
#[tauri::command]
pub async fn drawio_thumbnail(path: PathBuf, ctx: tauri::State<'_, crate::Ctx>) -> Res<Option<PathBuf>> {
    let cfg = ctx.cfg().preview.clone();
    if !cfg.drawio || crate::here(&path).is_err() {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let out = cache_dir(&path, &path, "drawio-thumb", "")?;
        let png = out.join("thumb.png");
        if made(&out, &png) {
            return Ok(Some(png));
        }
        // A thumbnail that could not be made is not tried again until the file changes.
        if out.join("none").exists() {
            return Ok(None);
        }
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        coxswain_core::spill::begin(&out);
        match coxswain_core::export::drawio_thumbnail(&cfg, &path, &png, 256, Duration::from_secs(cfg.timeout.max(10))) {
            Ok(()) => {
                coxswain_core::spill::whole(&out);
                Ok(Some(png))
            }
            Err(_) => {
                let _ = std::fs::write(out.join("none"), "");
                Ok(None)
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// An AsciiDoc document for the preview: its diagram blocks (`export::blocks`) each made a
/// placeholder the preview draws into, and the blocks themselves.
#[derive(Serialize)]
pub struct AdocPrepared {
    source: String,
    blocks: Vec<coxswain_core::export::Block>,
}

#[tauri::command]
pub fn adoc_blocks(text: String) -> AdocPrepared {
    let (source, blocks) = coxswain_core::export::with_placeholders(&text);
    AdocPrepared { source, blocks }
}

/// A diagram of an AsciiDoc document as SVG, drawn here by its program, installed or in an
/// image already pulled (`export::diagram_svg`), and kept in the previews cache; what was
/// missing when it could not be drawn. The preview shows it as a picture (a data URI).
#[tauri::command]
pub async fn adoc_diagram(kind: String, text: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<String> {
    let cfg = ctx.cfg().preview.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("adoc-diagram", &kind, &text).hash(&mut h);
        let dir = previews_dir()?.join(format!("{:016x}", h.finish()));
        let svg = dir.join("diagram.svg");
        coxswain_core::spill::used(&dir);
        if !coxswain_core::spill::half_made(&dir)
            && let Ok(kept) = std::fs::read_to_string(&svg)
        {
            return Ok(kept);
        }
        let drawn = coxswain_core::export::diagram_svg(&cfg, &kind, &text)?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        coxswain_core::spill::begin(&dir);
        std::fs::write(&svg, &drawn).map_err(|e| e.to_string())?;
        coxswain_core::spill::whole(&dir);
        Ok(drawn)
    })
    .await
    .map_err(|e| e.to_string())?
}
