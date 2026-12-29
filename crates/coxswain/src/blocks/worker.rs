//! A session's calls off the UI thread (#1398): the driver runs on a thread of its own. A call
//! answered within [`WAIT`] is answered at once, as if made here, so a quick preview draws as
//! before. A slower one leaves the view as it is, marked busy, and the keys are answered
//! meanwhile: an event's answer comes in through [`Driver::late`], a fetch's on a later draw.
//! While a call is out, no fetch is sent (the draw asks again) and ticks are dropped; events
//! queue in order. The thread also stops a session left alone, so that sweep never holds the UI.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use coxswain_core::preview::{Error, Event, Files, Next, Proposal, Source, Step, Stop, Target, Want, propose};
use coxswain_core::t;

use super::{Chunk, Driver, View};

/// How long the UI waits for an answer before it goes on without it: about a frame.
const WAIT: Duration = Duration::from_millis(40);
/// How often a thread with nothing to do looks whether its session has idled out.
const SWEEP: Duration = Duration::from_secs(5);
/// The most chunks kept for the draw that asks again: a picture's tiles twice.
const KEPT: usize = 2 * super::MOST_TILES as usize;
/// The most bytes they hold together: a session's tiles cannot fill the app's memory, however
/// many revisions a busy view goes through.
const KEPT_BYTES: usize = 64 * 1024 * 1024;
/// The most calls out at once: keys beyond them, while the session is this far behind, are
/// dropped rather than replayed for minutes.
const MOST_OUT: usize = 8;

/// An event with its texts owned, to go to the thread.
enum Owned {
    Pick(u32, Target),
    Press(String, Option<String>),
    Choose(String, u32),
    Answer(Option<u32>),
    Step(u32, Step),
    Sort(u32, u32, bool),
    Query(Option<u32>, String),
    Follow(String),
    Picked(Option<u32>),
    Point(u32, Target),
    Tick,
    Message(String),
    Heard(String),
    Unplayable(u32),
}

impl Owned {
    fn of(e: Event<'_>) -> Owned {
        match e {
            Event::Pick(b, t) => Owned::Pick(b, t),
            Event::Point(b, t) => Owned::Point(b, t),
            Event::Press(id, line) => Owned::Press(id.into(), line.map(Into::into)),
            Event::Choose(id, o) => Owned::Choose(id.into(), o),
            Event::Answer(a) => Owned::Answer(a),
            Event::Step(b, s) => Owned::Step(b, s),
            Event::Sort(b, c, d) => Owned::Sort(b, c, d),
            Event::Query(b, q) => Owned::Query(b, q.into()),
            Event::Follow(l) => Owned::Follow(l.into()),
            Event::Picked(n) => Owned::Picked(n),
            Event::Tick => Owned::Tick,
            Event::Message(m) => Owned::Message(m.into()),
            Event::Heard(m) => Owned::Heard(m.into()),
            Event::Unplayable(b) => Owned::Unplayable(b),
        }
    }

    fn event(&self) -> Event<'_> {
        match self {
            Owned::Pick(b, t) => Event::Pick(*b, *t),
            Owned::Point(b, t) => Event::Point(*b, *t),
            Owned::Press(id, line) => Event::Press(id, line.as_deref()),
            Owned::Choose(id, o) => Event::Choose(id, *o),
            Owned::Answer(a) => Event::Answer(*a),
            Owned::Step(b, s) => Event::Step(*b, *s),
            Owned::Sort(b, c, d) => Event::Sort(*b, *c, *d),
            Owned::Query(b, q) => Event::Query(*b, q),
            Owned::Follow(l) => Event::Follow(l),
            Owned::Picked(n) => Event::Picked(*n),
            Owned::Tick => Event::Tick,
            Owned::Message(m) => Event::Message(m),
            Owned::Heard(m) => Event::Heard(m),
            Owned::Unplayable(b) => Event::Unplayable(*b),
        }
    }
}

enum Call {
    Event(Owned, Instant),
    Picked(Option<Source>, Instant),
    Decided(bool, Instant),
    /// The proposal waiting, fetched and kept aside until the flag is set.
    Stage(propose::Seen, Proposal, Arc<AtomicBool>),
    OpenAgain(Instant),
    /// A fetch: the user's (with when), or a redraw's.
    Fetch(u32, u32, Want, Option<Instant>),
}

// Answers go through a channel one at a time: their size does not matter.
#[allow(clippy::large_enum_variant)]
enum Answer {
    Next(Result<Next, Error>),
    Opened(Result<(), Error>),
    Chunk(u32, u32, Want, Result<Chunk, Error>),
    Staged(Result<propose::Staged, String>),
    /// The thread stopped a session left alone: no call's answer.
    Swept,
}

struct Reply {
    answer: Answer,
    /// The view taken after an answer that changed it.
    view: Option<View>,
    files: Files,
    stopped: Option<Stop>,
    generation: u32,
    /// The archive file 0 is read out of, when it wants a password.
    locked: Option<std::path::PathBuf>,
}

/// The driver on its thread, as the viewer sees it: a [`Driver`] whose answers may come late.
pub struct Worker {
    calls: Sender<Call>,
    replies: Receiver<Reply>,
    /// Calls sent and not answered yet.
    out: usize,
    files: Files,
    stopped: Option<Stop>,
    generation: u32,
    locked: Option<std::path::PathBuf>,
    /// The newest view, until the viewer takes it.
    fresh: Option<View>,
    /// Answers to events whose caller went on without them.
    late: VecDeque<Result<Next, Error>>,
    /// Chunks that came late, and tiles, for the draw that asks for them again.
    chunks: VecDeque<(u32, u32, Want, Chunk)>,
    /// The first view has been taken: later ones are not waited for.
    shown: bool,
    /// The thread is gone.
    dead: bool,
    /// A proposal is being staged and wanted: set, the flag ends it.
    staging: Option<Arc<AtomicBool>>,
    /// The proposal staged, for `stage_late`.
    staged: Option<Result<propose::Staged, String>>,
}

impl Worker {
    pub fn new(mut driver: Box<dyn Driver + Send>) -> Worker {
        let files = driver.files();
        let generation = driver.generation();
        let (calls, rx) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        std::thread::spawn(move || run(&mut *driver, &rx, &tx));
        // The first view is the thread's first answer.
        Worker { calls, replies, out: 1, files, stopped: None, generation, locked: None, fresh: None, late: VecDeque::new(), chunks: VecDeque::new(), shown: false, dead: false, staging: None, staged: None }
    }

    /// Sends a call; when nothing else is out, waits up to [`WAIT`] for its answer.
    fn call(&mut self, c: Call) -> Option<Answer> {
        // A file picked or a change decided is never refused: the viewer has acted on it already,
        // and there is one at a time, so it cannot pile up (#1559).
        if self.out >= MOST_OUT && !matches!(c, Call::Picked(..) | Call::Decided(..)) {
            return None;
        }
        let alone = self.out == 0;
        if self.calls.send(c).is_err() {
            self.gone();
            return None;
        }
        self.out += 1;
        if alone { self.settle(true) } else { None }
    }

    /// Takes answers until none is out or [`WAIT`] has passed: the last one is the caller's
    /// when `mine`, the others are kept for later.
    fn settle(&mut self, mine: bool) -> Option<Answer> {
        let end = Instant::now() + WAIT;
        while self.out > 0 {
            let r = match self.replies.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(r) => r,
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => {
                    self.gone();
                    return None;
                }
            };
            if let Some(a) = self.take(r) {
                if mine && self.out == 0 {
                    return Some(a);
                }
                self.keep(a);
            }
        }
        None
    }

    /// Whatever has come, kept for later.
    fn drain(&mut self) {
        loop {
            match self.replies.try_recv() {
                Ok(r) => {
                    if let Some(a) = self.take(r) {
                        self.keep(a);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => return self.gone(),
            }
        }
    }

    /// A reply's state taken over; its answer, unless it is the sweep's.
    fn take(&mut self, r: Reply) -> Option<Answer> {
        // A session opened again has every block at a new revision: what was kept goes. Within
        // a generation, chunks are kept by their revision, so a ticking view keeps its tiles.
        if r.generation != self.generation {
            self.chunks.clear();
        }
        self.files = r.files;
        self.stopped = r.stopped;
        self.locked = r.locked;
        self.generation = r.generation;
        if let Some(v) = &r.view {
            // What the view no longer shows at its revision is kept no more.
            self.chunks.retain(|(b, rev, _, _)| v.shown().any(|p| p.id == *b && p.revision == *rev));
        }
        if r.view.is_some() {
            self.fresh = r.view;
        }
        if let Answer::Swept = r.answer {
            return None;
        }
        self.out = self.out.saturating_sub(1);
        Some(r.answer)
    }

    fn keep(&mut self, a: Answer) {
        match a {
            Answer::Next(r) => self.late.push_back(r),
            Answer::Opened(r) => self.late.push_back(r.map(|()| Next::View)),
            Answer::Chunk(block, revision, want, Ok(c)) => self.cache(block, revision, want, c),
            Answer::Chunk(.., Err(e)) => self.late.push_back(Err(e)),
            // A proposal staged, unless Esc left it: then its copies go here.
            Answer::Staged(r) => {
                if self.staging.take().is_some() {
                    self.staged = Some(r);
                }
            }
            Answer::Swept => {}
        }
    }

    fn cache(&mut self, block: u32, revision: u32, want: Want, c: Chunk) {
        push_capped(&mut self.chunks, (block, revision, want, c));
    }

    /// The thread is gone (a preview that panicked): the session counts as stopped by a cap.
    fn gone(&mut self) {
        self.out = 0;
        if self.staging.take().is_some() {
            self.staged = Some(Err(Error::Stopped.to_string()));
        }
        self.dead = true;
        if !matches!(self.stopped, Some(Stop::Capped(_))) {
            let name = match self.files.source(0) {
                Some(Source::Path(p)) => p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                _ => String::new(),
            };
            self.stopped = Some(Stop::Capped(t!("error.job_stopped", "what" => name)));
        }
    }

    fn next(&mut self, c: Call) -> Result<Next, Error> {
        // A key not sent is said, never lost without a word (#1559): Esc too, pressed again later.
        if self.out >= MOST_OUT && !self.dead && matches!(c, Call::Event(..)) {
            return Err(Error::Failed(t!("preview.too_far_behind")));
        }
        match self.call(c) {
            Some(Answer::Next(r)) => r,
            Some(a) => {
                self.keep(a);
                Ok(Next::Same)
            }
            None => Ok(Next::Same),
        }
    }

    fn chunk(&mut self, block: u32, revision: u32, want: Want, now: Option<Instant>) -> Result<Chunk, Error> {
        self.drain();
        if let Some(i) = self.chunks.iter().position(|(b, r, w, _)| (*b, *r, w) == (block, revision, &want)) {
            // A picture is put together from all its tiles in one draw, asked again until every
            // one has come: tiles stay; the rest the viewer keeps itself.
            return Ok(match want {
                Want::Tile(..) => Chunk { tile: self.chunks[i].3.tile.clone(), ..Chunk::default() },
                _ => self.chunks.remove(i).map(|c| c.3).unwrap_or_default(),
            });
        }
        // Not yet: the draw asks again once what is out has come.
        if self.out > 0 {
            return Err(Error::Stopped);
        }
        match self.call(Call::Fetch(block, revision, want, now)) {
            // A tile that came in time is kept too: the next draw asks for every tile again.
            Some(Answer::Chunk(b, r, w @ Want::Tile(..), Ok(c))) => {
                let tile = Chunk { tile: c.tile.clone(), ..Chunk::default() };
                self.cache(b, r, w, c);
                Ok(tile)
            }
            Some(Answer::Chunk(.., r)) => r,
            Some(a) => {
                self.keep(a);
                Err(Error::Stopped)
            }
            None => Err(Error::Stopped),
        }
    }
}

impl Driver for Worker {
    fn view(&mut self) -> Option<View> {
        // Only the first view is waited for; a later one comes with its answer.
        if !self.shown && self.fresh.is_none() && self.out > 0 {
            self.settle(false);
        }
        self.shown |= self.fresh.is_some();
        self.fresh.take()
    }
    fn event(&mut self, e: Event<'_>, now: Instant) -> Result<Next, Error> {
        // A tick while the session is still at work would only queue up behind it.
        if e == Event::Tick && self.out > 0 {
            return Ok(Next::Same);
        }
        // A search the thread is still at gives way to a new one.
        if matches!(e, Event::Query(..)) {
            self.files.interrupt();
        }
        self.next(Call::Event(Owned::of(e), now))
    }
    fn fetch(&mut self, block: u32, revision: u32, want: Want, now: Instant) -> Result<Chunk, Error> {
        self.chunk(block, revision, want, Some(now))
    }
    fn refetch(&mut self, block: u32, revision: u32, want: Want) -> Result<Chunk, Error> {
        self.chunk(block, revision, want, None)
    }
    fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error> {
        self.next(Call::Picked(source, now))
    }
    fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error> {
        self.next(Call::Decided(saved, now))
    }
    /// Never asked for here: the thread fetches them itself ([`stage`](Driver::stage)).
    fn proposed(&mut self, _: u64, _: &mut Vec<u8>) -> Result<(), Error> {
        Err(Error::Stopped)
    }
    /// Made on the thread, file 0's bytes copied there too: the app keeps drawing, and it comes to
    /// `stage_late`. A small change is there within the wait, as any answer.
    fn stage(&mut self, seen: &propose::Seen, p: &Proposal) -> Option<Result<propose::Staged, String>> {
        let stop = Arc::new(AtomicBool::new(false));
        self.staging = Some(stop.clone());
        if self.calls.send(Call::Stage(seen.clone(), p.clone(), stop)).is_err() {
            self.gone();
            return self.staged.take();
        }
        self.out += 1;
        self.settle(false);
        self.staged.take()
    }
    fn stage_late(&mut self) -> Option<Result<propose::Staged, String>> {
        self.drain();
        self.staged.take()
    }
    /// Esc: the thread ends it at its next read or chunk, and removes what it kept aside.
    fn stage_stop(&mut self) {
        if let Some(stop) = self.staging.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.staged = None;
    }
    fn files(&self) -> Files {
        self.files.clone()
    }
    /// The thread sweeps; here only what has come is taken in.
    fn idle(&mut self, _: Instant) -> bool {
        self.drain();
        false
    }
    fn stopped(&self) -> Option<Stop> {
        self.stopped.clone()
    }
    fn open_again(&mut self, now: Instant) -> Result<(), Error> {
        if self.out >= MOST_OUT && !self.dead {
            return Err(Error::Failed(t!("preview.too_far_behind")));
        }
        match self.call(Call::OpenAgain(now)) {
            Some(Answer::Opened(r)) => r,
            Some(a) => {
                self.keep(a);
                Ok(())
            }
            None if self.dead => Err(Error::Failed(match &self.stopped {
                Some(Stop::Capped(why)) => why.clone(),
                _ => String::new(),
            })),
            None => Ok(()),
        }
    }
    fn generation(&self) -> u32 {
        self.generation
    }
    fn locked(&self) -> Option<std::path::PathBuf> {
        self.locked.clone()
    }
    fn late(&mut self) -> Option<Result<Next, Error>> {
        self.drain();
        self.late.pop_front()
    }
    fn waiting(&self) -> bool {
        self.out > 0 || !self.late.is_empty()
    }
}

/// The preview closed while a proposal is staged: the thread ends it at its next read or chunk and
/// removes its copies, and nothing waits for that. Copies of an app that quits before then go at
/// the next start (`propose::sweep`).
impl Drop for Worker {
    fn drop(&mut self) {
        self.stage_stop();
        self.files.interrupt();
    }
}

/// The thread: each call in turn, the view taken again after one that changed it, and the
/// session stopped when left alone.
fn run(d: &mut (dyn Driver + Send), calls: &Receiver<Call>, replies: &Sender<Reply>) {
    let reply = |d: &mut (dyn Driver + Send), answer: Answer, changed: bool| Reply { view: if changed { d.view() } else { None }, files: d.files(), stopped: d.stopped(), generation: d.generation(), locked: d.locked(), answer };
    if replies.send(reply(d, Answer::Next(Ok(Next::View)), true)).is_err() {
        return;
    }
    loop {
        let answer = match calls.recv_timeout(SWEEP) {
            Ok(Call::Event(e, now)) => Answer::Next(d.event(e.event(), now)),
            Ok(Call::Picked(s, now)) => Answer::Next(d.picked(s, now)),
            Ok(Call::Decided(saved, now)) => Answer::Next(d.decided(saved, now)),
            Ok(Call::Stage(seen, p, stop)) => {
                let r = propose::stage(&seen, &p, &stop, |at, out| d.proposed(at, out));
                // Left just as it was done: its copies go here, before the answer.
                Answer::Staged(if stop.load(Ordering::Relaxed) { Err(Error::Stopped.to_string()) } else { r })
            }
            Ok(Call::OpenAgain(now)) => Answer::Opened(d.open_again(now)),
            Ok(Call::Fetch(b, r, w, Some(now))) => Answer::Chunk(b, r, w.clone(), d.fetch(b, r, w, now)),
            Ok(Call::Fetch(b, r, w, None)) => Answer::Chunk(b, r, w.clone(), d.refetch(b, r, w)),
            Err(RecvTimeoutError::Timeout) => Answer::Swept,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let changed = matches!(answer, Answer::Next(Ok(Next::View) | Err(Error::Stale)) | Answer::Opened(Ok(())) | Answer::Chunk(.., Err(Error::Stale)));
        let swept = d.idle(Instant::now());
        if matches!(answer, Answer::Swept) && !swept {
            continue;
        }
        if replies.send(reply(d, answer, changed)).is_err() {
            return;
        }
    }
}

/// What a block of a page holds, in bytes.
fn block(b: &super::B) -> usize {
    use super::B;
    let strings = |v: &[String]| size_of_val(v) + v.iter().map(String::len).sum::<usize>();
    let some = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    match b {
        B::Note { lines } => all(lines),
        B::Fields { pairs } => pairs.iter().map(|p| size_of_val(p) + p.0.len() + p.1.len()).sum(),
        B::Text { language, header, .. } => language.len() + some(header),
        B::Table { columns, query, .. } => strings(columns) + some(query),
        B::Tree { columns, .. } => strings(columns),
        B::Picture { alt, regions, .. } => alt.len() + regions.iter().map(|r| size_of_val(r) + r.tip.len()).sum::<usize>(),
        B::Grid { cells, column_labels, row_labels, arrows, .. } => {
            cells.iter().map(|c| size_of_val(c) + c.0.len()).sum::<usize>() + strings(column_labels) + strings(row_labels) + size_of_val(&arrows[..])
        }
        B::Buttons { buttons } => buttons.iter().map(|b| size_of_val(b) + b.id.len() + b.label.len() + b.prompt.len() + b.value.len() + b.tip.len()).sum(),
        B::Choice { choice, label, options, .. } => choice.len() + label.len() + strings(options),
        B::Media { mime, alt, .. } => mime.len() + alt.len(),
        B::Tabs { labels, children, .. } => strings(labels) + size_of_val(&children[..]),
        B::Split { children, shares, .. } => size_of_val(&children[..]) + shares.len(),
        B::Web { entry } => entry.len(),
        B::Bytes { .. } | B::Pager { .. } | B::Timeline { .. } => 0,
    }
}

fn line(l: &super::Styled) -> usize {
    size_of::<super::Styled>() + size_of_val(&l[..]) + l.iter().map(|r| r.text.len() + r.link.as_ref().map_or(0, String::len)).sum::<usize>()
}

fn all(lines: &[super::Styled]) -> usize {
    lines.iter().map(line).sum()
}

/// What a kept chunk holds, in bytes: its texts and the records around them (#1510), not its
/// tiles alone. A tile is shared, and counted where it is kept.
fn size(c: &Chunk) -> usize {
    let Chunk { lines, rows, nodes, tile, page, hits, marks, numbers } = c;
    let strings = |v: &[String]| size_of_val(v) + v.iter().map(String::len).sum::<usize>();
    let page = page.as_ref().map_or(0, |v| {
        size_of_val(&v.blocks[..])
            + v.shown().map(|p| block(&p.block)).sum::<usize>()
            + size_of_val(&v.opens[..])
            + v.title.len()
            + v.status.len()
            + v.ask.as_ref().map_or(0, |a| a.question.len() + strings(&a.options))
    });
    tile.len()
        + all(lines)
        + rows.iter().map(|r| size_of::<Vec<super::Styled>>() + all(r)).sum::<usize>()
        + nodes.iter().map(|n| size_of_val(n) + line(&n.label) + strings(&n.cells)).sum::<usize>()
        + page
        + size_of_val(&hits[..])
        + size_of_val(&marks[..])
        + size_of_val(&numbers[..])
}

/// `k` kept, the oldest dropped first while there are more than `KEPT` or they hold more than
/// `KEPT_BYTES` (the newest is kept, whatever its size).
fn push_capped(chunks: &mut VecDeque<(u32, u32, Want, Chunk)>, k: (u32, u32, Want, Chunk)) {
    let mut bytes: usize = chunks.iter().map(|k| size(&k.3)).sum::<usize>() + size(&k.3);
    while !chunks.is_empty() && (chunks.len() >= KEPT || bytes > KEPT_BYTES) {
        if let Some(old) = chunks.pop_front() {
            bytes -= size(&old.3);
        }
    }
    chunks.push_back(k);
}

#[cfg(test)]
#[test]
fn tiles_kept_for_redraws_never_pass_their_bytes() {
    let mut chunks = VecDeque::new();
    let tile = std::sync::Arc::<[u8]>::from(vec![0u8; 20 << 20]);
    for i in 0..50 {
        push_capped(&mut chunks, (1, i, Want::Tile(0, i, 0), Chunk { tile: tile.clone(), ..Chunk::default() }));
    }
    let bytes: usize = chunks.iter().map(|k| size(&k.3)).sum();
    assert!(bytes <= KEPT_BYTES && chunks.len() == 3, "{} chunks, {bytes} bytes", chunks.len());
}

/// #1510: lines count by their text, not as 64 bytes each.
#[cfg(test)]
#[test]
fn texts_kept_for_redraws_never_pass_their_bytes() {
    let mut chunks = VecDeque::new();
    let run = |n: usize| super::Run { text: "x".repeat(n), ..super::Run::default() };
    for i in 0..10u64 {
        push_capped(&mut chunks, (1, 0, Want::Lines(i..i + 1), Chunk { lines: vec![vec![run(20 << 20)]], ..Chunk::default() }));
    }
    assert_eq!(chunks.len(), 3, "three of 20 MiB in 64");
    for i in 0..10 {
        let fields = super::B::Fields { pairs: vec![("k".into(), "v".repeat(20 << 20), Default::default())] };
        let page = View { blocks: vec![Some(super::Placed { id: 1, revision: 0, block: fields })], ..View::default() };
        push_capped(&mut chunks, (1, 0, Want::Page(i), Chunk { page: Some(page), ..Chunk::default() }));
    }
    assert_eq!(chunks.len(), 3, "a page's fields too");
}
