//! *Convert e-book* in the terminal app (`coxswain_core::ebook`): F9 or the action menu makes a
//! MOBI, Kindle, FictionBook, LIT or Palm book an EPUB, AZW3 or PDF next to it, calibre running
//! on a thread, the status line saying how far it is; a first pull of its image is asked first.
//! F3 on a book shows it on the preview blocks (`coxswain_core::preview::Converted`).

use std::path::PathBuf;
use std::sync::mpsc;

use coxswain_core::config::Action;
use coxswain_core::ebook;
use coxswain_core::t;

use crate::runs::{self, Run, RunMsg};
use crate::{App, Dialog, MenuItem, MenuRun};

/// What is to be made of which books, and the question's text
/// with whether it pulls, or why it cannot run.
pub(crate) type EbookPlan = (&'static str, Vec<PathBuf>, Result<(String, bool), String>);

impl App {
    /// *Convert e-book* on the books among the marked entries (or the one under the cursor):
    /// the format from a menu. While one runs, the action stops it.
    pub(crate) fn ebook_menu(&mut self) {
        let books = self.panel().targets();
        self.ebook_menu_for(books);
    }

    /// The format menu for `books` (the preview's *Convert e-book*: the book it shows). While one
    /// runs, it stops it.
    pub(crate) fn ebook_menu_for(&mut self, books: Vec<PathBuf>) {
        if let Some(r) = &self.ebook {
            return self.status = Some(r.halt());
        }
        // A book only in the cloud is left out: it is not downloaded to be read.
        let books: Vec<PathBuf> = books.into_iter().filter(|p| ebook::is_ebook(p) && !coxswain_core::cloud::unasked(p) && p.is_file()).collect();
        if books.is_empty() {
            return self.status = Some(t!("ebook.none"));
        }
        let items = ebook::TO
            .iter()
            .enumerate()
            .map(|(i, &to)| MenuItem { key: (i + 1).to_string(), label: coxswain_core::i18n::tr(&format!("ebook.to_{to}"), &[]), run: MenuRun::Ebook(to, books.clone()), group: None })
            .collect();
        self.dialog = Some(Dialog::Menu { title: t!("action.convert_ebook"), filter: String::new(), items, cursor: 0, direct: true, feature: "ebooks", back: None });
    }

    /// The question, worked out on a thread (asking podman for the image takes a moment). A
    /// book to view whose calibre is ready is shown without one.
    pub(crate) fn ebook_ask(&mut self, to: &'static str, books: Vec<PathBuf>) {
        let (tx, rx) = mpsc::channel();
        let cfg = self.cfg.preview.clone();
        std::thread::spawn(move || {
            let books: Vec<PathBuf> = books.into_iter().filter(|b| ebook::formats_for(b).contains(&to)).collect();
            let plan = ebook::how(&cfg).map(|how| {
                let (about, pull) = ebook::about(&how);
                let what = match books.as_slice() {
                    [one] => {
                        let name = one.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let target = ebook::target(one, to).file_name().unwrap_or_default().to_string_lossy().into_owned();
                        t!("ebook.confirm_one", "name" => name, "target" => target)
                    }
                    many => t!("ebook.confirm_many", "n" => many.len(), "format" => to.to_uppercase()),
                };
                (format!("{what} {} {about}", t!("ebook.no_drm")), pull)
            });
            let _ = tx.send((to, books, plan));
        });
        self.ebook_plan = Some(rx);
    }

    pub(crate) fn poll_ebook_plan(&mut self) {
        let Some(rx) = &self.ebook_plan else { return };
        let Ok((to, books, plan)) = rx.try_recv() else { return };
        self.ebook_plan = None;
        if books.is_empty() {
            return self.status = Some(t!("ebook.none"));
        }
        let title = t!("action.convert_ebook");
        self.dialog = Some(match plan {
            Ok((text, _)) => Dialog::Ebook { title, text, to, books },
            Err(e) => Dialog::Message { title, text: format!("{e}\n\n{}", t!("searchable.settings_key", "key" => self.key_label(Action::Settings))) },
        });
    }

    pub(crate) fn ebook_start(&mut self, to: &'static str, books: Vec<PathBuf>) {
        let cfg = self.cfg.preview.clone();
        self.ebook = Some(Run::start("ebook", Action::ConvertEbook, books, move |books, stop, tell| {
            let made = ebook::run_all(&cfg, to, books, stop, |i| tell(RunMsg::At(i)), |s| {
                tell(RunMsg::Said(match s {
                    ebook::Said::Pulling(l) => runs::pulling(&cfg, ebook::TOOL, l),
                    ebook::Said::Line(l) => l.to_string(),
                }))
            });
            made.into_iter().map(|r| r.map(|p| vec![p])).collect()
        }));
        self.poll_ebook();
    }

    pub(crate) fn poll_ebook(&mut self) {
        if self.poll_run(|app| &mut app.ebook)
            && let Ok(ebook::How::Container { image, .. }) = ebook::how(&self.cfg.preview)
        {
            runs::used(&image);
        }
    }
}
