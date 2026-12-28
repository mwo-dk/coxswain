//! Compare files in the desktop app (Compare.svelte): the one compare open, read by
//! coxswain-core's `compare` on a thread of its own, and pulled from a screen at a time.

use coxswain_core::compare::bytes::{Count, HexRow};
use coxswain_core::compare::text::{Options, Row, Summary, View};
use coxswain_core::compare::{Done, Kind, Pictures, Session};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

type Res<T> = Result<T, String>;

static OPEN: Mutex<Option<Session>> = Mutex::new(None);

/// Count opens and closes, of files (`FILE_OPENS`) and of folders (`FOLDER_OPENS`): an open whose
/// disk work ends after a later open or a close (a slow mount given up on) leaves what came
/// after it in place.
static FILE_OPENS: AtomicU64 = AtomicU64::new(0);
static FOLDER_OPENS: AtomicU64 = AtomicU64::new(0);

fn opened(count: &AtomicU64) -> u64 {
    count.fetch_add(1, Ordering::SeqCst) + 1
}

fn still(count: &AtomicU64, n: u64) -> bool {
    count.load(Ordering::SeqCst) == n
}

fn open() -> std::sync::MutexGuard<'static, Option<Session>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// `f` on what the open compare made, if it is ready.
fn with<T>(f: impl FnOnce(&mut Done) -> T) -> Res<Option<T>> {
    let s = open();
    let s = s.as_ref().ok_or("no compare open")?;
    let mut done = s.done();
    Ok(done.as_mut().map(f))
}

/// Start comparing `left` with `right` (the reading before, if any, stops).
#[tauri::command]
pub async fn compare_open(left: PathBuf, right: PathBuf, options: Options) -> Res<Kind> {
    let n = opened(&FILE_OPENS);
    crate::blocking(move || {
        crate::here(&left)?;
        crate::here(&right)?;
        let s = Session::open(&left, &right, options);
        let kind = s.kind;
        let mut held = open();
        if still(&FILE_OPENS, n) {
            *held = Some(s);
        }
        Ok(kind)
    })
    .await
}

#[tauri::command]
pub fn compare_close() {
    opened(&FILE_OPENS);
    *open() = None;
}

#[derive(Serialize, Default)]
pub struct State {
    /// Reading, in percent, until `ready`.
    percent: usize,
    ready: bool,
    error: Option<String>,
    summary: Option<Summary>,
    /// Rows in all, of text or hex.
    total: usize,
    pictures: Option<Pictures>,
    count: Option<Count>,
    len: Option<[u64; 2]>,
}

#[tauri::command]
pub fn compare_state(view: View) -> Res<State> {
    let percent = open().as_ref().map_or(0, |s| s.percent());
    let state = with(|d| match d {
        Done::Text(c) => State { ready: true, summary: Some(c.summary()), total: c.total(view), ..State::default() },
        Done::Bytes(b) => State { ready: true, total: b.rows_total() as usize, count: Some(b.counted()), len: Some(b.len), ..State::default() },
        Done::Pictures(p) => State { ready: true, pictures: Some(p.clone()), ..State::default() },
        Done::Failed(e) => State { ready: true, error: Some(e.clone()), ..State::default() },
    })?;
    Ok(state.unwrap_or(State { percent, ..State::default() }))
}

#[tauri::command]
pub async fn compare_rows(view: View, from: usize, n: usize) -> Res<Vec<Row>> {
    crate::blocking(move || Ok(with(|d| if let Done::Text(c) = d { c.rows(view, from, n.min(500)) } else { vec![] })?.unwrap_or_default())).await
}

#[tauri::command]
pub async fn compare_hex(from: u64, n: usize) -> Res<Vec<HexRow>> {
    crate::blocking(move || with(|d| if let Done::Bytes(b) = d { b.rows(from, n.min(500)).map_err(|e| e.to_string()) } else { Ok(vec![]) })?.unwrap_or(Ok(vec![]))).await
}

/// The first row of the next change after `row` (before it, `back`).
#[tauri::command]
pub async fn compare_next(view: View, row: usize, back: bool) -> Res<Option<usize>> {
    crate::blocking(move || {
        let stop = open().as_ref().map(|s| s.stopped()).ok_or("no compare open")?;
        Ok(with(|d| match d {
            Done::Text(c) => c.next(view, row, back),
            Done::Bytes(b) => b.next(row as u64, back, &stop).ok().flatten().map(|r| r as usize),
            _ => None,
        })?
        .flatten())
    })
    .await
}

/// The change at `row` copied from side `from` to the other: the message to show.
#[tauri::command]
pub async fn compare_take(view: View, row: usize, from: usize) -> Res<String> {
    // Taking a change reads both files first (whether they changed on the disk): the disk.
    crate::blocking(move || {
        Ok(with(|d| match d {
            Done::Text(c) => match c.hunk_at(view, row) {
                None => coxswain_core::t!("compare.not_a_change"),
                Some(h) => c.take(h, from.min(1)).map_or_else(|why| why, |()| coxswain_core::t!("compare.copied")),
            },
            _ => String::new(),
        })?
        .unwrap_or_default())
    })
    .await
}

/// The last change copied, put back: its row.
#[tauri::command]
pub fn compare_undo(view: View) -> Res<Option<usize>> {
    Ok(with(|d| if let Done::Text(c) = d { c.undo(view) } else { None })?.flatten())
}

/// The sides with changes saved; `"changed"` when one changed on the disk since (none written
/// unless `force`).
#[tauri::command]
pub async fn compare_save(force: bool) -> Res<()> {
    use coxswain_core::edit::SaveError;
    crate::blocking(move || {
        with(|d| match d {
            Done::Text(c) => c.save(force).map_err(|e| match e {
                SaveError::Changed => "changed".to_string(),
                e => e.to_string(),
            }),
            _ => Ok(()),
        })?
        .unwrap_or(Ok(()))
    })
    .await
}

// ---------------------------------------------------------------- folders

use coxswain_core::compare::folders::{Folders, Mode, State as FileState};

/// The folders being compared (Compare folders, Ctrl+F2), shared with the panes.
static FOLDERS: Mutex<Option<std::sync::Arc<Folders>>> = Mutex::new(None);

pub(crate) fn folders() -> Res<std::sync::Arc<Folders>> {
    FOLDERS.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| "no compare open".into())
}

/// Start comparing the folder `left` with `right` (one before stops).
#[tauri::command]
pub async fn folders_open(left: PathBuf, right: PathBuf, mode: Mode) -> Res<()> {
    let n = opened(&FOLDER_OPENS);
    crate::blocking(move || {
        crate::here(&left)?;
        crate::here(&right)?;
        let f = std::sync::Arc::new(Folders::open(&left, &right, mode));
        let mut held = FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        if still(&FOLDER_OPENS, n) {
            *held = Some(f);
        } else {
            f.stop();
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn folders_close() {
    opened(&FOLDER_OPENS);
    DIFF_ONLY.store(false, Ordering::Relaxed);
    if let Some(f) = FOLDERS.lock().unwrap_or_else(|e| e.into_inner()).take() {
        f.stop();
    }
}

/// Differences only: the tabs' listings leave out what is the same on both sides.
static DIFF_ONLY: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub fn folders_diff_only(on: bool) {
    DIFF_ONLY.store(on, Ordering::Relaxed);
}

/// With Differences only on, what is the same on both sides left out of a listing (`..` stays).
pub fn hide_same(dir: &std::path::Path, entries: &mut Vec<coxswain_core::fs::Entry>) {
    if !DIFF_ONLY.load(Ordering::Relaxed) {
        return;
    }
    let Some(f) = FOLDERS.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    entries.retain(|e| e.is_parent() || (0..2).all(|side| f.state(side, &e.path_in(dir)) != Some(FileState::Same)));
}

/// The entries of `dir` that side `side` has and the other lacks or has older or different
/// (`State::ahead`): what *Mark the differences* marks there.
#[tauri::command]
pub async fn folders_ahead(dir: PathBuf, side: usize) -> Res<Vec<PathBuf>> {
    let side = side.min(1);
    Ok(states_in(&dir, side)?.into_iter().filter(|(_, s)| s.ahead(side)).map(|(n, _)| dir.join(n)).collect())
}

#[derive(Serialize)]
pub struct FoldersState {
    done: bool,
    seen: u64,
    /// The summary line once done (or why it stopped).
    summary: String,
    mode: Mode,
    roots: [PathBuf; 2],
}

#[tauri::command]
pub fn folders_state() -> Res<FoldersState> {
    let f = folders()?;
    let found = f.found();
    let summary = if found.done { found.error.clone().unwrap_or_else(|| found.summary()) } else { coxswain_core::t!("compare.comparing", "n" => coxswain_core::settings::count(f.seen.load(std::sync::atomic::Ordering::Relaxed) as usize)) };
    Ok(FoldersState { done: found.done, seen: f.seen.load(std::sync::atomic::Ordering::Relaxed), summary, mode: f.mode, roots: f.roots.clone() })
}

/// How each entry of `dir` stands, as side `side` sees it (`State::glyph`): name → state.
#[tauri::command]
pub async fn folders_states(dir: PathBuf, side: usize) -> Res<std::collections::HashMap<String, FileState>> {
    states_in(&dir, side)
}

/// The entries of `dir` by name, as the compare found them: only that folder's, looked up, not
/// a walk of the whole tree under the lock the comparing thread writes through.
fn states_in(dir: &std::path::Path, side: usize) -> Res<std::collections::HashMap<String, FileState>> {
    let f = folders()?;
    let Some(rel) = f.rel(side.min(1), dir) else { return Ok(Default::default()) };
    Ok(f.found().in_folder(&rel))
}
