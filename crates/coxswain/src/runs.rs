//! A program at work on files, one after the other, on its thread, the status line saying how far
//! it is: *Make PDF searchable*, the conversions (`coxswain_core::media`), the exports
//! (`coxswain_core::export`) and *Convert e-book*. Each has a place of its own in `App`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use coxswain_core::config::Action;
use coxswain_core::i18n::tr;
use coxswain_core::t;

use crate::{App, failure};

/// What was made of each file, or why nothing was.
pub(crate) type Made = Vec<Result<Vec<PathBuf>, String>>;

pub(crate) enum RunMsg {
    /// The file it is at.
    At(usize),
    /// What the program said last.
    Said(String),
    Done(Made),
}

/// One run: what it works on, how far it is, and the flag that stops it.
pub(crate) struct Run {
    /// What its texts' keys begin with: `media` for `media.busy`, `media.done_one`, …
    pub(crate) texts: &'static str,
    /// The action that started it, which stops it.
    pub(crate) action: Action,
    pub(crate) names: Vec<String>,
    pub(crate) at: usize,
    pub(crate) line: String,
    /// The status line it showed last: another message is not written over.
    pub(crate) shown: String,
    pub(crate) started: Instant,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) rx: mpsc::Receiver<RunMsg>,
}

impl Run {
    /// `work` on `files` on a thread of its own, given the stop flag and where to say how far
    /// it is.
    pub(crate) fn start(
        texts: &'static str,
        action: Action,
        files: Vec<PathBuf>,
        work: impl FnOnce(&[PathBuf], &AtomicBool, &dyn Fn(RunMsg)) -> Made + Send + 'static,
    ) -> Run {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let names = files.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        let flag = stop.clone();
        std::thread::spawn(move || {
            let done = work(&files, &flag, &|m| drop(tx.send(m)));
            let _ = tx.send(RunMsg::Done(done));
        });
        Run { texts, action, names, at: 0, line: String::new(), shown: String::new(), started: Instant::now(), stop, rx }
    }

    /// *Stopping…*, in its own words.
    pub(crate) fn stopping(&self) -> String {
        match self.texts {
            "ebook" => t!("searchable.stopping"),
            texts => tr(&format!("{texts}.stopping"), &[]),
        }
    }

    /// Told to stop: what the status line then says.
    pub(crate) fn halt(&self) -> String {
        self.stop.store(true, Ordering::Relaxed);
        self.stopping()
    }
}

/// The line while the image of `tool` is pulled.
pub(crate) fn pulling(cfg: &coxswain_core::config::PreviewConfig, tool: &str, line: &str) -> String {
    let image = cfg.images.get(tool).map_or("", String::as_str);
    format!("{} {line}", t!("convert.pulling", "image" => coxswain_core::images::short(image)))
}

/// The image was used: what *Remove images not used for 90 days* goes by.
pub(crate) fn used(image: &str) {
    let _ = coxswain_core::state::AppState::edit(|st| coxswain_core::images::used(st, image, coxswain_core::fs::now()));
}

impl App {
    /// How far the run in `place` is, on the status line; when done, what came of it, and true.
    pub(crate) fn poll_run(&mut self, place: fn(&mut App) -> &mut Option<Run>) -> bool {
        let Some(action) = place(self).as_ref().map(|r| r.action) else { return false };
        // An action without a key is listed in the action menu, and stops it from there.
        let key = match self.key_label(action) {
            "" => format!("{} → {}", self.key_label(Action::Menu), self.action_label(action)),
            k => k.to_string(),
        };
        let Some(r) = place(self) else { return false };
        let mut done = None;
        while let Ok(msg) = r.rx.try_recv() {
            match msg {
                RunMsg::At(i) => (r.at, r.line) = (i, String::new()),
                RunMsg::Said(l) => r.line = l,
                RunMsg::Done(d) => done = Some(d),
            }
        }
        let texts = r.texts;
        let say = |key: &str, args: &[(&str, &str)]| tr(&format!("{texts}.{key}"), args);
        let Some(done) = done else {
            let (n, all, seconds) = ((r.at + 1).to_string(), r.names.len().to_string(), r.started.elapsed().as_secs().to_string());
            let args = [("name", r.names.get(r.at).map_or("", String::as_str)), ("seconds", &seconds), ("n", &n), ("all", &all)];
            let busy = say(if r.names.len() > 1 { "busy_of" } else { "busy" }, &args);
            let tail = if r.stop.load(Ordering::Relaxed) { r.stopping() } else { t!("searchable.stop_key", "key" => key) };
            let line = if r.line.is_empty() { String::new() } else { format!(" · {}", r.line) };
            let new = format!("{busy}{line} · {tail}");
            let before = std::mem::replace(&mut r.shown, new.clone());
            if self.status.as_ref().is_none_or(|s| *s == before) {
                self.status = Some(new);
            }
            return false;
        };
        let r = place(self).take().expect("a run");
        let (mut made, mut failed) = (vec![], vec![]);
        for (result, name) in done.into_iter().zip(&r.names) {
            match result {
                Ok(files) => made.extend(files),
                Err(e) => failed.push(format!("{name}: {e}")),
            }
        }
        self.reload();
        if r.stop.load(Ordering::Relaxed) {
            self.status = Some(say("stopped", &[]));
        } else if !failed.is_empty() {
            self.status = None;
            self.dialog = Some(failure(say("failed", &[]), &failed.join("\n")));
        } else {
            self.status = Some(match made.as_slice() {
                [one] => say("done_one", &[("name", &one.file_name().unwrap_or_default().to_string_lossy())]),
                many => say("done_many", &[("n", &many.len().to_string())]),
            });
        }
        true
    }
}
