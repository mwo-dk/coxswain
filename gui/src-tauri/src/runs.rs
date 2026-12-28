//! What the long runs of the desktop app share: one run of a kind at a time on a blocking thread,
//! the page asking how far it is and stopping it, the app that ends waiting for it; the plan a
//! run carries out; and the downloads of models.

use coxswain_core::meaning::Progress;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::Res;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A run under way: how far it is, and whether it was asked to stop.
pub struct Run<P> {
    pub at: P,
    pub stop: AtomicBool,
}

impl<T> Run<Mutex<T>> {
    pub fn set(&self, f: impl FnOnce(&mut T)) {
        f(&mut lock(&self.at));
    }
}

/// The one run of a kind there may be.
pub struct Runs<P>(Mutex<Option<Arc<Run<P>>>>);

impl<P: Send + Sync + 'static> Runs<P> {
    pub const fn new() -> Self {
        Runs(Mutex::new(None))
    }

    /// Take the one run there may be, its progress starting at `at`; the error `busy` when one is
    /// under way.
    pub fn begin(&'static self, at: P, busy: String) -> Res<Turn<P>> {
        let mut now = lock(&self.0);
        if now.is_some() {
            return Err(busy);
        }
        let run = Arc::new(Run { at, stop: AtomicBool::new(false) });
        *now = Some(run.clone());
        Ok(Turn { runs: self, run })
    }

    /// The run under way.
    pub fn now(&self) -> Option<Arc<Run<P>>> {
        lock(&self.0).clone()
    }

    /// Ask the run under way to stop.
    pub fn stop(&self) {
        if let Some(run) = self.now() {
            run.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Stop the run under way and wait for it, ten seconds at most: the app is ending, and what
    /// the run began must not be left half made, nor its container running.
    pub fn end(&self) {
        self.stop();
        wait(|| self.now().is_none());
    }
}

impl<T: Clone + Send + 'static> Runs<Mutex<T>> {
    /// How far the run under way is.
    pub fn progress(&self) -> Option<T> {
        self.now().map(|run| lock(&run.at).clone())
    }
}

/// The right to be the one run, until dropped.
pub struct Turn<P: 'static> {
    runs: &'static Runs<P>,
    pub run: Arc<Run<P>>,
}

impl<P> Drop for Turn<P> {
    fn drop(&mut self) {
        *lock(&self.runs.0) = None;
    }
}

impl<P: Send + Sync + 'static> Turn<P> {
    /// Run `f` on a blocking thread. The turn is over on that thread, not here, so an app that is
    /// ending sees it (`Runs::end`).
    pub async fn run<T: Send + 'static>(self, f: impl FnOnce(&Run<P>) -> T + Send + 'static) -> Res<T> {
        tauri::async_runtime::spawn_blocking(move || {
            let turn = self;
            f(&turn.run)
        })
        .await
        .map_err(|e| e.to_string())
    }
}

/// Wait until `done`, ten seconds at most.
pub fn wait(done: impl Fn() -> bool) {
    for _ in 0..100 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The last plan, as made here: its run does what the plan saw, whatever the page sends.
pub struct Planned<T>(Mutex<Option<T>>);

impl<T: Clone> Planned<T> {
    pub const fn new() -> Self {
        Planned(Mutex::new(None))
    }

    pub fn keep(&self, plan: &T) {
        *lock(&self.0) = Some(plan.clone());
    }

    /// The plan, for the one run it is good for, when it is the one the page shows (`shown`).
    pub fn take(&self, shown: impl FnOnce(&T) -> bool) -> Res<T> {
        lock(&self.0).take_if(|p| shown(p)).ok_or_else(|| coxswain_core::t!("pinned.changed"))
    }
}

/// The one download of a model there may be of a kind: which model, how far it is, and the error
/// that stopped it, kept until the next.
#[derive(Default)]
pub struct Downloads(Mutex<Option<(String, Arc<Progress>, Option<String>)>>);

impl Downloads {
    /// Take the one download there may be; `None` when one is under way, which keeps its progress
    /// and its Cancel.
    pub fn begin(&self, model: &str) -> Option<Arc<Progress>> {
        let mut now = lock(&self.0);
        if now.as_ref().is_some_and(|(.., error)| error.is_none()) {
            return None;
        }
        let progress = Arc::new(Progress::default());
        *now = Some((model.to_string(), progress.clone(), None));
        Some(progress)
    }

    /// The download is over: its error stays to be shown, unless it was cancelled.
    pub fn end<T>(&self, done: &Res<T>) {
        let mut now = lock(&self.0);
        match (now.as_mut(), done) {
            (Some((_, p, error)), Err(e)) if !p.cancel.load(Ordering::Relaxed) => *error = Some(e.clone()),
            _ => *now = None,
        }
    }

    pub fn cancel(&self) {
        if let Some((_, p, _)) = lock(&self.0).as_ref() {
            p.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The download under way: its model, the bytes done and in all.
    pub fn now(&self) -> Option<(String, u64, u64)> {
        lock(&self.0).as_ref().filter(|(.., error)| error.is_none()).map(|(m, p, _)| (m.clone(), p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed)))
    }

    /// Why the last download stopped.
    pub fn error(&self) -> Option<String> {
        lock(&self.0).as_ref().and_then(|(.., error)| error.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tauri::async_runtime::block_on;

    fn runs() -> &'static Runs<Mutex<u32>> {
        Box::leak(Box::new(Runs::new()))
    }

    #[test]
    fn a_second_run_is_refused_and_leaves_the_first_alone() {
        let runs = runs();
        let first = runs.begin(Mutex::new(3), "busy".into()).unwrap();
        assert_eq!(runs.begin(Mutex::new(9), "busy".into()).err().as_deref(), Some("busy"));
        assert_eq!(runs.progress(), Some(3), "the first one's progress");
        drop(first);
        assert_eq!(runs.progress(), None);
        assert!(runs.begin(Mutex::new(0), "busy".into()).is_ok());
    }

    /// The progress and the stop reach the thread, the turn holds until it is done, and the next
    /// run does not start stopped.
    #[test]
    fn a_run_is_followed_stopped_and_over_on_its_own_thread() {
        let runs = runs();
        let turn = runs.begin(Mutex::new(0), String::new()).unwrap();
        let (said, says) = mpsc::channel();
        let (go, goes) = mpsc::channel::<()>();
        let ran = tauri::async_runtime::spawn(turn.run(move |r| {
            r.set(|n| *n = 7);
            said.send(()).unwrap();
            goes.recv().unwrap();
            r.stop.load(Ordering::Relaxed)
        }));
        says.recv().unwrap();
        assert_eq!(runs.progress(), Some(7));
        assert!(runs.begin(Mutex::new(0), "busy".into()).is_err());
        runs.stop();
        go.send(()).unwrap();
        // The app that ends does not poll the command: the thread alone ends the turn.
        runs.end();
        assert!(runs.now().is_none());
        assert!(block_on(ran).unwrap().unwrap(), "it saw the stop");
        // No run under way: a stop is for none, not for the next.
        runs.stop();
        let next = runs.begin(Mutex::new(0), String::new()).unwrap();
        assert!(!next.run.stop.load(Ordering::Relaxed));
    }

    #[test]
    fn a_run_that_panics_gives_its_turn_back() {
        let runs = runs();
        let turn = runs.begin(Mutex::new(0), String::new()).unwrap();
        assert!(block_on(turn.run(|_| -> () { panic!("a bad file") })).is_err());
        assert!(runs.begin(Mutex::new(0), "busy".into()).is_ok());
    }

    #[test]
    fn a_plan_is_good_for_one_run_and_only_as_shown() {
        let plan = Planned::new();
        assert!(plan.take(|_| true).is_err());
        plan.keep(&5);
        assert!(plan.take(|p| *p == 4).is_err(), "another plan than the page shows");
        assert_eq!(plan.take(|p| *p == 5), Ok(5), "a wrong one asked for does not cost it");
        assert!(plan.take(|p| *p == 5).is_err());
    }

    #[test]
    fn a_second_download_is_refused_and_the_first_keeps_its_cancel() {
        let d = Downloads::default();
        let first = d.begin("a").unwrap();
        first.done.store(5, Ordering::Relaxed);
        assert!(d.begin("b").is_none());
        assert_eq!(d.now(), Some(("a".into(), 5, 0)));
        d.cancel();
        assert!(first.cancel.load(Ordering::Relaxed));
        d.end(&Err::<(), _>("cancelled".into()));
        assert_eq!((d.now(), d.error()), (None, None), "a cancelled one leaves no error");
        // One that failed says why, and the next may start.
        d.begin("b").unwrap();
        d.end(&Err::<(), _>("no room".into()));
        assert_eq!((d.now(), d.error()), (None, Some("no room".into())));
        d.begin("c").unwrap();
        assert_eq!(d.error(), None);
        d.end(&Ok(()));
        assert_eq!((d.now(), d.error()), (None, None));
    }
}
