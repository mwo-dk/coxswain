//! The PDF preview (`docs/plugins/interactive.md`, row 11; `docs/previews/documents.md`). The
//! desktop app shows the file in the platform's PDF viewer (a `media` block). The terminal app
//! turns pages in a `pager`: each page as a picture (`hayro`, pure Rust, drawn in half blocks)
//! and as its text, in two tabs, with a button to go to a page.
//!
//! The file is read once, at open, and its page index made then (`extract::pdf::Paged`, which
//! loads the document on a thread of its own); a page is read or drawn only when it is shown, so
//! page 2,000 costs what page 1 does. Search keeps its own reader (`extract::pdf::pages`).

use std::ops::Range;

use super::{
    App, Arena, Block, Button, Count, Error, Event, Files, Got, Kind, Next, Offer, Preview, Span,
    Step, Want,
};
use crate::extract::pdf::Paged;

/// The most bytes of a PDF read for its pages in the terminal app.
const MOST: u64 = 256 * 1024 * 1024;

/// Block ids. Pages' blocks are numbered from a base each: unique in the session.
const ROOT: u32 = 1;
const TABS: u32 = 2;
const PICTURES: u32 = 3;
const TEXTS: u32 = 4;
const BUTTONS: u32 = 5;
const MEDIA: u32 = 6;
const NOTE: u32 = 7;
const BYTES: u32 = 8;
const TEXT_PAGE: u32 = 0x1000_0000;
const PICTURE_PAGE: u32 = 0x2000_0000;
/// The most pages a pager turns: every page has ids of its own under the next base.
const MOST_PAGES: u64 = 0x0fff_ffff;

/// A PDF open for its preview.
pub struct Pdf {
    files: Files,
    app: App,
    size: u64,
    /// Why the pages cannot be shown, when they cannot.
    unreadable: Option<String>,
    text: Option<Paged>,
    #[cfg(feature = "pdf_pictures")]
    pictures: Option<pictures::Pictures>,
    pages: u64,
    current: u64,
    /// The text of the page last read: its number, the text and its lines.
    page: Option<(u64, String, Vec<Range<u32>>)>,
    /// The page read last could not be read.
    unread: bool,
    /// What the user searches the pages' text for (`/` in a page), in lower case; the pagers'
    /// and pages' revision, which a new search changes.
    query: String,
    revision: u32,
    /// What `fetch` got ready.
    got: Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ready {
    Nothing,
    /// A page as a view: of the picture pager (true) or of the text pager.
    Page(bool, u64),
    /// Lines of the page read.
    Lines(Range<u64>),
    /// The numbers of the page's lines that hold the search, a range of them.
    Hits(Range<u64>),
    /// The PNG of a page.
    #[cfg(feature = "pdf_pictures")]
    Tile(Vec<u8>),
}

impl std::fmt::Debug for Pdf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pdf")
            .field("app", &self.app)
            .field("pages", &self.pages)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl Pdf {
    fn pictured(&self) -> bool {
        #[cfg(feature = "pdf_pictures")]
        return self.pictures.is_some();
        #[cfg(not(feature = "pdf_pictures"))]
        false
    }

    /// The text of page `n`, read once while it is shown.
    fn read(&mut self, n: u64) {
        if self.page.as_ref().is_some_and(|p| p.0 == n) {
            return;
        }
        // None: the reader gave up on this document (or ran out of time); the page says so.
        let text = self.text.as_ref().and_then(|t| t.page(n as usize));
        self.unread = text.is_none();
        let text = text.unwrap_or_default();
        self.files.work().made(1);
        let mut lines = vec![];
        let mut start = 0;
        for (at, _) in text.match_indices('\n') {
            lines.push(start as u32..at as u32);
            start = at + 1;
        }
        if start < text.len() {
            lines.push(start as u32..text.len() as u32);
        }
        self.page = Some((n, text, lines));
    }

    /// Whether a line holds the search (none: no line).
    fn hit(&self, line: &str) -> bool {
        !self.query.is_empty() && line.to_lowercase().contains(&self.query)
    }

    fn page_lines(&self) -> &[Range<u32>] {
        self.page.as_ref().map_or(&[], |p| &p.2)
    }
}

impl Preview for Pdf {
    fn open(
        files: Files,
        _: &str,
        offer: &Offer,
        state: Option<&[u8]>,
    ) -> Result<(Self, Kind), Error> {
        let size = files.size(0)?;
        let mut pdf = Pdf {
            files,
            app: offer.app,
            size,
            unreadable: None,
            text: None,
            #[cfg(feature = "pdf_pictures")]
            pictures: None,
            pages: 0,
            current: 0,
            page: None,
            unread: false,
            query: String::new(),
            revision: 0,
            got: Ready::Nothing,
        };
        // The desktop app's viewer reads the file itself.
        if offer.app == App::Desktop {
            return Ok((pdf, Kind::Blocks));
        }
        if size > MOST {
            pdf.unreadable = Some(crate::t!("pdf.too_large", "mb" => MOST >> 20));
            return Ok((pdf, Kind::Blocks));
        }
        let mut bytes = Vec::with_capacity(size as usize);
        std::io::Read::read_to_end(
            &mut std::io::Read::take(pdf.files.open(0)?, MOST),
            &mut bytes,
        )?;
        // The text's page index and the pictures' are made at once, each on its own thread, from
        // the one copy of the file: the text reader lets go of it once loaded (#1451).
        let bytes = std::sync::Arc::new(bytes);
        #[cfg(feature = "pdf_pictures")]
        {
            let shared = bytes.clone();
            let (pictures, text) = std::thread::scope(|s| {
                let p = s.spawn(|| pictures::Pictures::open(shared));
                let t = Paged::open(bytes);
                (p.join().ok().flatten(), t)
            });
            pdf.pictures = pictures;
            pdf.text = text;
        }
        #[cfg(not(feature = "pdf_pictures"))]
        {
            pdf.text = Paged::open(bytes);
        }
        let text_pages = pdf.text.as_ref().map_or(0, |t| t.len() as u64);
        #[cfg(feature = "pdf_pictures")]
        let drawn_pages = pdf.pictures.as_ref().map_or(0, |p| p.len() as u64);
        #[cfg(not(feature = "pdf_pictures"))]
        let drawn_pages = 0;
        pdf.pages = text_pages.max(drawn_pages).min(MOST_PAGES);
        if pdf.pages == 0 {
            pdf.unreadable = Some(crate::t!("pdf.unreadable"));
        }
        if let Some(s) = state.and_then(|s| <[u8; 8]>::try_from(s).ok()) {
            pdf.current = u64::from_le_bytes(s).min(pdf.pages.saturating_sub(1));
        }
        Ok((pdf, Kind::Blocks))
    }

    fn open_text(files: Files, _: &str) -> Result<Self, Error> {
        // Search keeps its own reader (`extract::pdf::pages`); a session for text gives none.
        Ok(Pdf {
            size: files.size(0)?,
            files,
            app: App::Terminal,
            unreadable: None,
            text: None,
            #[cfg(feature = "pdf_pictures")]
            pictures: None,
            pages: 0,
            current: 0,
            page: None,
            unread: false,
            query: String::new(),
            revision: 0,
            got: Ready::Nothing,
        })
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        let last = self.pages.saturating_sub(1);
        let to = match event {
            Event::Step(PICTURES | TEXTS, step) => match step {
                Step::By(n) => self.current.saturating_add_signed(n).min(last),
                Step::First => 0,
                Step::Last => last,
                Step::Aside(_) => self.current,
            },
            Event::Press("go", Some(n)) => match n.trim().parse::<u64>() {
                Ok(n) if (1..=self.pages).contains(&n) => n - 1,
                _ => return Ok(Next::Same),
            },
            // A search in a page's text: its lines that hold it are marked, N goes to the next.
            Event::Query(Some(b), q) if (TEXT_PAGE..PICTURE_PAGE).contains(&b) => {
                self.query = q.trim().to_lowercase();
                self.revision = self.revision.wrapping_add(1);
                return Ok(Next::View);
            }
            _ => return Ok(Next::Same),
        };
        if to == self.current {
            return Ok(Next::Same);
        }
        self.current = to;
        Ok(Next::View)
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.state.extend(self.current.to_le_bytes());
        if self.app == App::Desktop {
            let mime = out.text("application/pdf");
            let alt = out.text("PDF");
            out.block(
                MEDIA,
                0,
                Block::Media {
                    file: 0,
                    range: 0..self.size,
                    mime,
                    alt,
                    poster: None,
                },
            );
            return;
        }
        if let Some(why) = &self.unreadable {
            let line = out.line([Span {
                text: why.as_str().into(),
                ..Span::default()
            }]);
            out.block(NOTE, 0, Block::Note { lines: line..line + 1 });
            return;
        }
        let pages = Count::Exact(self.pages);
        let current = self.current;
        // The root: the pages above, the button below.
        out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        // The pages as pictures and as text, in tabs; text alone where nothing draws them.
        let shown = if self.pictured() {
            let pictures = out.make(format_args!("{}", crate::t!("pdf.pictures")));
            let text = out.make(format_args!("{}", crate::t!("pdf.text")));
            let bytes = out.make(format_args!("{}", crate::t!("pdf.bytes")));
            let labels = out.texts([pictures, text, bytes]);
            let at = out.children.len() as u32;
            let tabs = out.block(TABS, 0, Block::Tabs { labels, children: at..at + 3, shown: 0 });
            let a = out.block(PICTURES, self.revision, Block::Pager { pages, current });
            let b = out.block(TEXTS, self.revision, Block::Pager { pages, current });
            let c = out.block(BYTES, 0, Block::Bytes { file: 0, range: 0..self.size });
            out.children.extend([a, b, c]);
            // The arrows turn the pages from the start; the same target each view, so a step
            // in the Text tab leaves the focus there.
            out.head.focus = Some((a, super::Target::Item(0)));
            tabs
        } else {
            let text = out.make(format_args!("{}", crate::t!("pdf.text")));
            let bytes = out.make(format_args!("{}", crate::t!("pdf.bytes")));
            let labels = out.texts([text, bytes]);
            let at = out.children.len() as u32;
            let tabs = out.block(TABS, 0, Block::Tabs { labels, children: at..at + 2, shown: 0 });
            let a = out.block(TEXTS, self.revision, Block::Pager { pages, current });
            let c = out.block(BYTES, 0, Block::Bytes { file: 0, range: 0..self.size });
            out.children.extend([a, c]);
            out.head.focus = Some((a, super::Target::Item(0)));
            tabs
        };
        let label = out.make(format_args!("{}", crate::t!("pdf.go")));
        let prompt = out.make(format_args!("{}", crate::t!("pdf.go_prompt", "count" => self.pages)));
        let at = out.buttons.len() as u32;
        out.buttons.push(Button {
            id: "go".into(),
            label,
            key: "g".into(),
            enabled: self.pages > 1,
            prompt,
            ..Default::default()
        });
        let buttons = out.block(BUTTONS, 0, Block::Buttons { buttons: at..at + 1 });
        let children = out.children.len() as u32;
        out.children.extend([shown, buttons]);
        let shares = out.shares.len() as u32;
        out.shares.extend([96, 4]);
        out.blocks[0].block = Block::Split {
            across: false,
            children: children..children + 2,
            shares: shares..shares + 2,
        };
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        if revision != self.revision {
            return Err(Error::Stale);
        }
        let bad = || Error::Failed("no such part".into());
        self.got = match (block, want) {
            (PICTURES | TEXTS, Want::Page(n)) if n < self.pages => {
                let picture = block == PICTURES;
                if !picture {
                    self.read(n);
                }
                Ready::Page(picture, n)
            }
            (b, Want::Lines(r)) if (TEXT_PAGE..PICTURE_PAGE).contains(&b) => {
                self.read(u64::from(b - TEXT_PAGE));
                let n = self.page_lines().len() as u64;
                let start = r.start.min(n);
                Ready::Lines(start..r.end.clamp(start, n).min(start.saturating_add(super::MAX_LINES)))
            }
            (b, Want::Hits(r)) if (TEXT_PAGE..PICTURE_PAGE).contains(&b) => {
                self.read(u64::from(b - TEXT_PAGE));
                Ready::Hits(r.start..r.end.min(r.start.saturating_add(super::MAX_HITS)))
            }
            #[cfg(feature = "pdf_pictures")]
            (b, Want::Tile(0, 0, 0)) if b >= PICTURE_PAGE => {
                let n = u64::from(b - PICTURE_PAGE);
                // A page hayro cannot draw is no picture (the app keeps it so, and says so);
                // only a page given up on is an error, tried again on the next draw.
                let png = self
                    .pictures
                    .as_ref()
                    .and_then(|p| p.draw(n as usize))
                    .ok_or_else(|| Error::Failed(crate::t!("pdf.not_drawn")))?
                    .map_or(vec![], |d| d.png);
                self.files.work().made(1);
                Ready::Tile(png)
            }
            _ => return Err(bad()),
        };
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.got {
            Ready::Nothing => {}
            &Ready::Page(picture, n) => {
                out.got = Got::Page;
                #[cfg(feature = "pdf_pictures")]
                if picture {
                    let (width, height) = self
                        .pictures
                        .as_ref()
                        .and_then(|p| p.size(n as usize))
                        .unwrap_or((1, 1));
                    let alt = out.make(format_args!(
                        "{}",
                        crate::t!("preview.page_of", "n" => n + 1, "count" => self.pages)
                    ));
                    let alt = out.text(alt);
                    out.block(
                        PICTURE_PAGE + n as u32,
                        self.revision,
                        Block::Picture {
                            width,
                            height,
                            source: super::PictureSource::Tiles(None),
                            alt,
                            regions: 0..0,
                        },
                    );
                    return;
                }
                let _ = picture;
                let lines = self.page_lines().len() as u64;
                if lines == 0 {
                    let why = if self.unread { "pdf.not_read" } else { "pdf.no_text" };
                    let text = out.make(format_args!("{}", crate::t!(why)));
                    let line = out.line([Span {
                        text,
                        ..Span::default()
                    }]);
                    out.block(TEXT_PAGE + n as u32, self.revision, Block::Note { lines: line..line + 1 });
                } else {
                    let language = out.text("");
                    out.block(
                        TEXT_PAGE + n as u32,
                        self.revision,
                        Block::Text {
                            lines: Count::Exact(lines),
                            language,
                            wrap: true,
                            header: None,
                        },
                    );
                }
            }
            Ready::Lines(r) => {
                out.got = Got::Lines;
                let Some((_, text, lines)) = &self.page else { return };
                for (i, l) in lines[r.start as usize..r.end as usize].iter().enumerate() {
                    let line = &text[l.start as usize..l.end as usize];
                    if self.hit(line) {
                        out.marks.push((super::Target::Row(r.start + i as u64), super::Marks::HIT));
                    }
                    out.line([Span {
                        text: line.into(),
                        ..Span::default()
                    }]);
                }
            }
            Ready::Hits(r) => {
                out.got = Got::Hits;
                let Some((_, text, lines)) = &self.page else { return };
                let hits = lines.iter().enumerate().filter(|(_, l)| self.hit(&text[l.start as usize..l.end as usize]));
                out.hits.extend(hits.map(|(i, _)| i as u64).skip(r.start as usize).take(r.end.saturating_sub(r.start) as usize));
            }
            #[cfg(feature = "pdf_pictures")]
            Ready::Tile(png) => out.got = Got::Tile(png),
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

/// Pages drawn as pictures by `hayro`, on a thread of its own that owns the document: a page
/// that takes too long is given up on without holding the app.
#[cfg(feature = "pdf_pictures")]
mod pictures {
    use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    /// The longer side of a page drawn, in pixels: more than a terminal shows in half blocks.
    const SIDE: f32 = 1024.0;
    /// How long a page may take to be drawn.
    const TIME: Duration = Duration::from_secs(10);
    const STACK: usize = 16 * 1024 * 1024;

    pub struct Drawn {
        pub png: Vec<u8>,
    }

    enum Ask {
        Size(usize, Turn, mpsc::SyncSender<Option<(u32, u32)>>),
        Draw(usize, Turn, mpsc::SyncSender<Option<Drawn>>),
    }

    /// Pages that took too long and are still being drawn, in every session: hayro has no way
    /// to be stopped, so a thread on a page that never ends runs on. At most `MOST_STUCK` such
    /// threads: past them no PDF is drawn, until one ends (its pages are then given as text).
    pub(super) static STUCK: AtomicUsize = AtomicUsize::new(0);
    const MOST_STUCK: usize = 2;

    pub struct Pictures {
        pages: usize,
        ask: mpsc::Sender<Ask>,
        /// A page took too long: the thread is still on it, and no more are asked for.
        stuck: std::cell::Cell<bool>,
        wait: Duration,
    }

    /// One question to the thread: pending, answered, or given up on by its asker. Whichever
    /// side comes second settles the count of stuck threads, so it never leaks.
    #[derive(Clone, Default)]
    struct Turn(Arc<AtomicU8>);
    const PENDING: u8 = 0;
    const ANSWERED: u8 = 1;
    const GIVEN_UP: u8 = 2;

    impl Turn {
        /// The thread is done with it (answered, failed or panicked): a thread its asker gave up
        /// on is no longer stuck.
        fn done(&self) {
            if self.0.compare_exchange(PENDING, ANSWERED, Ordering::AcqRel, Ordering::Acquire).is_err() {
                STUCK.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }

    /// Done when dropped, a panic's unwinding too.
    struct Doing(Turn);
    impl Drop for Doing {
        fn drop(&mut self) {
            self.0.done();
        }
    }

    /// Does `work` for a question and answers it: a panic in hayro is an answer of none.
    fn answer<T>(turn: Turn, back: &mpsc::SyncSender<Option<T>>, work: impl FnOnce() -> Option<T>) {
        let doing = Doing(turn);
        let a = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok().flatten();
        let _ = back.send(a);
        drop(doing);
    }

    /// The answer within `wait`: `Err` when none came, and the thread is then counted as
    /// stuck until it is done.
    fn wait<T>(turn: &Turn, answer: &mpsc::Receiver<Option<T>>, wait: Duration) -> Result<Option<T>, ()> {
        match answer.recv_timeout(wait) {
            Ok(a) => Ok(a),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if turn.0.compare_exchange(PENDING, GIVEN_UP, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    STUCK.fetch_add(1, Ordering::Relaxed);
                    return Err(());
                }
                // Done meanwhile: its answer was sent first.
                Ok(answer.try_recv().ok().flatten())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(None),
        }
    }

    impl Pictures {
        /// The pages of the PDF in `bytes`, when it is one the text reader would load (`light`)
        /// and hayro reads it within `TIME`.
        pub fn open(bytes: impl Into<Arc<Vec<u8>>>) -> Option<Pictures> {
            Self::open_with(bytes.into(), TIME, None)
        }

        /// `hold`: a test's lock, taken before each answer.
        pub(super) fn open_with(bytes: Arc<Vec<u8>>, time: Duration, hold: Option<Arc<Mutex<()>>>) -> Option<Pictures> {
            if STUCK.load(Ordering::Relaxed) >= MOST_STUCK || !crate::extract::pdf::light(&bytes) {
                return None;
            }
            let (ask, asked) = mpsc::channel::<Ask>();
            let (opened, open) = mpsc::sync_channel(1);
            let turn = Turn::default();
            let first = turn.clone();
            let held = move || {
                if let Some(h) = &hold {
                    drop(h.lock().unwrap_or_else(|e| e.into_inner()));
                }
            };
            // A panic in hayro is caught; the thread's name keeps the app's panic hook from
            // taking it as the app's own (the terminal app would leave its screen).
            crate::extract::pdf::quiet();
            std::thread::Builder::new()
                .name(crate::extract::pdf::THREAD.into())
                .stack_size(STACK)
                .spawn(move || {
                    let mut pdf = None;
                    answer(first, &opened, || {
                        let p = hayro::hayro_syntax::Pdf::new(bytes).ok()?;
                        let pages = p.pages().len();
                        pdf = Some(p);
                        held();
                        Some(pages)
                    });
                    let Some(pdf) = pdf else { return };
                    for a in asked {
                        match a {
                            Ask::Size(n, turn, back) => answer(turn, &back, || {
                                let s = size(&pdf, n).map(|s| s.0);
                                held();
                                s
                            }),
                            Ask::Draw(n, turn, back) => answer(turn, &back, || {
                                let d = draw(&pdf, n);
                                held();
                                d
                            }),
                        }
                    }
                })
                .ok()?;
            let pages = wait(&turn, &open, time).ok()??;
            Some(Pictures {
                pages,
                ask,
                stuck: false.into(),
                wait: time,
            })
        }

        pub fn len(&self) -> usize {
            self.pages
        }

        #[cfg(test)]
        pub(super) fn set_wait(&mut self, wait: Duration) {
            self.wait = wait;
        }

        /// The thread's answer: none when it gave none in time, is stuck, or is gone; some(none)
        /// when it could not do it.
        fn asked<T>(&self, make: impl FnOnce(Turn, mpsc::SyncSender<Option<T>>) -> Ask) -> Option<Option<T>> {
            if self.stuck.get() || STUCK.load(Ordering::Relaxed) >= MOST_STUCK {
                return None;
            }
            let turn = Turn::default();
            let (back, answer) = mpsc::sync_channel(1);
            self.ask.send(make(turn.clone(), back)).ok()?;
            match wait(&turn, &answer, self.wait) {
                Ok(a) => Some(a),
                Err(()) => {
                    self.stuck.set(true);
                    None
                }
            }
        }

        /// The size page `n` is drawn at, in pixels.
        pub fn size(&self, n: usize) -> Option<(u32, u32)> {
            self.asked(|turn, back| Ask::Size(n, turn, back)).flatten()
        }

        /// Page `n` drawn, as a PNG: none when the thread gave no answer, some(none) when hayro
        /// could not draw it.
        pub fn draw(&self, n: usize) -> Option<Option<Drawn>> {
            self.asked(|turn, back| Ask::Draw(n, turn, back))
        }
    }

    /// The pixels page `n` is drawn at, and its scale.
    fn size(pdf: &hayro::hayro_syntax::Pdf, n: usize) -> Option<((u32, u32), f32)> {
        let (w, h) = pdf.pages().get(n)?.render_dimensions();
        if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 {
            return None;
        }
        let scale = SIDE / w.max(h);
        Some((((w * scale).max(1.0) as u32, (h * scale).max(1.0) as u32), scale))
    }

    fn draw(pdf: &hayro::hayro_syntax::Pdf, n: usize) -> Option<Drawn> {
        let (_, scale) = size(pdf, n)?;
        let page = pdf.pages().get(n)?;
        let pixmap = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hayro::render(
                page,
                &hayro::RenderCache::new(),
                &hayro::hayro_interpret::InterpreterSettings::default(),
                &hayro::RenderSettings::default(),
                &hayro::PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: hayro::vello_cpu::color::palette::css::WHITE,
                },
            )
        }))
        .ok()?;
        let (w, h) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
        // On white every pixel is opaque, so premultiplied is plain RGBA.
        let rgba = image::RgbaImage::from_raw(w, h, pixmap.data_as_u8_slice().to_vec())?;
        let mut png = vec![];
        rgba.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some(Drawn { png })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Host, Session};
    use std::time::Instant;

    /// A PDF of `n` pages, page k saying "Page k".
    fn pdf(n: usize) -> Vec<u8> {
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            String::new(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        ];
        let mut kids = vec![];
        for k in 1..=n {
            let text = format!("BT /F1 24 Tf 72 720 Td (Page {k}) Tj ET");
            kids.push(format!("{} 0 R", objs.len() + 1));
            objs.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
                objs.len() + 2
            ));
            objs.push(format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()));
        }
        objs[1] = format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" "));
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut at = vec![];
        for (i, o) in objs.iter().enumerate() {
            at.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let start = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for a in at {
            out.extend(format!("{a:010} 00000 n \n").as_bytes());
        }
        out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    fn file(name: &str, bytes: &[u8]) -> (std::path::PathBuf, Files) {
        let dir = std::env::temp_dir().join(format!("coxswain-pdf-preview-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.pdf");
        std::fs::write(&path, bytes).unwrap();
        (dir, Files::path(&path))
    }

    fn page_text(host: &mut Host<Session>, pager: u32, n: u64) -> String {
        let rev = host.view(|a| a.blocks.iter().find(|p| p.id == pager).unwrap().revision).unwrap();
        let (id, rev) = host
            .fetch(pager, rev, Want::Page(n), Instant::now(), |a| (a.blocks[0].id, a.blocks[0].revision))
            .unwrap();
        host.fetch(id, rev, Want::Lines(0..50), Instant::now(), |a| {
            a.lines
                .iter()
                .map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap()
    }

    #[test]
    fn pages_turn_and_are_read_one_at_a_time() {
        let (dir, files) = file("turn", &pdf(30));
        let offer = Offer::terminal("en-GB", 80, 24);
        let mut host = Host::<Session>::open(files.clone(), "pdf", offer, Instant::now()).unwrap();
        assert!(matches!(host.session(), Some(Session::Pdf(_))));
        let (pagers, go) = host
            .view(|a| {
                let pagers: Vec<(u32, u64)> = a
                    .blocks
                    .iter()
                    .filter_map(|p| match p.block {
                        Block::Pager { pages, current } => Some((p.id, pages.get() * 1000 + current)),
                        _ => None,
                    })
                    .collect();
                (pagers, a.buttons.iter().any(|b| a.str(&b.id) == "go" && !a.str(&b.prompt).is_empty()))
            })
            .unwrap();
        assert!(go, "a button to go to a page, asking for its number");
        assert!(pagers.contains(&(TEXTS, 30_000)), "{pagers:?}");
        assert_eq!(files.work().items(), 0, "no page read before one is shown");
        assert!(page_text(&mut host, TEXTS, 0).contains("Page 1"));
        // A range the wrong way round, or past the page, gives nothing rather than a panic.
        let id = host.fetch(TEXTS, 0, Want::Page(0), Instant::now(), |a| a.blocks[0].id).unwrap();
        #[allow(clippy::reversed_empty_ranges)]
        let wrong = 5..2;
        let got = host.fetch(id, 0, Want::Lines(wrong), Instant::now(), |a| a.lines.len()).unwrap();
        assert_eq!(got, 0);
        // A search in the page: the line marked, its number a hit, and a new revision.
        assert!(matches!(host.event(Event::Query(Some(id), "PAGE 1"), Instant::now()), Ok(Next::View)));
        assert!(matches!(host.fetch(TEXTS, 0, Want::Page(0), Instant::now(), |_| ()), Err(Error::Stale)));
        let id = host.fetch(TEXTS, 1, Want::Page(0), Instant::now(), |a| a.blocks[0].id).unwrap();
        let hits = host.fetch(id, 1, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap();
        assert_eq!(hits, [0]);
        let marks = host.fetch(id, 1, Want::Lines(0..5), Instant::now(), |a| a.marks.clone()).unwrap();
        assert_eq!(marks, [(crate::preview::Target::Row(0), crate::preview::Marks::HIT)]);
        assert!(matches!(host.event(Event::Query(Some(id), ""), Instant::now()), Ok(Next::View)));
        assert!(matches!(host.event(Event::Step(TEXTS, Step::Last), Instant::now()), Ok(Next::View)));
        assert!(matches!(host.event(Event::Step(TEXTS, Step::By(1)), Instant::now()), Ok(Next::Same)));
        assert!(page_text(&mut host, TEXTS, 29).contains("Page 30"));
        assert!(matches!(host.event(Event::Press("go", Some(" 7 ")), Instant::now()), Ok(Next::View)));
        assert!(matches!(host.event(Event::Press("go", Some("31")), Instant::now()), Ok(Next::Same)));
        host.view(|_| ());
        assert_eq!(host.state(), 6u64.to_le_bytes());
        assert!(page_text(&mut host, TEXTS, 6).contains("Page 7"));
        assert_eq!(files.work().items(), 3, "each page read once, when shown");
        assert!(matches!(host.fetch(TEXTS, 2, Want::Page(30), Instant::now(), |_| ()), Err(Error::Failed(_))));
        assert!(matches!(host.fetch(TEXTS, 1, Want::Page(0), Instant::now(), |_| ()), Err(Error::Stale)));
        #[cfg(feature = "pdf_pictures")]
        {
            assert!(pagers.contains(&(PICTURES, 30_000)), "{pagers:?}");
            let (id, size) = host
                .fetch(PICTURES, 2, Want::Page(0), Instant::now(), |a| match a.blocks[0].block {
                    Block::Picture { width, height, .. } => (a.blocks[0].id, (width, height)),
                    _ => panic!("no picture"),
                })
                .unwrap();
            assert_eq!(size.1, 1024, "a page drawn 1024 pixels high: {size:?}");
            let png = host
                .fetch(id, 2, Want::Tile(0, 0, 0), Instant::now(), |a| match a.got {
                    Got::Tile(png) => png.to_vec(),
                    _ => vec![],
                })
                .unwrap();
            let img = image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!(img.dimensions(), size);
            assert!(img.pixels().any(|p| p[0] < 128), "the page's text is drawn in black");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(feature = "pdf_pictures")]
    #[test]
    fn a_page_that_is_not_drawn_in_time_is_given_up_on_and_counted_until_it_ends() {
        use pictures::{Pictures, STUCK};
        use std::sync::atomic::Ordering;
        let hold = std::sync::Arc::new(std::sync::Mutex::new(()));
        let mut p = Pictures::open_with(pdf(2).into(), crate::test_limit(std::time::Duration::from_secs(60)), Some(hold.clone())).unwrap();
        assert_eq!(p.len(), 2);
        assert!(p.draw(0).flatten().is_some());
        // The thread does not answer (held here): the session stops waiting and asks no more,
        // and the thread is counted as stuck while it is on the page.
        p.set_wait(std::time::Duration::from_millis(1));
        let before = STUCK.load(Ordering::Relaxed);
        let held = hold.lock().unwrap();
        assert!(p.draw(1).is_none());
        assert!(STUCK.load(Ordering::Relaxed) > before);
        assert!(p.size(0).is_none(), "a stuck session asks for no more pages");
        // Once it ends, it is no longer counted.
        drop(held);
        let until = Instant::now() + crate::test_limit(std::time::Duration::from_secs(60));
        while STUCK.load(Ordering::Relaxed) > before && Instant::now() < until {
            std::thread::yield_now();
        }
        assert_eq!(STUCK.load(Ordering::Relaxed), before);
        // What hayro cannot read gives no pictures (the pages are then given as text).
        assert!(Pictures::open(b"%PDF-1.7\n".repeat(10)).is_none());
    }

    #[test]
    fn the_desktop_shows_the_file_in_its_viewer_and_reads_nothing() {
        let bytes = pdf(2);
        let (dir, files) = file("desktop", &bytes);
        let offer = Offer::desktop("en-GB", 800, 600);
        let mut host = Host::<Session>::open(files.clone(), "pdf", offer, Instant::now()).unwrap();
        let media = host
            .view(|a| match &a.blocks[..] {
                [p] => match &p.block {
                    Block::Media { file: 0, range, mime, .. } => Some((range.clone(), a.str(&a.texts[(*mime) as usize]).to_string())),
                    _ => None,
                },
                _ => None,
            })
            .unwrap();
        assert_eq!(media, Some((0..bytes.len() as u64, "application/pdf".into())));
        assert_eq!(files.work().bytes(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_no_pdf_says_so() {
        let (dir, files) = file("broken", b"%PDF-1.7\nnothing here\n");
        let mut host = Host::<Session>::open(files, "pdf", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        let note = host
            .view(|a| matches!(&a.blocks[..], [p] if matches!(p.block, Block::Note { .. })))
            .unwrap();
        assert!(note);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
