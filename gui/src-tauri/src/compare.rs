//! Compare files in the desktop app (Compare.svelte): the one compare open, read by
//! coxswain-core's `compare` on a thread of its own, and pulled from a screen at a time.

use coxswain_core::compare::bytes::{Bytes, Count, HexRow};
use coxswain_core::compare::text::{Options, Row, Summary, View};
use coxswain_core::compare::{Done, Kind, Pictures, Session};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

type Res<T> = Result<T, String>;

static OPEN: Mutex<Option<Session>> = Mutex::new(None);

/// The stops of the open compare's reading and of the next difference being looked for. Kept
/// outside `OPEN`, and set before it is locked: Esc stops a scan whatever holds the compare.
static STOPS: Mutex<Stops> = Mutex::new(Stops { reading: None, seeking: None });

struct Stops {
    reading: Option<Arc<AtomicBool>>,
    seeking: Option<Arc<AtomicBool>>,
}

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

fn stops() -> std::sync::MutexGuard<'static, Stops> {
    STOPS.lock().unwrap_or_else(|e| e.into_inner())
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

/// A copy of the open binary compare (paths, lengths and counters), to read the files with no
/// lock held; `None` for another kind, or while it is read.
fn bytes() -> Res<Option<Bytes>> {
    Ok(with(|d| if let Done::Bytes(b) = d { Some(b.clone()) } else { None })?.flatten())
}

/// Stop looking for the next difference, if it is looked for.
fn stop_seeking() {
    if let Some(s) = stops().seeking.take() {
        s.store(true, Ordering::Relaxed);
    }
}

/// Start comparing `left` with `right` (the reading before, if any, stops).
#[tauri::command]
pub async fn compare_open(left: PathBuf, right: PathBuf, options: Options) -> Res<Kind> {
    let n = {
        let _st = stops();
        opened(&FILE_OPENS)
    };
    stop_seeking();
    crate::blocking(move || {
        crate::here(&left)?;
        crate::here(&right)?;
        let s = Session::open(&left, &right, options);
        let kind = s.kind;
        // The compare and its stop change together, the count checked under the same lock a
        // close counts under: a close sees both or neither.
        let mut held = open();
        let mut st = stops();
        // A later open or a close came while this one read the disk: what came after stays.
        if !still(&FILE_OPENS, n) {
            return Ok(kind);
        }
        if let Some(old) = st.reading.replace(s.stopped()) {
            old.store(true, Ordering::Relaxed);
        }
        // A next difference looked for in the compare before stops.
        if let Some(old) = st.seeking.take() {
            old.store(true, Ordering::Relaxed);
        }
        *held = Some(s);
        Ok(kind)
    })
    .await
}

/// The window closed: the reading and a next difference looked for stop at once, then the
/// compare goes (once a save under way, which holds it, is done).
#[tauri::command]
pub async fn compare_close() -> Res<()> {
    let reading = {
        let mut st = stops();
        opened(&FILE_OPENS);
        if let Some(s) = st.seeking.take() {
            s.store(true, Ordering::Relaxed);
        }
        st.reading.take()
    };
    if let Some(r) = &reading {
        r.store(true, Ordering::Relaxed);
    }
    crate::blocking(move || {
        let mut s = open();
        // Only the compare whose reading was stopped: one opened since stays. None stopped:
        // none is open, or one opened since.
        if reading.is_some_and(|r| s.as_ref().is_some_and(|s| Arc::ptr_eq(&s.stopped(), &r))) {
            *s = None;
        }
        Ok(())
    })
    .await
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
pub async fn compare_state(view: View) -> Res<State> {
    // On a blocking thread: a save on a slow disk holds the compare meanwhile.
    crate::blocking(move || {
        let percent = open().as_ref().map_or(0, |s| s.percent());
        let state = with(|d| match d {
            Done::Text(c) => State { ready: true, summary: Some(c.summary()), total: c.total(view), ..State::default() },
            Done::Bytes(b) => State { ready: true, total: b.rows_total() as usize, count: Some(b.counted()), len: Some(b.len), ..State::default() },
            Done::Pictures(p) => State { ready: true, pictures: Some(p.clone()), ..State::default() },
            Done::Failed(e) => State { ready: true, error: Some(e.clone()), ..State::default() },
        })?;
        Ok(state.unwrap_or(State { percent, ..State::default() }))
    })
    .await
}

#[tauri::command]
pub async fn compare_rows(view: View, from: usize, n: usize) -> Res<Vec<Row>> {
    crate::blocking(move || Ok(with(|d| if let Done::Text(c) = d { c.rows(view, from, n.min(500)) } else { vec![] })?.unwrap_or_default())).await
}

#[tauri::command]
pub async fn compare_hex(from: u64, n: usize) -> Res<Vec<HexRow>> {
    // Read from the files with no lock held: a slow disk holds up only this screen.
    crate::blocking(move || bytes()?.map_or(Ok(vec![]), |b| b.rows(from, n.min(500)).map_err(|e| e.to_string()))).await
}

/// What `compare_next` says when it was stopped (Esc, Stop, or the window closed).
const STOPPED: &str = "stopped";

/// The first row of the next change after `row` (before it, `back`). Between binary files the
/// files are read to it, a megabyte at a time, on a copy of the compare with no lock held, until
/// Esc or Stop (`compare_next_stop`) or closing the window stops it: then `"stopped"`.
#[tauri::command]
pub async fn compare_next(view: View, row: usize, back: bool) -> Res<Option<usize>> {
    let n = FILE_OPENS.load(Ordering::SeqCst);
    let Some(b) = crate::blocking(bytes).await? else {
        return crate::blocking(move || Ok(with(|d| if let Done::Text(c) = d { c.next(view, row, back) } else { None })?.flatten())).await;
    };
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut st = stops();
        if let Some(old) = st.seeking.replace(stop.clone()) {
            old.store(true, Ordering::Relaxed);
        }
        // Closed or opened anew since the copy was made: it is not looked through.
        if !still(&FILE_OPENS, n) {
            stop.store(true, Ordering::Relaxed);
        }
    }
    let found = crate::blocking({
        let stop = stop.clone();
        move || seek(&b, row, back, &stop)
    })
    .await;
    {
        let mut st = stops();
        if st.seeking.as_ref().is_some_and(|s| Arc::ptr_eq(s, &stop)) {
            st.seeking = None;
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Err(STOPPED.into());
    }
    found
}

/// The row of the next byte that differs in `b`, a copy of the compare: no lock is held.
fn seek(b: &Bytes, row: usize, back: bool, stop: &AtomicBool) -> Res<Option<usize>> {
    b.next(row as u64, back, stop).map(|r| r.map(|r| r as usize)).map_err(|e| e.to_string())
}

/// Esc or Stop while the next difference is looked for: the looking stops, the window stays.
#[tauri::command]
pub fn compare_next_stop() {
    stop_seeking();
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
pub async fn compare_undo(view: View) -> Res<Option<usize>> {
    crate::blocking(move || Ok(with(|d| if let Done::Text(c) = d { c.undo(view) } else { None })?.flatten())).await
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

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::async_runtime::block_on;

    /// Waits for `ok`, by the state of the code; the limit only guards against a hang.
    fn until(what: &str, ok: impl Fn() -> bool) {
        let limit = std::time::Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
        while !ok() {
            assert!(std::time::Instant::now() < limit, "{what}: hung");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_scan_for_the_next_difference_holds_no_lock_and_close_stops_it_first() {
        let d = std::env::temp_dir().join(format!("coxswain-compare-next-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a.bin"), d.join("b.bin"));
        let mut x = vec![0u8; 3 << 20];
        std::fs::write(&a, &x).unwrap();
        *x.last_mut().unwrap() = 1;
        std::fs::write(&b, &x).unwrap();
        assert_eq!(block_on(compare_open(a.clone(), b.clone(), Options::default())).unwrap(), Kind::Binary);
        until("read", || bytes().is_ok_and(|b| b.is_some()));

        // A scan reads a copy of the compare: it runs to its row while the compare is held
        // (a save on a slow disk), and the window's state is read as soon as that lets go.
        let copy = bytes().unwrap().unwrap();
        let never = AtomicBool::new(false);
        {
            let _held = open();
            assert_eq!(seek(&copy, 0, false, &never).unwrap(), Some(((3 << 20) - 1) / 16), "found past the first megabytes, the compare held");
        }
        assert!(block_on(compare_state(View::Split)).unwrap().ready);
        assert_eq!(block_on(compare_next(View::Split, 0, false)).unwrap(), Some(((3 << 20) - 1) / 16));
        assert!(stops().seeking.is_none(), "a scan that ended leaves no stop behind");
        until("counted", || copy.counted().finished);

        // A scan under way while something holds the compare (a save): Esc's stop and the
        // window's close reach it without waiting for that.
        let seeking = Arc::new(AtomicBool::new(false));
        stops().seeking = Some(seeking.clone());
        let reading = open().as_ref().unwrap().stopped();
        let held = open();
        std::thread::scope(|s| {
            s.spawn(compare_next_stop).join().unwrap();
            assert!(seeking.load(Ordering::Relaxed), "Esc stopped it with the compare held");
            stops().seeking = Some(seeking.clone());
            seeking.store(false, Ordering::Relaxed);
            let closing = s.spawn(|| block_on(compare_close()));
            until("close stops the scan and the reading before it locks", || seeking.load(Ordering::Relaxed) && reading.load(Ordering::Relaxed));
            assert!(!closing.is_finished(), "the compare itself goes once it is let go");
            drop(held);
            closing.join().unwrap().unwrap();
        });
        assert!(open().is_none(), "closed");
        drop(copy);
        std::fs::remove_dir_all(d).unwrap();
    }
}
