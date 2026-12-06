//! F3 on a file a plugin shows (#1199): the plugin runs on a thread (the UI keeps drawing; a
//! call ends at its fuel, memory or 10 s at most), its preview is written as plain lines
//! (`content::lines`) and paged in the viewer. An error is said on the status line, never ends
//! the app. A build with the `plugins` feature only.

use crate::App;
use coxswain_core::plugins::registry::Claim;
use coxswain_core::plugins::{content, run};
use coxswain_core::t;
use std::path::PathBuf;
use std::sync::mpsc;

/// What the thread made: the file, the plugin's name, and the copy to view or why there is none.
pub struct Made {
    file: PathBuf,
    plugin: String,
    copy: Result<PathBuf, String>,
}

impl App {
    pub(crate) fn plugin_view(&mut self, file: PathBuf, c: Claim) {
        let plugin = content::line(&c.manifest.name);
        self.status = Some(t!("plugins.reading_with", "name" => plugin));
        let (tx, rx) = mpsc::channel();
        let f = file.clone();
        std::thread::spawn(move || {
            let copy = run::preview(&f, &c).map_err(|e| e.to_string()).and_then(|p| run::text_copy(&f, &p).map_err(|e| e.to_string()));
            let _ = tx.send(Made { file: f, plugin, copy });
        });
        self.plugin_view = Some(rx);
    }

    pub(crate) fn poll_plugin_view(&mut self) {
        let Some(rx) = &self.plugin_view else { return };
        let Ok(m) = rx.try_recv() else { return };
        self.plugin_view = None;
        match m.copy {
            Ok(copy) => {
                self.status = None;
                self.view_copy(&copy, &m.file, t!("plugins.shown_by_tui", "name" => m.plugin));
            }
            Err(e) => self.status = Some(format!("{}: {}", m.plugin, content::plain_error(&e))),
        }
    }
}
