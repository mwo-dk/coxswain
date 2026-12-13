//! macOS: what the app answers when the system asks it to quit (`applicationShouldTerminate:`,
//! glued in `mac_menu`). Quit in the Dock menu, AppleScript `quit`, an installer, and logging
//! out, shutting down or restarting all send `terminate:`. The windows are closed as by their
//! close button, so the page saves the session and asks about unsaved text; the system is told
//! to wait (Later) until that is done: Yes when the last window is gone, No when the question is
//! cancelled, Yes when the page says nothing for a while (a hung web view). A logout with
//! nothing unsaved therefore goes on at once; only Cancel calls it off.
//!
//! Without AppKit, so its tests run on every system.

/// The answer to `applicationShouldTerminate:`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Answer {
    /// `NSTerminateNow`: no window, nothing to ask.
    Now,
    /// `NSTerminateLater`; with `Some(round)` the windows are to be closed now and a timeout
    /// started for that round; with `None` a quit is under way already.
    Later(Option<u64>),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
enum State {
    /// No quit of the system's under way.
    #[default]
    Idle,
    /// The windows are closing; the page has not asked anything (yet).
    Closing,
    /// The page asks about unsaved text, which may take as long as the user needs: no timeout.
    Asking,
}

/// One per app. `Option<bool>` results are the reply still due to AppKit
/// (`replyToApplicationShouldTerminate:`): `Some(yes)` sends it, `None` sends nothing.
#[derive(Debug, Default)]
pub struct Gate {
    state: State,
    /// Counts system quits, so the timeout of an earlier one does not answer a later one.
    round: u64,
}

impl Gate {
    pub const fn new() -> Self {
        Self { state: State::Idle, round: 0 }
    }

    /// `terminate:` came, with this many windows open.
    pub fn should_terminate(&mut self, windows: usize) -> Answer {
        if windows == 0 {
            return Answer::Now;
        }
        if self.state != State::Idle {
            return Answer::Later(None);
        }
        self.state = State::Closing;
        self.round += 1;
        Answer::Later(Some(self.round))
    }

    /// The page shows its question: the timeout no longer applies.
    pub fn asking(&mut self) {
        if self.state == State::Closing {
            self.state = State::Asking;
        }
    }

    /// The question was answered with Cancel: a system quit under way is called off.
    pub fn cancelled(&mut self) -> Option<bool> {
        self.end().then_some(false)
    }

    /// The last window is gone: a system quit under way goes on.
    pub fn last_window_gone(&mut self) -> Option<bool> {
        self.end().then_some(true)
    }

    /// The page said nothing for that round's whole wait: the quit goes on.
    pub fn timed_out(&mut self, round: u64) -> Option<bool> {
        (round == self.round && self.state == State::Closing && self.end()).then_some(true)
    }

    fn end(&mut self) -> bool {
        std::mem::take(&mut self.state) != State::Idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quit(g: &mut Gate) -> u64 {
        match g.should_terminate(1) {
            Answer::Later(Some(r)) => r,
            a => panic!("{a:?}"),
        }
    }

    #[test]
    fn with_no_window_the_app_quits_at_once() {
        assert_eq!(Gate::new().should_terminate(0), Answer::Now);
    }

    /// Dock Quit, AppleScript `quit` or a logout with nothing unsaved: the windows close, the
    /// last one gone says Yes, and nothing more is sent after that (#1111: never cancelled).
    #[test]
    fn nothing_unsaved_goes_on_when_the_window_is_gone() {
        let mut g = Gate::new();
        let r = quit(&mut g);
        assert_eq!(g.last_window_gone(), Some(true));
        assert_eq!(g.timed_out(r), None, "answered once");
        assert_eq!(g.cancelled(), None);
    }

    /// Unsaved text: the question may take minutes; Save or Don't save close the window (Yes),
    /// Cancel calls the logout off (No).
    #[test]
    fn a_question_waits_for_its_answer() {
        let mut g = Gate::new();
        let r = quit(&mut g);
        g.asking();
        assert_eq!(g.timed_out(r), None, "no timeout while asking");
        assert_eq!(g.should_terminate(1), Answer::Later(None), "a second quit waits for the same answer");
        assert_eq!(g.last_window_gone(), Some(true));

        let mut g = Gate::new();
        quit(&mut g);
        g.asking();
        assert_eq!(g.cancelled(), Some(false));
        assert_eq!(g.last_window_gone(), None, "the app stays; a later close is the user's own");
    }

    /// A web view that never answers: the quit goes on after the wait.
    #[test]
    fn a_silent_page_times_out() {
        let mut g = Gate::new();
        let r = quit(&mut g);
        assert_eq!(g.timed_out(r), Some(true));
        assert_eq!(g.last_window_gone(), None);
    }

    /// Cmd+Q (our menu's Quit) and a question cancelled there are no system quit: nothing is
    /// replied, and an earlier round's timeout does not answer a later quit.
    #[test]
    fn only_a_system_quit_is_answered() {
        let mut g = Gate::new();
        g.asking();
        assert_eq!(g.cancelled(), None);
        assert_eq!(g.last_window_gone(), None);
        let first = quit(&mut g);
        g.asking();
        g.cancelled();
        let second = quit(&mut g);
        assert_ne!(first, second);
        assert_eq!(g.timed_out(first), None);
        assert_eq!(g.timed_out(second), Some(true));
    }
}
