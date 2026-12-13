//! What an app holds for one open preview: the session, the arena its views are written into,
//! the last view's state, and when the user last did something. The host stops a session after
//! [`IDLE`] with no user input and reopens it, at its state, on the next input; a session
//! stopped by a cap stays stopped until the user presses Open again.
//!
//! Time comes in as an argument (`now`), so the apps pass `Instant::now()` and tests pass
//! instants of their own: no test waits.

use std::time::{Duration, Instant};

use super::{Arena, Error, Event, Files, Kind, Next, Offer, Preview, Want};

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
}

impl<P: Preview> Host<P> {
    /// Opens a session on file 0 of `files`, read as `kind`, for `offer`'s app.
    pub fn open(files: Files, kind: &str, offer: Offer, now: Instant) -> Result<Self, Error> {
        let (session, chosen) = P::open(files.clone(), kind, &offer, None)?;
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
        })
    }

    /// The kind of view the session chose.
    pub fn kind(&self) -> Kind {
        self.chosen
    }

    /// The session, while it runs.
    pub fn session(&self) -> Option<&P> {
        self.session.as_ref()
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
    /// last state, then goes to it; a tick on a stopped session is [`Next::Same`].
    pub fn event(&mut self, event: Event<'_>, now: Instant) -> Result<Next, Error> {
        if !event.is_input() && self.session.is_none() {
            return Ok(Next::Same);
        }
        if event.is_input() {
            self.used = now;
        }
        self.live()?;
        let r = self
            .session
            .as_mut()
            .map_or(Err(Error::Stopped), |s| s.event(event));
        self.capped(r)
    }

    /// Writes the session's view into the arena and hands it to `draw`; none while stopped.
    /// Allocates nothing once the arena has grown to the view's size.
    pub fn view<R>(&mut self, draw: impl FnOnce(&Arena<'_>) -> R) -> Option<R> {
        let session = self.session.as_ref()?;
        let mut out = std::mem::take(&mut self.arena).recycle();
        session.view(&mut out);
        debug_assert!(
            out.state.len() <= super::MAX_STATE,
            "a view's state is at most 64 KiB"
        );
        // The view's state becomes the host's; the old buffer goes back into the arena.
        std::mem::swap(&mut self.state, &mut out.state);
        let r = draw(&out);
        self.arena = out.recycle();
        Some(r)
    }

    /// Fetches part of a large block and hands the chunk to `draw`. A scroll is user input: after
    /// an idle stop it reopens the session and fails with [`Error::Stale`], since every block
    /// now has a new revision; the app takes the view again and fetches anew.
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
        let r = draw(&out);
        self.arena = out.recycle();
        Ok(r)
    }

    /// Appends the new bytes of the last proposal from `offset` to `out`.
    pub fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        let r = self
            .session
            .as_mut()
            .map_or(Err(Error::Stopped), |s| s.proposed(offset, out));
        self.capped(r)
    }

    /// Tells the session what the user decided about its proposal.
    pub fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error> {
        self.used = now;
        self.live()?;
        let r = self
            .session
            .as_mut()
            .map_or(Err(Error::Stopped), |s| s.decided(saved));
        self.capped(r)
    }

    /// Stops the session when the user has done nothing for [`IDLE`]; true when it stopped it.
    /// The apps call it from a timer.
    pub fn idle(&mut self, now: Instant) -> bool {
        if self.session.is_none() || now.saturating_duration_since(self.used) < IDLE {
            return false;
        }
        self.session = None;
        self.stop = Some(Stop::Idle);
        true
    }

    /// Open again, after a cap stopped the session: a new session at the last state.
    pub fn open_again(&mut self, now: Instant) -> Result<(), Error> {
        self.used = now;
        if self.session.is_none() {
            self.reopen()?;
        }
        Ok(())
    }

    /// Makes sure the session runs: reopens it after an idle stop (true when it did), fails
    /// after a cap.
    fn live(&mut self) -> Result<bool, Error> {
        match self.stop {
            None => Ok(false),
            Some(Stop::Capped(_)) => Err(Error::Stopped),
            Some(Stop::Idle) => self.reopen().map(|()| true),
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

    /// A session that passed a cap is dropped, and stays stopped.
    fn capped<T>(&mut self, r: Result<T, Error>) -> Result<T, Error> {
        if let Err(Error::Capped(why)) = &r {
            self.session = None;
            self.stop = Some(Stop::Capped(why.clone()));
        }
        r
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
    }

    impl Preview for Steps {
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
                },
                offer.choose(&[Kind::Blocks]).unwrap(),
            ))
        }
        fn open_text(_: Files, _: &str) -> Result<Self, Error> {
            Ok(Steps {
                at: 0,
                opened_with: None,
            })
        }
        fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
            match event {
                Event::Step(_, Step::By(n)) => self.at = self.at.saturating_add_signed(n),
                Event::Press("cap", _) => return Err(Error::Capped("fuel".into())),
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
}
