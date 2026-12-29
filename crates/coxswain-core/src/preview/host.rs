//! What an app holds for one open preview: the session, the arena its views are written into,
//! the last view's state, and when the user last did something. The host stops a session that
//! idles ([`Preview::idles`]: plugins, not trusted code) after [`IDLE`] with no user input and
//! reopens it, at its state, on the next input; a session stopped by a cap stays stopped until
//! the user presses Open again.
//!
//! Time comes in as an argument (`now`), so the apps pass `Instant::now()` and tests pass
//! instants of their own: no test waits.

use std::time::{Duration, Instant};

use super::find::{self, Find};
use super::{Arena, Error, Event, Files, Kind, Next, Offer, Preview, Source, Want};

/// How long a session lives with no user input (a key, a click, a scroll; ticks do not count).
pub const IDLE: Duration = Duration::from_secs(5 * 60);

/// Why a session is stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// No user input for [`IDLE`]: the next input reopens it without a word.
    Idle,
    /// It passed a cap, with the message saying which: the preview says why, with Open again.
    Capped(String),
}

/// One open preview, for any [`Preview`]; the apps use `Host<Session>`.
pub struct Host<P: Preview> {
    files: Files,
    kind: String,
    offer: Offer,
    session: Option<P>,
    stop: Option<Stop>,
    chosen: Kind,
    arena: Arena<'static>,
    state: Vec<u8>,
    used: Instant,
    generation: u32,
    /// A proposal or a file pick waits for the user: the session must not idle away under it.
    waiting: bool,
    /// A proposed change waits for Save or Discard: until `decided`, the session's events are
    /// refused, so what the user is shown is what is saved (no second proposal under it).
    proposing: bool,
    /// `/` in the text blocks of a session without a search of its own.
    find: Find,
}

impl<P: Preview> Host<P> {
    /// Opens a session on file 0 of `files`, read as `kind`, for `offer`'s app.
    pub fn open(files: Files, kind: &str, offer: Offer, now: Instant) -> Result<Self, Error> {
        Self::open_at(files, kind, offer, None, now)
    }

    /// [`Host::open`] at `state`: a place in the file the app names (a Find hit's game), or one
    /// a session gave in [`Next::Open`].
    pub fn open_at(files: Files, kind: &str, offer: Offer, state: Option<&[u8]>, now: Instant) -> Result<Self, Error> {
        let (session, chosen) = P::open(files.clone(), kind, &offer, state)?;
        Ok(Host {
            files,
            kind: kind.to_string(),
            offer,
            session: Some(session),
            stop: None,
            chosen,
            arena: Arena::default(),
            state: Vec::new(),
            used: now,
            generation: 0,
            waiting: false,
            proposing: false,
            find: Find::default(),
        })
    }

    /// A host for a session opened already (`--plugin test`, a plugin's package not installed;
    /// tests), as `open` would have made it.
    pub fn with(files: Files, kind: &str, offer: Offer, session: P, chosen: Kind, now: Instant) -> Self {
        Host {
            files,
            kind: kind.to_string(),
            offer,
            session: Some(session),
            stop: None,
            chosen,
            arena: Arena::default(),
            state: Vec::new(),
            used: now,
            generation: 0,
            waiting: false,
            proposing: false,
            find: Find::default(),
        }
    }

    /// The kind of view the session chose.
    pub fn view_kind(&self) -> Kind {
        self.chosen
    }

    /// What the file was read as (the reader's kind, `viewers::detect_any` for built-ins).
    pub fn file_kind(&self) -> &str {
        &self.kind
    }

    /// The files handed to the session, the picked ones included.
    pub fn files(&self) -> &Files {
        &self.files
    }

    /// The session, while it runs.
    pub fn session(&self) -> Option<&P> {
        self.session.as_ref()
    }

    /// Coxswain's own preview, not a plugin's; false while stopped.
    pub fn built_in(&self) -> bool {
        self.session().is_some_and(P::built_in)
    }

    /// The session itself, when an app draws it with a renderer of its own (the terminal app's
    /// viewer and the text preview); none while stopped.
    pub fn into_session(self) -> Option<P> {
        self.session
    }

    /// The session, while it runs, for calls outside the trait (a game's position for an
    /// engine). Not user input: it neither reopens the session nor keeps it alive.
    pub fn session_mut(&mut self) -> Option<&mut P> {
        self.session.as_mut()
    }

    /// Why the session is stopped; none while it runs.
    pub fn stopped(&self) -> Option<&Stop> {
        self.stop.as_ref()
    }

    /// The archive file 0 is read out of, when it wants a password (`Preview::locked`).
    pub fn locked(&self) -> Option<std::path::PathBuf> {
        self.session.as_ref().and_then(P::locked)
    }

    /// How many times the session was opened again. When it changes, every block counts as a
    /// new revision: the app drops what it fetched.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// The last view's state.
    pub fn state(&self) -> &[u8] {
        &self.state
    }

    /// Takes a user event. After an idle stop, a user event first reopens the session at the
    /// last state, then goes to it, and the answer is at least [`Next::View`] (every block has
    /// a new revision); a tick on a stopped session is [`Next::Same`].
    pub fn event(&mut self, event: Event<'_>, now: Instant) -> Result<Next, Error> {
        if self.proposing {
            return if event.is_input() { Err(Error::Failed(crate::t!("propose.waiting"))) } else { Ok(Next::Same) };
        }
        if !event.is_input() && self.session.is_none() {
            return Ok(Next::Same);
        }
        if event.is_input() {
            self.used = now;
        }
        if let Event::Picked(_) = event {
            self.waiting = false;
        }
        let reopened = self.live()?;
        if let Event::Query(Some(block), text) = event
            && self.session.as_ref().is_some_and(P::searched_by_host)
            && (self.view(|a| find::text_lines(a, block)).flatten().is_some() || self.find.page_lines(block).is_some())
        {
            return Ok(if self.find.set(block, text) || reopened { Next::View } else { Next::Same });
        }
        let r = self
            .session
            .as_mut()
            .map_or(Err(Error::Stopped), |s| s.event(event));
        self.answer(r, reopened)
    }

    /// The file the user picked after [`Next::PickFile`] (none when cancelled): it becomes the
    /// next file number, and the session gets [`Event::Picked`].
    pub fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error> {
        let n = source.map(|s| self.files.add(s));
        self.event(Event::Picked(n), now)
    }

    /// Writes the session's view into the arena and hands it to `draw`; none while stopped.
    /// Allocates nothing once the arena has grown to the view's size.
    pub fn view<R>(&mut self, draw: impl FnOnce(&Arena<'_>) -> R) -> Option<R> {
        let session = self.session.as_ref()?;
        let mut out = std::mem::take(&mut self.arena).recycle();
        session.view(&mut out);
        self.find.revise(&mut out);
        #[cfg(test)]
        children_come_later(&out);
        let r = draw(&out);
        // The view's state becomes the host's; the old buffer goes back into the arena. A state
        // over the limit is not kept: a reopen then starts afresh.
        std::mem::swap(&mut self.state, &mut out.state);
        if self.state.len() > super::MAX_STATE {
            self.state.clear();
        }
        self.arena = out.recycle();
        Some(r)
    }

    /// Fetches part of a large block for the user (a scroll) and hands the chunk to `draw`. It
    /// is user input: after an idle stop it reopens the session and fails with
    /// [`Error::Stale`], since every block now has a new revision; the app takes the view again
    /// and fetches anew.
    pub fn fetch<R>(
        &mut self,
        block: u32,
        revision: u32,
        want: Want,
        now: Instant,
        draw: impl FnOnce(&Arena<'_>) -> R,
    ) -> Result<R, Error> {
        self.used = now;
        if self.live()? {
            return Err(Error::Stale);
        }
        self.chunk(block, revision, want, draw)
    }

    /// Fetches with no user action (a redraw, a count grown on a tick): it neither keeps the
    /// session alive nor wakes it, and fails with [`Error::Stopped`] while it is stopped.
    pub fn refetch<R>(
        &mut self,
        block: u32,
        revision: u32,
        want: Want,
        draw: impl FnOnce(&Arena<'_>) -> R,
    ) -> Result<R, Error> {
        self.chunk(block, revision, want, draw)
    }

    fn chunk<R>(
        &mut self,
        block: u32,
        revision: u32,
        want: Want,
        draw: impl FnOnce(&Arena<'_>) -> R,
    ) -> Result<R, Error> {
        let revision = self.find.session_revision(block, revision);
        // The view is made only for the hits of a block searched here: a fetch makes no other work.
        let count = match want {
            Want::Hits(_) if self.find.searches(block) => self.view(|a| find::text_lines(a, block)).flatten().or_else(|| self.find.page_lines(block)),
            _ => None,
        };
        if let (Some(count), Some(session)) = (count, self.session.as_mut())
            && let Some(hits) = self.find.hits(session, &self.files, block, revision, &want, count)
        {
            let hits = self.capped(hits)?;
            let mut out = std::mem::take(&mut self.arena).recycle();
            out.got = super::Got::Hits;
            out.hits = hits;
            let r = draw(&out);
            self.arena = out.recycle();
            return Ok(r);
        }
        let first = match want {
            Want::Lines(ref r) => r.start,
            _ => 0,
        };
        let page = matches!(want, Want::Page(_));
        let r = self
            .session
            .as_mut()
            .map_or(Err(Error::Stopped), |s| s.fetch(block, revision, want));
        self.capped(r)?;
        let Some(session) = self.session.as_ref() else {
            return Err(Error::Stopped);
        };
        let mut out = std::mem::take(&mut self.arena).recycle();
        session.chunk(&mut out);
        if page && session.searched_by_host() {
            self.find.page(block, &out);
            self.find.revise(&mut out);
        }
        self.find.mark(block, first, &mut out);
        let r = draw(&out);
        self.arena = out.recycle();
        Ok(r)
    }

    /// Whether a proposed change waits for Save or Discard.
    pub fn proposing(&self) -> bool {
        self.proposing
    }

    /// Appends the new bytes of the last proposal from `offset` to `out`; only while it waits.
    pub fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        if !self.proposing {
            return Err(Error::NothingProposed);
        }
        let r = self
            .session
            .as_mut()
            .map_or(Err(Error::Stopped), |s| s.proposed(offset, out));
        self.capped(r)
    }

    /// Tells the session what the user decided about its proposal.
    pub fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error> {
        self.used = now;
        self.waiting = false;
        if !std::mem::take(&mut self.proposing) {
            return Err(Error::NothingProposed);
        }
        let reopened = self.live()?;
        let r = self
            .session
            .as_mut()
            .map_or(Err(Error::Stopped), |s| s.decided(saved));
        // Never another proposal (or a file pick) in answer: a session re-proposing at once
        // would hold the user in front of its proposals.
        let r = match r {
            Ok(Next::Propose(_) | Next::PickFile(_)) => Ok(Next::View),
            r => r,
        };
        self.answer(r, reopened)
    }

    /// Stops a session that idles when the user has done nothing for [`IDLE`] and nothing waits
    /// for the user; true when it stopped it. The apps call it from a timer.
    pub fn idle(&mut self, now: Instant) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        if !session.idles() || self.waiting || now.saturating_duration_since(self.used) < IDLE {
            return false;
        }
        self.session = None;
        self.stop = Some(Stop::Idle);
        true
    }

    /// Open again: a new session at the last state, after a cap or an idle stop (also the way
    /// to wake one without an event). The app takes the view again.
    pub fn open_again(&mut self, now: Instant) -> Result<(), Error> {
        self.used = now;
        if self.session.is_none() {
            let r = self.reopen();
            self.capped(r)?;
        }
        Ok(())
    }

    /// Makes sure the session runs: reopens it after an idle stop (true when it did), fails
    /// after a cap.
    fn live(&mut self) -> Result<bool, Error> {
        match self.stop {
            None => Ok(false),
            Some(Stop::Capped(_)) => Err(Error::Stopped),
            Some(Stop::Idle) => {
                let r = self.reopen();
                self.capped(r).map(|()| true)
            }
        }
    }

    fn reopen(&mut self) -> Result<(), Error> {
        let state = (!self.state.is_empty()).then_some(self.state.as_slice());
        let (session, chosen) = P::open(self.files.clone(), &self.kind, &self.offer, state)?;
        self.session = Some(session);
        self.chosen = chosen;
        self.stop = None;
        self.generation += 1;
        Ok(())
    }

    /// An answer to the user: a reopened session always gives a view, and a proposal or a pick
    /// waits for the user.
    fn answer(&mut self, r: Result<Next, Error>, reopened: bool) -> Result<Next, Error> {
        let r = match self.capped(r) {
            Ok(Next::Same) if reopened => Ok(Next::View),
            // A new kind of view only when the app offered it; the apps then draw a view.
            Ok(Next::Switch(k)) if self.offer.kinds.contains(&k) => {
                self.chosen = k;
                Ok(Next::View)
            }
            Ok(Next::Switch(_)) => Err(Error::Failed("a kind of view the app did not offer".into())),
            r => r,
        };
        if let Ok(Next::Propose(_) | Next::PickFile(_)) = r {
            self.waiting = true;
        }
        if let Ok(Next::Propose(_)) = r {
            self.proposing = true;
        }
        r
    }

    /// A session that passed a cap is dropped, and stays stopped.
    fn capped<T>(&mut self, r: Result<T, Error>) -> Result<T, Error> {
        if let Err(Error::Capped(why)) = &r {
            self.session = None;
            self.stop = Some(Stop::Capped(why.clone()));
            // Nothing waits on a session that is gone: a reopened one starts afresh.
            (self.waiting, self.proposing) = (false, false);
        }
        r
    }
}

/// `/` in every text block of the view, as both apps do it: a word of the block asked for gives
/// lines, marked where it is. Returns the blocks' ids.
#[cfg(test)]
pub(crate) fn searched<P: Preview>(h: &mut Host<P>) -> Vec<u32> {
    use super::{Block, Marks, Role, Target};
    let now = Instant::now();
    let texts = |h: &mut Host<P>| h.view(|a| a.blocks.iter().filter(|p| matches!(p.block, Block::Text { .. })).map(|p| (p.id, p.revision)).collect::<Vec<_>>()).unwrap();
    let rev = |h: &mut Host<P>, id| texts(h).into_iter().find(|t| t.0 == id).unwrap().1;
    let ids: Vec<u32> = texts(h).into_iter().map(|t| t.0).collect();
    for &id in &ids {
        let lines = |h: &mut Host<P>, want: std::ops::Range<u64>| {
            let r = rev(h, id);
            h.fetch(id, r, Want::Lines(want), now, |a| {
                let text: Vec<String> = a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect()).collect();
                let found: String = a.spans.iter().filter(|s| s.role == Role::Hit).map(|s| a.str(&s.text)).collect();
                (text, found, a.marks.clone())
            })
        };
        // A book's text is read at its first fetch, which is stale then.
        let (text, ..) = lines(h, 0..200).or_else(|_| lines(h, 0..200)).unwrap();
        if text.is_empty() {
            continue;
        }
        let word = text.iter().flat_map(|l| l.split(|c: char| !c.is_alphanumeric())).filter(|w| !w.is_empty()).max_by_key(|w| w.len()).unwrap_or_else(|| panic!("no word in block {id}: {text:?}")).to_string();
        h.event(Event::Query(Some(id), &word.to_uppercase()), now).unwrap();
        let r = rev(h, id);
        let hits = h.fetch(id, r, Want::Hits(0..100), now, |a| a.hits.clone()).unwrap_or_else(|e| panic!("block {id} does not search: {e:?}"));
        assert!(!hits.is_empty(), "block {id}: no hit for {word}");
        let (_, found, marks) = lines(h, hits[0]..hits[0] + 1).unwrap();
        let marked = marks.iter().any(|(t, m)| *t == Target::Row(hits[0]) && m.0 & Marks::HIT.0 != 0);
        assert!(marked || found.to_lowercase().contains(&word.to_lowercase()), "block {id}: {word} is not marked");
    }
    ids
}

/// The apps draw a container's children only from later blocks: every session's tests hold its
/// views to it.
#[cfg(test)]
fn children_come_later(a: &Arena<'_>) {
    for (i, b) in a.blocks.iter().enumerate() {
        if let super::Block::Tabs { children, .. } | super::Block::Split { children, .. } = &b.block {
            let kids = a.children.get(children.start as usize..children.end as usize).unwrap_or_default();
            assert!(kids.iter().all(|&c| c as usize > i), "block {i}'s children {kids:?} come before it: {:?}", a.blocks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Block, Count, Step};
    use super::*;

    /// A session on a list of steps: its state is the current step.
    struct Steps {
        at: u64,
        opened_with: Option<Vec<u8>>,
        /// Answers every decision with another proposal.
        again: bool,
    }

    impl Preview for Steps {
        fn idles(&self) -> bool {
            true
        }
        fn open(
            _: Files,
            _: &str,
            offer: &Offer,
            state: Option<&[u8]>,
        ) -> Result<(Self, Kind), Error> {
            let at = state.map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()));
            Ok((
                Steps {
                    at,
                    opened_with: state.map(<[u8]>::to_vec),
                    again: false,
                },
                offer.choose(&[Kind::Blocks]).unwrap(),
            ))
        }
        fn open_text(_: Files, _: &str) -> Result<Self, Error> {
            Ok(Steps {
                at: 0,
                opened_with: None,
                again: false,
            })
        }
        fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
            match event {
                Event::Step(_, Step::By(n)) => self.at = self.at.saturating_add_signed(n),
                Event::Press("cap", _) => return Err(Error::Capped("fuel".into())),
                Event::Press("save", _) => {
                    return Ok(Next::Propose(super::super::Proposal {
                        summary: "a line".into(),
                        change: super::super::Change::Append(1),
                    }));
                }
                Event::Press("compare", _) => return Ok(Next::PickFile("older".into())),
                Event::Press("again", _) => {
                    self.again = true;
                    return Ok(Next::Propose(super::super::Proposal { summary: "a line".into(), change: super::super::Change::Append(1) }));
                }
                Event::Press("web", _) => return Ok(Next::Switch(Kind::Web)),
                Event::Press("blocks", _) => return Ok(Next::Switch(Kind::Blocks)),
                _ => return Ok(Next::Same),
            }
            Ok(Next::View)
        }
        fn view<'s>(&'s self, out: &mut Arena<'s>) {
            out.block(
                1,
                0,
                Block::Timeline {
                    steps: Count::Exact(100),
                    current: self.at,
                },
            );
            out.state.extend_from_slice(&self.at.to_le_bytes());
        }
        fn fetch(&mut self, _: u32, revision: u32, _: Want) -> Result<(), Error> {
            if revision != 0 {
                return Err(Error::Stale);
            }
            Ok(())
        }
        fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
            out.line([]);
        }
        fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
            Ok(None)
        }
        fn decided(&mut self, _: bool) -> Result<Next, Error> {
            if self.again {
                return Ok(Next::Propose(super::super::Proposal { summary: "again".into(), change: super::super::Change::Append(1) }));
            }
            Ok(Next::Same)
        }
    }

    #[test]
    fn a_decision_is_never_answered_with_another_proposal() {
        let t0 = Instant::now();
        let mut h = host(t0);
        assert!(matches!(h.event(Event::Press("again", None), t0).unwrap(), Next::Propose(_)));
        assert_eq!(h.decided(false, t0).unwrap(), Next::View);
        assert!(!h.proposing());
        assert!(h.event(Event::Step(1, Step::By(1)), t0).is_ok(), "the user is not held");
    }

    fn host(t0: Instant) -> Host<Steps> {
        Host::open(
            Files::default(),
            "steps",
            Offer::terminal("en-GB", 80, 24),
            t0,
        )
        .unwrap()
    }

    fn current(h: &mut Host<Steps>) -> Option<u64> {
        h.view(|a| match a.blocks[0].block {
            Block::Timeline { current, .. } => current,
            _ => unreachable!(),
        })
    }

    #[test]
    fn a_message_heard_while_the_user_is_not_in_the_frame_is_no_input() {
        let t0 = Instant::now();
        let mut h = host(t0);
        h.event(Event::Heard("x"), t0 + IDLE - Duration::from_secs(1)).unwrap();
        assert!(h.idle(t0 + IDLE), "heard messages kept it alive");
    }

    #[test]
    fn idle_stops_after_five_minutes_without_input_and_ticks_are_no_input() {
        let t0 = Instant::now();
        let mut h = host(t0);
        assert!(!h.idle(t0 + IDLE - Duration::from_secs(1)));
        assert_eq!(
            h.event(Event::Tick, t0 + IDLE - Duration::from_secs(1))
                .unwrap(),
            Next::Same
        );
        assert!(h.idle(t0 + IDLE), "ticks kept it alive");
        assert_eq!(h.stopped(), Some(&Stop::Idle));
        assert!(h.view(|_| ()).is_none());
        // A tick on a stopped session wakes nothing.
        assert_eq!(h.event(Event::Tick, t0 + IDLE * 2).unwrap(), Next::Same);
        // Nor does a message heard from a frame the user is not in (#1426).
        assert_eq!(h.event(Event::Heard("x"), t0 + IDLE * 2).unwrap(), Next::Same);
        assert!(h.session().is_none());

        let mut h = host(t0);
        h.event(
            Event::Step(1, Step::By(1)),
            t0 + IDLE - Duration::from_secs(1),
        )
        .unwrap();
        assert!(!h.idle(t0 + IDLE), "input keeps it alive");
    }

    #[test]
    fn the_next_input_reopens_at_the_last_state() {
        let t0 = Instant::now();
        let mut h = host(t0);
        h.event(Event::Step(1, Step::By(5)), t0).unwrap();
        assert_eq!(current(&mut h), Some(5));
        assert_eq!(h.state(), 5u64.to_le_bytes());
        assert!(h.idle(t0 + IDLE));
        assert_eq!(h.generation(), 0);

        assert_eq!(
            h.event(Event::Step(1, Step::By(2)), t0 + IDLE * 2).unwrap(),
            Next::View
        );
        assert_eq!(h.stopped(), None);
        assert_eq!(h.generation(), 1);
        assert_eq!(
            h.session().unwrap().opened_with.as_deref(),
            Some(&5u64.to_le_bytes()[..])
        );
        assert_eq!(
            current(&mut h),
            Some(7),
            "the event went to the reopened session"
        );
    }

    #[test]
    fn a_fetch_after_an_idle_stop_reopens_and_asks_for_the_view_again() {
        let t0 = Instant::now();
        let mut h = host(t0);
        current(&mut h);
        assert_eq!(
            h.fetch(1, 0, Want::Lines(0..1), t0, |a| a.lines.len())
                .unwrap(),
            1
        );
        assert!(h.idle(t0 + IDLE));
        let r = h.fetch(1, 0, Want::Lines(0..1), t0 + IDLE, |a| a.lines.len());
        assert!(matches!(r, Err(Error::Stale)), "{r:?}");
        assert_eq!(h.generation(), 1);
        assert_eq!(
            h.fetch(1, 0, Want::Lines(0..1), t0 + IDLE, |a| a.lines.len())
                .unwrap(),
            1
        );
        // The fetch was input: it kept the session alive.
        assert!(!h.idle(t0 + IDLE * 2 - Duration::from_secs(1)));
    }

    #[test]
    fn a_cap_stops_it_until_open_again() {
        let t0 = Instant::now();
        let mut h = host(t0);
        h.event(Event::Step(1, Step::By(3)), t0).unwrap();
        current(&mut h);
        assert!(matches!(
            h.event(Event::Press("cap", None), t0),
            Err(Error::Capped(_))
        ));
        assert_eq!(h.stopped(), Some(&Stop::Capped("fuel".into())));
        assert!(matches!(
            h.event(Event::Step(1, Step::By(1)), t0),
            Err(Error::Stopped)
        ));
        assert!(matches!(
            h.fetch(1, 0, Want::Lines(0..1), t0, |_| ()),
            Err(Error::Stopped)
        ));
        assert!(!h.idle(t0 + IDLE * 3), "nothing runs to stop");
        assert_eq!(h.stopped(), Some(&Stop::Capped("fuel".into())));

        h.open_again(t0).unwrap();
        assert_eq!(h.stopped(), None);
        assert_eq!(current(&mut h), Some(3), "back where the user was");
    }

    /// Trusted code: idles never, so a long first pass finishes.
    struct Trusted;

    impl Preview for Trusted {
        fn open(_: Files, _: &str, _: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
            Ok((Trusted, Kind::Blocks))
        }
        fn open_text(_: Files, _: &str) -> Result<Self, Error> {
            Ok(Trusted)
        }
        fn event(&mut self, _: Event<'_>) -> Result<Next, Error> {
            Ok(Next::Same)
        }
        fn view<'s>(&'s self, _: &mut Arena<'s>) {}
        fn fetch(&mut self, _: u32, _: u32, _: Want) -> Result<(), Error> {
            Ok(())
        }
        fn chunk<'s>(&'s self, _: &mut Arena<'s>) {}
        fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
            Ok(None)
        }
    }

    #[test]
    fn trusted_sessions_never_idle() {
        let t0 = Instant::now();
        let mut h: Host<Trusted> =
            Host::open(Files::default(), "t", Offer::terminal("en-GB", 80, 24), t0).unwrap();
        assert!(!h.idle(t0 + IDLE * 100));
        assert!(h.session().is_some());
    }

    #[test]
    fn a_reopened_session_answers_with_a_view() {
        let t0 = Instant::now();
        let mut h = host(t0);
        assert!(h.idle(t0 + IDLE));
        // The session itself would answer Same; the app must still take the new view.
        assert_eq!(h.event(Event::Follow("x"), t0 + IDLE).unwrap(), Next::View);
        assert_eq!(h.event(Event::Follow("x"), t0 + IDLE).unwrap(), Next::Same);
    }

    #[test]
    fn a_proposal_or_a_pick_waits_for_the_user() {
        let t0 = Instant::now();
        let mut h = host(t0);
        assert!(matches!(
            h.event(Event::Press("save", None), t0).unwrap(),
            Next::Propose(_)
        ));
        assert!(!h.idle(t0 + IDLE * 2), "the user is reading the difference");
        // Nothing else reaches the session meanwhile: no second proposal under the first.
        assert!(matches!(h.event(Event::Press("save", None), t0), Err(Error::Failed(_))));
        assert_eq!(h.event(Event::Tick, t0).unwrap(), Next::Same);
        h.decided(false, t0 + IDLE * 2).unwrap();
        assert!(matches!(h.decided(true, t0), Err(Error::NothingProposed)), "decided once");
        assert!(matches!(h.proposed(0, &mut vec![]), Err(Error::NothingProposed)));
        assert!(h.idle(t0 + IDLE * 3));

        let mut h = host(t0);
        h.event(Event::Press("compare", None), t0).unwrap();
        assert!(!h.idle(t0 + IDLE * 2), "the file dialog is open");
        let n = h
            .picked(Some(super::super::Source::Path("older.json".into())), t0)
            .unwrap();
        assert_eq!(n, Next::Same);
        assert_eq!(h.files().len(), 1);
        assert_eq!(
            h.files().source(0),
            Some(super::super::Source::Path("older.json".into()))
        );
        assert!(h.idle(t0 + IDLE));
    }

    #[test]
    fn a_refetch_neither_keeps_alive_nor_wakes() {
        let t0 = Instant::now();
        let mut h = host(t0);
        h.refetch(1, 0, Want::Lines(0..1), |_| ()).unwrap();
        assert!(h.idle(t0 + IDLE), "a refetch is no input");
        assert!(matches!(
            h.refetch(1, 0, Want::Lines(0..1), |_| ()),
            Err(Error::Stopped)
        ));
        assert_eq!(h.stopped(), Some(&Stop::Idle));
    }

    /// A session switches to the other kind of view only when the app offered it.
    #[test]
    fn a_switch_takes_an_offered_kind_only() {
        let t0 = Instant::now();
        let mut d = Host::<Steps>::open(Files::default(), "steps", Offer::desktop("en-GB", 800, 600), t0).unwrap();
        assert_eq!(d.view_kind(), Kind::Blocks);
        assert_eq!(d.event(Event::Press("web", None), t0).unwrap(), Next::View);
        assert_eq!(d.view_kind(), Kind::Web);
        assert_eq!(d.event(Event::Press("blocks", None), t0).unwrap(), Next::View);
        assert_eq!(d.view_kind(), Kind::Blocks);
        // The terminal app draws no web view: refused, the view kept.
        let mut t = host(t0);
        assert!(matches!(t.event(Event::Press("web", None), t0), Err(Error::Failed(_))));
        assert_eq!(t.view_kind(), Kind::Blocks);
        assert_eq!(current(&mut t), Some(0));
    }
}
