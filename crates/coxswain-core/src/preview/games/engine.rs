//! The chess engine and the game review, run for the games session on threads of their own, as
//! the apps ran them before: outside the preview contract (nothing of them is in the `.wit`),
//! inside Coxswain's own session, so both apps get them from one place. Engine (a) turns the
//! analysis on for every position shown; Analyse game (g) reviews the main line. The session is
//! busy while either runs, and its ticks take their answers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use super::Games;
use crate::chess::play::{self, Analysis, Program};
use crate::chess::review::Reviewer;
use crate::config::Config;

/// An analysis on its way, of the position `fen`.
struct Thinking {
    fen: String,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Analysis, String>>,
}

impl Drop for Thinking {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The engine and the review of one session.
pub(super) struct Engines {
    cfg: Config,
    /// The engine (`play::engine_for`), found when first asked for; or why there is none.
    program: Option<Result<Program, String>>,
    /// The analysis is on: each position shown is analysed.
    pub(super) on: bool,
    thinking: Option<Thinking>,
    reviewer: Option<Reviewer>,
}

impl Drop for Engines {
    fn drop(&mut self) {
        if let Some(r) = &self.reviewer {
            r.stop();
        }
    }
}

impl Engines {
    pub(super) fn new(cfg: Config) -> Engines {
        // `[chess] analysis`: the engine on from the start.
        let on = cfg.chess.analysis;
        Engines { cfg, program: None, on, thinking: None, reviewer: None }
    }

    fn program(&mut self) -> Result<Program, String> {
        self.program.get_or_insert_with(|| play::engine_for(&self.cfg)).clone()
    }

    /// Whether an answer is still to come: the session stays busy, so it is ticked.
    pub(super) fn busy(&self) -> bool {
        self.thinking.is_some() || self.reviewing()
    }

    pub(super) fn reviewing(&self) -> bool {
        self.reviewer.as_ref().is_some_and(|r| !r.now().done)
    }

    /// Settings were saved: the engine is found again by the new ones, and what it was asked is
    /// dropped; the analysis turns on or off when `[chess] analysis` changed.
    pub(super) fn set_config(&mut self, cfg: Config) {
        if cfg.chess.analysis != self.cfg.chess.analysis {
            self.on = cfg.chess.analysis;
        }
        self.program = None;
        self.thinking = None;
        self.cfg = cfg;
    }

    /// The game shown is left for another (`another`) or for none: its review stops, as before;
    /// with no game shown the engine stops thinking too.
    pub(super) fn leave(&mut self, another: bool) {
        if let Some(r) = self.reviewer.take() {
            r.stop();
        }
        if !another {
            self.thinking = None;
        }
    }
}

impl Games {
    /// Engine (a): the analysis on or off.
    pub(super) fn engine_toggle(&mut self) {
        self.side.engines.on = !self.side.engines.on;
        if self.side.engines.on {
            self.think();
        } else {
            self.side.engines.thinking = None;
            self.set_analysis(None);
        }
    }

    /// Asks the engine about the position shown, when the analysis is on: an analysis kept
    /// from before at once (the review's while the engine looks deeper).
    pub(super) fn think(&mut self) {
        // Only a chess position has an engine: the others' would say "no position" at each step.
        if !self.side.engines.on || !self.shown.as_ref().is_some_and(|s| s.game.family() == bragd_boards::Family::Chess) {
            return;
        }
        let Some(fen) = self.position().map(|p| p.into_owned()) else { return };
        if self.side.engines.thinking.as_ref().is_some_and(|t| t.fen == fen) {
            return;
        }
        self.side.engines.thinking = None;
        let program = match self.side.engines.program() {
            Ok(p) => p,
            Err(why) => {
                self.side.engines.on = false;
                self.said = Some(why);
                return;
            }
        };
        let chess = self.side.engines.cfg.chess.clone();
        match play::remembered(&program, &chess, &fen) {
            Some(a) if !a.review => return self.set_analysis(Some(a)),
            Some(a) => self.set_analysis(Some(a)),
            None => {}
        }
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (f, s) = (fen.clone(), stop.clone());
        std::thread::spawn(move || {
            let r = play::analyse(&program, &chess, &f, &|| s.load(Ordering::Relaxed)).map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.side.engines.thinking = Some(Thinking { fen, stop, rx });
    }

    /// Analyse game (g), or Stop while it runs.
    pub(super) fn review_toggle(&mut self) {
        if let Some(r) = &self.side.engines.reviewer
            && !r.now().done
        {
            return r.stop();
        }
        let Some(game) = self.review_game() else { return };
        match self.side.engines.program() {
            Ok(program) => {
                let r = Reviewer::start(&program, &self.side.engines.cfg.chess, &game);
                self.set_review(Some(r.now()));
                self.side.engines.reviewer = Some(r);
            }
            Err(why) => self.said = Some(why),
        }
    }

    /// Takes what the engine and the review have answered since; true when the view changed.
    pub(super) fn engine_tick(&mut self) -> bool {
        let mut changed = false;
        if let Some(t) = &self.side.engines.thinking
            && let Ok(r) = t.rx.try_recv()
        {
            self.side.engines.thinking = None;
            match r {
                Ok(a) => {
                    // Options set for the engine that it did not take: said once.
                    if let Some(note) = &a.note {
                        self.said = Some(note.clone());
                    }
                    self.set_analysis(Some(a));
                }
                // Failed: said, and the engine off, so nothing says it is still thinking.
                Err(why) => {
                    self.said = Some(why);
                    self.side.engines.on = false;
                }
            }
            changed = true;
        }
        if let Some(now) = self.side.engines.reviewer.as_ref().map(Reviewer::now)
            && self.side.review() != Some(&now)
        {
            if let Some(e) = &now.error {
                self.said = Some(e.clone());
            }
            self.set_review(Some(now));
            changed = true;
        }
        changed
    }
}
