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
        // One run at a time: F3 again while one reads says so, and starts nothing.
        if self.plugin_view.is_some() {
            return self.status = Some(t!("plugins.busy_tui"));
        }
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
        let m = match rx.try_recv() {
            Ok(m) => m,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.plugin_view = None;
                return self.status = Some(t!("plugins.stopped_tui"));
            }
        };
        self.plugin_view = None;
        // Opened only where it was asked for: no dialog over the panels, the cursor still on
        // the file. Else the status line says it is ready, and F3 there shows it.
        let here = self.dialog.is_none() && self.panel().current().is_some_and(|e| e.path == m.file);
        match m.copy {
            Ok(copy) if here => {
                self.status = None;
                self.view_copy(&copy, &m.file, t!("plugins.shown_by_tui", "name" => m.plugin));
            }
            Ok(_) => self.status = Some(t!("plugins.ready_tui", "name" => m.plugin, "file" => m.file.file_name().unwrap_or_default().to_string_lossy(), "view" => self.key_label(coxswain_core::config::Action::View))),
            Err(e) => self.status = Some(format!("{}: {}", m.plugin, content::plain_error(&e))),
        }
    }
}
