//! What follows a session's answers, the same in both apps (#1827): a file it asks for, a change
//! it proposes, fetched and kept aside until Save or Discard, and what is said of each. The app
//! brings the session ([`Asked`]: its [`Host`], or one on a thread of its own) and does what the
//! [`Answer`] names.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

use super::{Error, Event, Files, Host, Next, Preview, Proposal, Source, Step, Target, propose};
use crate::t;
use crate::undo::Record;

/// An [`Event`] with its texts owned: to go to another thread, or come from the page as JSON.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnedEvent {
    Pick(u32, Target),
    Press(String, Option<String>),
    Choose(String, u32),
    Answer(Option<u32>),
    Step(u32, Step),
    Sort(u32, u32, bool),
    Query(Option<u32>, String),
    Follow(String),
    /// By [`Controller::pick`] alone: no page names a file by its number.
    #[serde(skip)]
    Picked(Option<u32>),
    Point(u32, Target),
    Tick,
    Message(String),
    Heard(String),
    Unplayable(u32),
}

impl From<Event<'_>> for OwnedEvent {
    fn from(e: Event<'_>) -> OwnedEvent {
        match e {
            Event::Pick(b, t) => OwnedEvent::Pick(b, t),
            Event::Point(b, t) => OwnedEvent::Point(b, t),
            Event::Press(id, line) => OwnedEvent::Press(id.into(), line.map(Into::into)),
            Event::Choose(id, o) => OwnedEvent::Choose(id.into(), o),
            Event::Answer(a) => OwnedEvent::Answer(a),
            Event::Step(b, s) => OwnedEvent::Step(b, s),
            Event::Sort(b, c, d) => OwnedEvent::Sort(b, c, d),
            Event::Query(b, q) => OwnedEvent::Query(b, q.into()),
            Event::Follow(l) => OwnedEvent::Follow(l.into()),
            Event::Picked(n) => OwnedEvent::Picked(n),
            Event::Tick => OwnedEvent::Tick,
            Event::Message(m) => OwnedEvent::Message(m.into()),
            Event::Heard(m) => OwnedEvent::Heard(m.into()),
            Event::Unplayable(b) => OwnedEvent::Unplayable(b),
        }
    }
}

impl OwnedEvent {
    pub fn event(&self) -> Event<'_> {
        match self {
            OwnedEvent::Pick(b, t) => Event::Pick(*b, *t),
            OwnedEvent::Point(b, t) => Event::Point(*b, *t),
            OwnedEvent::Press(id, line) => Event::Press(id, line.as_deref()),
            OwnedEvent::Choose(id, o) => Event::Choose(id, *o),
            OwnedEvent::Answer(a) => Event::Answer(*a),
            OwnedEvent::Step(b, s) => Event::Step(*b, *s),
            OwnedEvent::Sort(b, c, d) => Event::Sort(*b, *c, *d),
            OwnedEvent::Query(b, q) => Event::Query(*b, q),
            OwnedEvent::Follow(l) => Event::Follow(l),
            OwnedEvent::Picked(n) => Event::Picked(*n),
            OwnedEvent::Tick => Event::Tick,
            OwnedEvent::Message(m) => Event::Message(m),
            OwnedEvent::Heard(m) => Event::Heard(m),
            OwnedEvent::Unplayable(b) => Event::Unplayable(*b),
        }
    }
}

/// The session, as the [`Controller`] answers it.
pub trait Asked {
    /// The file the user picked when the session asked for one.
    fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error>;
    /// What the user decided about a proposed change.
    fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error>;
    /// The new bytes of the last proposal from `offset`.
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error>;
    /// A proposal's bytes fetched and kept aside with file 0's around them ([`propose::stage`]):
    /// given at once, or none and it comes later ([`Controller::staged`]) while the app draws.
    fn stage(&mut self, seen: &propose::Seen, p: &Proposal) -> Option<Result<propose::Staged, String>> {
        Some(propose::stage(seen, p, &Default::default(), |at, out| self.proposed(at, out)))
    }
    /// The user left the staging: it ends, and what it kept aside goes.
    fn stage_stop(&mut self) {}
    fn files(&self) -> Files;
    /// How many answers to `picked` and `decided` are still to come, and then go to
    /// [`Controller::late`]: a call that left one owed said nothing itself.
    fn owed(&self) -> usize {
        0
    }
}

impl<P: Preview> Asked for Host<P> {
    fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error> {
        Host::picked(self, source, now)
    }
    fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error> {
        Host::decided(self, saved, now)
    }
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        Host::proposed(self, offset, out)
    }
    fn files(&self) -> Files {
        Host::files(self).clone()
    }
}

/// What the app does now.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Same,
    /// Take the view again.
    View,
    /// The session stopped (a cap, or left alone): the app says so, or shows nothing new.
    Stopped,
    /// A message to the sealed web view.
    Reply(String),
    /// Another file's preview, at a place in it.
    Open(PathBuf, Vec<u8>),
    /// A file or folder that is there, to show in a panel.
    Show(PathBuf),
    /// Ask for a file, the line starting as `start`; the answer goes to [`Controller::pick`].
    PickFile { prompt: String, start: String },
    /// A change is being fetched: [`Controller::staged`] when it has come.
    Staging,
    /// A change is kept aside: [`Controller::proposal`], shown until Save or Discard.
    Proposed,
    /// Say why it failed.
    Failed(String),
}

/// An [`Answer`], and a line to say with it (a change saved, discarded or refused).
#[derive(Debug, PartialEq, Eq)]
pub struct Told {
    pub answer: Answer,
    pub said: Option<String>,
}

/// What the session was told last, for when it then fails: at once, or in an answer that comes
/// late.
#[derive(Debug)]
enum After {
    /// This file, as the line had it.
    Picked(String),
    /// No file: the question was left.
    Left,
    /// What became of its change, as said.
    Decided(String),
}

/// One preview's questions and proposals, beside its session.
#[derive(Debug)]
pub struct Controller {
    /// A plugin's session: the user is asked before it gets any file.
    plugin: bool,
    /// File 0 as the session read it: what a proposed change is checked against at Save.
    seen: Option<propose::Seen>,
    /// The file under the other panel's cursor: what a file asked for starts as.
    other: Option<PathBuf>,
    /// The session asked for a file: only then is one handed in.
    picking: bool,
    /// What it asked for the last one with.
    prompt: String,
    /// What each answer still owed ([`Asked::owed`]) is about, in order; none: nothing to say of it.
    after: VecDeque<Option<After>>,
    staging: bool,
    /// A change kept aside, by its number. Dropped with it: what was kept aside goes.
    kept: Option<propose::Staged>,
    nonce: u64,
}

impl Controller {
    pub fn new(files: &Files, plugin: bool) -> Controller {
        Controller { plugin, seen: propose::Seen::of(files), other: None, picking: false, prompt: String::new(), after: VecDeque::new(), staging: false, kept: None, nonce: 0 }
    }

    /// The entry under the other panel's cursor, if any.
    pub fn other(&mut self, path: Option<PathBuf>) {
        self.other = path;
    }

    /// What the app does after the session's answer to an event.
    pub fn answered<S: Asked + ?Sized>(&mut self, s: &mut S, r: Result<Next, Error>, now: Instant) -> Told {
        self.answer(s, r, now)
    }

    /// What the app does after an answer that came late. `told`: it answers `picked` or `decided`,
    /// not an event, a tick or a fetch sent before or since.
    pub fn late<S: Asked + ?Sized>(&mut self, s: &mut S, told: bool, r: Result<Next, Error>, now: Instant) -> Told {
        let after = if told { self.after.pop_front().flatten() } else { None };
        self.follow(s, after, r, now)
    }

    /// What `picked` or `decided` just returned: the session's answer to `after`, or nothing yet.
    fn heard<S: Asked + ?Sized>(&mut self, s: &mut S, after: Option<After>, r: Result<Next, Error>, now: Instant) -> Told {
        if s.owed() > self.after.len() {
            self.after.push_back(after);
            return Told { answer: Answer::Same, said: None };
        }
        self.follow(s, after, r, now)
    }

    /// The session's answer to `after`: a file it cannot use leaves the line there for another,
    /// and why it fails is said beside what became of its change.
    fn follow<S: Asked + ?Sized>(&mut self, s: &mut S, after: Option<After>, r: Result<Next, Error>, now: Instant) -> Told {
        let lasts = |e: &Error| !matches!(e, Error::Stale | Error::Capped(_) | Error::Stopped);
        match (after, r) {
            // Never asked again at once, which would hold the user there.
            (Some(After::Left), Ok(Next::PickFile(_))) => Told { answer: Answer::View, said: None },
            // The preview stopped meanwhile: it says so itself.
            (Some(After::Decided(_)), Err(Error::NothingProposed)) => Told { answer: Answer::Stopped, said: None },
            (Some(After::Picked(start)), Err(e)) if lasts(&e) => {
                self.picking = true;
                Told { answer: Answer::PickFile { prompt: self.prompt.clone(), start }, said: Some(e.to_string()) }
            }
            (Some(After::Decided(said)), Err(e)) if lasts(&e) => Told { answer: Answer::Same, said: Some(format!("{said} · {e}")) },
            (_, r) => self.answer(s, r, now),
        }
    }

    fn answer<S: Asked + ?Sized>(&mut self, s: &mut S, r: Result<Next, Error>, now: Instant) -> Told {
        let answer = match r {
            // The host has taken a switch of kind already ([`Host::view_kind`]). A stale revision:
            // the view again.
            Ok(Next::View | Next::Switch(_)) | Err(Error::Stale) => Answer::View,
            Ok(Next::Same) => Answer::Same,
            Ok(Next::Reply(text)) => Answer::Reply(text),
            Ok(Next::Open(path, state)) => Answer::Open(path, state),
            Ok(Next::Show(path)) => if path.exists() { Answer::Show(path) } else { Answer::Same },
            Ok(Next::PickFile(prompt)) => {
                self.prompt.clone_from(&prompt);
                let start = self.other.clone().filter(|o| o.is_file() && !matches!(s.files().source(0), Some(Source::Path(p)) if p == *o));
                // Coxswain's own preview takes that file at once (a BOM's or provenance's compare):
                // a plugin is never handed one unasked, and none is downloaded unasked.
                let line = start.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                if let Some(path) = start.filter(|p| !self.plugin && !crate::cloud::unasked(p)) {
                    let r = s.picked(Some(Source::Path(path)), now);
                    return self.heard(s, Some(After::Picked(line)), r, now);
                }
                self.picking = true;
                Answer::PickFile { prompt, start: line }
            }
            Ok(Next::Propose(p)) => {
                self.kept = None;
                let staged = match &self.seen {
                    Some(seen) => s.stage(seen, &p),
                    None => Some(Err(t!("propose.gone"))),
                };
                match staged {
                    Some(r) => return self.staged(s, r, now),
                    None => {
                        self.staging = true;
                        Answer::Staging
                    }
                }
            }
            Err(Error::Capped(_) | Error::Stopped) => Answer::Stopped,
            Err(e) => Answer::Failed(e.to_string()),
        };
        Told { answer, said: None }
    }

    /// Whether the session waits for a file.
    pub fn picking(&self) -> bool {
        self.picking
    }

    /// The file the user picked, as typed ([`Files::typed`]); none when the question was left. An
    /// error is said and the question stays: no such file, or one only in the cloud, which is not
    /// downloaded unasked.
    pub fn pick<S: Asked + ?Sized>(&mut self, s: &mut S, typed: Option<&str>, now: Instant) -> Result<Told, String> {
        if !self.picking {
            return Err("no file was asked for".into());
        }
        let source = match typed {
            None => None,
            Some(typed) => {
                let path = s.files().typed(typed).ok_or_else(|| t!("preview.no_file", "path" => typed))?;
                if crate::cloud::unasked(&path) {
                    return Err(format!("{}: {}", path.display(), t!("cloud.online_only")));
                }
                Some(Source::Path(path))
            }
        };
        self.picking = false;
        let r = s.picked(source, now);
        Ok(self.heard(s, Some(typed.map_or(After::Left, |t| After::Picked(t.into()))), r, now))
    }

    /// Whether a change is being fetched.
    pub fn staging(&self) -> bool {
        self.staging
    }

    /// The change fetched, or why it was refused (the file cannot be changed here, no room): then
    /// the session hears it was not saved.
    pub fn staged<S: Asked + ?Sized>(&mut self, s: &mut S, r: Result<propose::Staged, String>, now: Instant) -> Told {
        self.staging = false;
        match r {
            Ok(kept) => {
                self.nonce += 1;
                self.kept = Some(kept);
                Told { answer: Answer::Proposed, said: None }
            }
            Err(why) => self.decided(s, false, why, now),
        }
    }

    /// The user left while the change was fetched: what was kept aside goes, and the session
    /// hears no.
    pub fn stage_left<S: Asked + ?Sized>(&mut self, s: &mut S, now: Instant) -> Told {
        self.staging = false;
        s.stage_stop();
        let r = s.decided(false, now);
        self.heard(s, None, r, now)
    }

    /// The change waiting for Save or Discard.
    pub fn proposal(&self) -> Option<&propose::Staged> {
        self.kept.as_ref()
    }

    /// Its number: Save names the change the user was shown, and never saves another in its place.
    pub fn nonce(&self) -> u64 {
        self.nonce
    }

    /// The change, to be saved ([`propose::Staged::save_to`], on a thread that may wait), then
    /// [`saved`](Self::saved).
    pub fn take(&mut self) -> Option<propose::Staged> {
        self.kept.take()
    }

    /// Discard: what was kept aside goes, and the session hears it.
    pub fn discard<S: Asked + ?Sized>(&mut self, s: &mut S, now: Instant) -> Told {
        self.kept = None;
        self.decided(s, false, t!("propose.discarded"), now)
    }

    /// The save has ended: the session told, and the record for Undo; none when nothing was saved.
    pub fn saved<S: Asked + ?Sized>(&mut self, s: &mut S, r: Result<propose::Saved, String>, now: Instant) -> (Told, Option<Record>) {
        let (said, record) = match r {
            Ok(done) => {
                // The session's own change is what it reads from now on.
                if done.seen.is_some() {
                    self.seen = done.seen;
                }
                (done.said, Some(done.record))
            }
            Err(why) => (why, None),
        };
        (self.decided(s, record.is_some(), said, now), record)
    }

    /// The session hears what became of its change; `said` stays, with why it then failed.
    fn decided<S: Asked + ?Sized>(&mut self, s: &mut S, saved: bool, said: String, now: Instant) -> Told {
        let r = s.decided(saved, now);
        let mut told = self.heard(s, Some(After::Decided(said.clone())), r, now);
        told.said.get_or_insert(said);
        told
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::Change;
    use serde_json::json;
    use std::path::Path;

    /// A session that notes what it hears and answers from a list.
    struct Script {
        files: Files,
        heard: Vec<String>,
        next: Vec<Result<Next, Error>>,
        owed: usize,
    }

    impl Script {
        fn new(file: &Path) -> Script {
            Script { files: Files::path(file.to_path_buf()), heard: vec![], next: vec![], owed: 0 }
        }
        fn answer(&mut self) -> Result<Next, Error> {
            if self.next.is_empty() { Ok(Next::View) } else { self.next.remove(0) }
        }
    }

    impl Asked for Script {
        fn picked(&mut self, source: Option<Source>, _: Instant) -> Result<Next, Error> {
            self.heard.push(match source {
                Some(Source::Path(p)) => format!("picked {}", p.file_name().unwrap().to_string_lossy()),
                Some(_) => "picked".into(),
                None => "no file".into(),
            });
            self.answer()
        }
        fn decided(&mut self, saved: bool, _: Instant) -> Result<Next, Error> {
            self.heard.push(format!("saved: {saved}"));
            self.answer()
        }
        fn proposed(&mut self, at: u64, out: &mut Vec<u8>) -> Result<(), Error> {
            out.extend_from_slice(&b"ABC"[(at as usize).min(3)..]);
            Ok(())
        }
        fn files(&self) -> Files {
            self.files.clone()
        }
        fn owed(&self) -> usize {
            self.owed
        }
    }

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("coxswain-control-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("a.txt"), "0123456789").unwrap();
            std::fs::write(d.join("b.txt"), "b").unwrap();
            Dir(d)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ask() -> Result<Next, Error> {
        Ok(Next::PickFile("older".into()))
    }

    #[test]
    fn a_built_in_preview_takes_the_other_panels_file_and_a_plugin_is_asked() {
        let d = Dir::new("pick");
        let (a, b, now) = (d.0.join("a.txt"), d.0.join("b.txt"), Instant::now());
        let mut s = Script::new(&a);
        let mut c = Controller::new(&s.files, false);
        assert!(c.pick(&mut s, Some("b.txt"), now).is_err(), "no file handed in unasked");
        c.other(Some(b.clone()));
        assert_eq!(c.answered(&mut s, ask(), now).answer, Answer::View);
        // The file previewed, a folder or nothing under the other cursor: the user is asked.
        for other in [Some(a.clone()), Some(d.0.clone()), None] {
            c.other(other);
            assert_eq!(c.answered(&mut s, ask(), now).answer, Answer::PickFile { prompt: "older".into(), start: String::new() });
        }
        assert_eq!(s.heard, ["picked b.txt"]);
        assert!(c.pick(&mut s, Some("c.txt"), now).is_err() && c.picking(), "no such file: the question stays");
        s.next.push(Err(Error::Failed("no BOM".into())));
        let again = Told { answer: Answer::PickFile { prompt: "older".into(), start: "b.txt".into() }, said: Some("no BOM".into()) };
        assert_eq!(c.pick(&mut s, Some("b.txt"), now), Ok(again));
        assert!(c.picking(), "another may be typed");
        assert_eq!(c.pick(&mut s, Some("b.txt"), now).unwrap().answer, Answer::View, "beside file 0");
        assert!(!c.picking());
        let mut p = Controller::new(&s.files, true);
        p.other(Some(b.clone()));
        assert_eq!(p.answered(&mut s, ask(), now).answer, Answer::PickFile { prompt: "older".into(), start: b.display().to_string() });
        s.next.push(ask());
        assert_eq!(p.pick(&mut s, None, now).unwrap().answer, Answer::View, "never asked again at once");
        assert_eq!(s.heard, ["picked b.txt", "picked b.txt", "picked b.txt", "no file"]);
    }

    #[test]
    fn a_change_is_kept_aside_then_saved_discarded_or_refused() {
        let d = Dir::new("change");
        propose::keep_in(std::env::temp_dir().join(format!("coxswain-control-kept-{}", std::process::id())));
        let (a, now) = (d.0.join("a.txt"), Instant::now());
        let mut s = Script::new(&a);
        let mut c = Controller::new(&s.files, true);
        let change = || Ok(Next::Propose(Proposal { summary: "Up".into(), change: Change::Splice(0..3, 3) }));
        assert_eq!(c.answered(&mut s, change(), now).answer, Answer::Proposed);
        let kept = c.proposal().unwrap().new.clone();
        assert_eq!((std::fs::read(&kept).unwrap(), std::fs::read(&a).unwrap()), (b"ABC3456789".to_vec(), b"0123456789".to_vec()));
        assert_eq!(c.discard(&mut s, now), Told { answer: Answer::View, said: Some(t!("propose.discarded")) });
        assert!(c.proposal().is_none() && !kept.exists());
        // Saved, twice: the second is checked against what the first wrote.
        for n in 2..4 {
            c.answered(&mut s, change(), now);
            assert_eq!(c.nonce(), n);
            let r = c.take().unwrap().save();
            let (told, record) = c.saved(&mut s, r, now);
            assert!(record.is_some(), "{told:?}");
        }
        assert_eq!(std::fs::read(&a).unwrap(), b"ABC3456789");
        // Changed by another program since: refused, the session hears it, and what it then says
        // stands beside it.
        std::fs::write(&a, "someone else's").unwrap();
        s.next.push(Err(Error::Failed("odd".into())));
        let told = c.answered(&mut s, change(), now);
        assert!(told.answer == Answer::Same && told.said.as_ref().is_some_and(|w| w.ends_with(" · odd")), "{told:?}");
        assert_eq!(s.heard, ["saved: false", "saved: true", "saved: true", "saved: false"]);
    }

    /// The terminal app's session answers late: the file and the change it then fails at are
    /// still the ones told.
    #[test]
    fn a_late_failure_is_about_what_was_told_last() {
        let d = Dir::new("late");
        let now = Instant::now();
        let mut s = Script::new(&d.0.join("a.txt"));
        let mut c = Controller::new(&s.files, false);
        let failed = || Err(Error::Failed("odd".into()));
        // The other panel's file, taken at once, is no use: the line has it.
        c.other(Some(d.0.join("b.txt")));
        s.next.push(failed());
        let told = c.answered(&mut s, ask(), now);
        assert!(matches!(&told.answer, Answer::PickFile { start, .. } if start.ends_with("b.txt")) && told.said.as_deref() == Some("odd"), "{told:?}");
        // A tick sent before it answers first, with a view, and its failure is not the file's.
        s.owed = 1;
        s.next.push(Ok(Next::Same));
        assert_eq!(c.pick(&mut s, Some("b.txt"), now).unwrap().answer, Answer::Same);
        assert_eq!(c.late(&mut s, false, Ok(Next::View), now).answer, Answer::View, "a tick's");
        assert_eq!(c.late(&mut s, false, failed(), now), Told { answer: Answer::Failed("odd".into()), said: None });
        s.owed = 0;
        assert_eq!(c.late(&mut s, true, failed(), now), Told { answer: Answer::PickFile { prompt: "older".into(), start: "b.txt".into() }, said: Some("odd".into()) });
        assert_eq!(c.answered(&mut s, failed(), now).answer, Answer::Failed("odd".into()), "said once");
        s.owed = 1;
        s.next.push(Ok(Next::Same));
        assert_eq!(c.discard(&mut s, now).said, Some(t!("propose.discarded")));
        // Another told before that one is answered: each answer is about its own.
        s.owed = 2;
        s.next.push(Ok(Next::Same));
        assert_eq!(c.stage_left(&mut s, now), Told { answer: Answer::Same, said: None });
        assert_eq!(c.late(&mut s, false, Ok(Next::View), now).answer, Answer::View);
        s.owed = 1;
        assert_eq!(c.late(&mut s, true, failed(), now).said, Some(format!("{} · odd", t!("propose.discarded"))));
        s.owed = 0;
        assert_eq!(c.late(&mut s, true, failed(), now).answer, Answer::Failed("odd".into()));
        // A question left is not put again at once, however late a plugin asks it.
        let mut p = Controller::new(&s.files, true);
        assert!(matches!(p.late(&mut s, false, ask(), now).answer, Answer::PickFile { .. }));
        s.owed = 1;
        s.next.push(Ok(Next::Same));
        assert_eq!(p.pick(&mut s, None, now).unwrap().answer, Answer::Same);
        s.owed = 0;
        assert_eq!(p.late(&mut s, true, ask(), now).answer, Answer::View);
        assert!(!p.picking());
        // Stopped while the change was shown: nothing odd is said.
        s.next.push(Err(Error::NothingProposed));
        assert_eq!(c.discard(&mut s, now), Told { answer: Answer::Stopped, said: Some(t!("propose.discarded")) });
    }

    #[test]
    fn answers_that_name_a_place() {
        let d = Dir::new("show");
        let (a, now) = (d.0.join("a.txt"), Instant::now());
        let mut s = Script::new(&a);
        let mut c = Controller::new(&s.files, false);
        assert_eq!(c.answered(&mut s, Ok(Next::Show(a.clone())), now).answer, Answer::Show(a));
        assert_eq!(c.answered(&mut s, Ok(Next::Show(d.0.join("gone"))), now).answer, Answer::Same);
        assert_eq!(c.answered(&mut s, Err(Error::Stale), now).answer, Answer::View);
        assert_eq!(c.answered(&mut s, Err(Error::Stopped), now).answer, Answer::Stopped);
    }

    #[test]
    fn events_as_the_page_sends_them() {
        let ev = |v| serde_json::from_value::<OwnedEvent>(v);
        assert_eq!(ev(json!({ "pick": [3, { "node": "18446744073709551615" }] })).unwrap(), OwnedEvent::Pick(3, Target::Node(u64::MAX)));
        assert_eq!(ev(json!({ "pick": [3, { "span": [7, 2] }] })).unwrap(), OwnedEvent::Pick(3, Target::Span(7, 2)));
        assert_eq!(ev(json!({ "step": [2, { "by": -3 }] })).unwrap(), OwnedEvent::Step(2, Step::By(-3)));
        assert_eq!(ev(json!("tick")).unwrap(), OwnedEvent::Tick);
        assert!(ev(json!({ "picked": 1 })).is_err(), "no page names a file by its number");
        for e in [Event::Press("go", Some("x")), Event::Query(None, "q"), Event::Picked(Some(2)), Event::Heard("m")] {
            assert_eq!(OwnedEvent::from(e).event(), e);
        }
    }
}
