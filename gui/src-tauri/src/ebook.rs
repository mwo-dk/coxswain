//! *Convert e-book* (`coxswain_core::ebook`): calibre makes an EPUB, AZW3 or PDF of each book,
//! next to it. Asked first (what it writes, which calibre runs, the first pull and its size),
//! one run at a time, the status line saying how far it is with a Stop button.

use coxswain_core::ebook;
use coxswain_core::t;
use serde::Serialize;
use std::path::PathBuf;

use crate::Res;
use crate::convert::{FileRuns, FilesProgress, one_each, pulling, run_files};

/// What a run would do with `paths` as `to`, for the question before it.
#[derive(Serialize)]
pub struct Plan {
    /// The books among what was picked, and the name each one's copy gets.
    books: Vec<PathBuf>,
    targets: Vec<String>,
    /// Which calibre runs, and the first pull with its size.
    about: String,
    /// Why it cannot run here: turned off, what to install, or which setting to change.
    missing: Option<String>,
}

#[tauri::command]
pub async fn ebook_plan(paths: Vec<PathBuf>, to: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<Plan> {
    let cfg = ctx.cfg().preview.clone();
    crate::blocking(move || {
        // A book only in the cloud is not fetched to be read; one already in `to` has nothing to become.
        let books: Vec<PathBuf> = paths.into_iter().filter(|p| ebook::formats_for(p).contains(&to.as_str()) && ebook::is_ebook(p) && crate::here(p).is_ok() && p.is_file()).collect();
        let targets = books.iter().map(|p| ebook::target(p, &to).file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        let (about, missing) = match ebook::how(&cfg) {
            Ok(how) => (ebook::about(&how).0, None),
            Err(e) => (String::new(), Some(e)),
        };
        Ok(Plan { books, targets, about, missing })
    })
    .await
}

pub static RUN: FileRuns = FileRuns::new();

/// Convert each of `paths` into `to`, one after the other. The files made, or what failed
/// (`name: why`, one per line).
#[tauri::command]
pub async fn ebook_run(paths: Vec<PathBuf>, to: String, ctx: tauri::State<'_, crate::Ctx>) -> Res<Vec<PathBuf>> {
    run_files(&ctx, &RUN, t!("ebook.busy_already"), paths, move |cfg, books, stop, at, line| {
        let done = ebook::run_all(cfg, &to, books, stop, at, |said| line(match said {
            ebook::Said::Pulling(l) => pulling(cfg, ebook::TOOL, l),
            ebook::Said::Line(l) => l.to_string(),
        }));
        (one_each(done), if let Ok(ebook::How::Container { image, .. }) = ebook::how(cfg) { Some(image) } else { None })
    })
    .await
}

#[tauri::command]
pub fn ebook_progress() -> Option<FilesProgress> {
    RUN.progress()
}

/// Stop the run under way: the book being worked on gets no copy, the rest are not started.
#[tauri::command]
pub fn ebook_stop() {
    RUN.stop();
}
