//! What both engines hold to alike (`wasm`: wasmtime; `interp`: wasmi), so a plugin gets the same
//! limits and costs on every system.

/// Fuel a `size` or `read` costs: a fixed part (a call costs as much time as about a thousand
/// plain instructions) and, for `read`, one per this many bytes read.
pub(super) const READ_CALL_FUEL: u64 = 1000;
pub(super) const BYTES_PER_FUEL: u64 = 8;
/// Core instances one call may make: a component holds its module and a few shims.
pub(super) const MAX_INSTANCES: usize = 16;
/// Its tables (the module's function table, the shims') and their elements, all together.
pub(super) const MAX_TABLES: usize = 8;
pub(super) const MAX_TABLE_ELEMENTS: usize = 100_000;
/// One linear memory: a component's own module has one, its shims none.
pub(super) const MAX_MEMORIES: usize = 1;
/// The plugin's stack, and the stack of the thread a call runs on: room for it and for
/// the engine's own frames, so a deep plugin traps instead of overflowing the thread.
pub(super) const WASM_STACK: usize = 512 * 1024;

// The sealed WASI's, in both engines.
/// What stdout and stderr keep, together.
pub(super) const OUTPUT_KEPT: usize = 64 * 1024;
/// Random bytes one call may ask for.
pub(super) const MAX_RANDOM: u64 = 1024 * 1024;
/// Handles the host has given that the plugin has not dropped.
const MAX_HANDLES: usize = 10_000;
/// What a call costs, as `host.read` does: about a thousand plain instructions.
const CALL_FUEL: u64 = 1000;
/// What a monotonic clock reading moves the clock on by, in nanoseconds.
pub(super) const TICK_NS: u64 = 1000;
/// The wall clock's start: 2000-01-01T00:00:00Z.
const WALL_START: u64 = 946_684_800;
/// What `check-write` allows at once; the host takes more without complaint.
pub(super) const WRITE_PERMIT: u64 = 64 * 1024;

/// A WASI function's failure: a trap with its reason, or out of fuel.
#[derive(Debug, PartialEq)]
pub(super) enum Stop {
    Trap(String),
    OutOfFuel,
}

/// The sealed WASI's budget, clock, handles and output, the same in both engines (`wasi`,
/// `wasi_interp`: each its engine's own handles beside it).
#[derive(Default)]
pub(super) struct Sealed {
    /// Fuel left for this call's host calls, and what they used.
    fuel: u64,
    pub(super) spent: u64,
    handles: usize,
    /// The plugin's own clock, in nanoseconds.
    pub(super) clock: u64,
    /// stdout and stderr, as written, up to `OUTPUT_KEPT`, and what was written past it.
    output: Vec<u8>,
    dropped: u64,
}

impl Sealed {
    pub(super) fn new(fuel: u64) -> Sealed {
        Sealed { fuel, ..Sealed::default() }
    }

    /// A new call of a session's: its own budget, as large as the call's fuel, and no output
    /// yet. What the session holds (its handles, its clock) stays.
    pub(super) fn renew(&mut self, fuel: u64) {
        (self.fuel, self.spent, self.dropped) = (fuel, 0, 0);
        self.output.clear();
    }

    /// A call's fuel, and one per 8 bytes it moves.
    pub(super) fn cost(&mut self, bytes: u64) -> Result<(), Stop> {
        let c = CALL_FUEL.saturating_add(bytes / 8);
        if c > self.fuel {
            self.spent += self.fuel;
            self.fuel = 0;
            return Err(Stop::OutOfFuel);
        }
        self.fuel -= c;
        self.spent += c;
        Ok(())
    }

    /// One more handle made.
    pub(super) fn handle(&mut self) -> Result<(), Stop> {
        if self.handles >= MAX_HANDLES {
            return Err(Stop::Trap(format!("more than {MAX_HANDLES} WASI handles at once")));
        }
        self.handles += 1;
        Ok(())
    }

    /// A handle dropped.
    pub(super) fn dropped(&mut self) {
        self.handles = self.handles.saturating_sub(1);
    }

    /// The clock read: each look moves it on by a tick, so a plugin that spins on it sees time
    /// pass.
    pub(super) fn tick(&mut self) -> u64 {
        self.clock = self.clock.saturating_add(TICK_NS);
        self.clock
    }

    /// The wall clock: seconds and nanoseconds.
    pub(super) fn wall(&self) -> (u64, u32) {
        (WALL_START + self.clock / 1_000_000_000, (self.clock % 1_000_000_000) as u32)
    }

    /// `n` bytes written to stdout or stderr: `bytes`, or zeroes.
    pub(super) fn write(&mut self, n: u64, bytes: Option<&[u8]>) {
        let room = OUTPUT_KEPT - self.output.len();
        let kept = usize::try_from(n).unwrap_or(usize::MAX).min(room);
        match bytes {
            Some(b) => self.output.extend_from_slice(&b[..kept]),
            None => self.output.resize(self.output.len() + kept, 0),
        }
        self.dropped = self.dropped.saturating_add(n - kept as u64);
    }
}

/// `len` bytes of the system's randomness, at most `MAX_RANDOM`.
pub(super) fn random(len: u64) -> Result<Vec<u8>, Stop> {
    if len > MAX_RANDOM {
        return Err(Stop::Trap(format!("{len} random bytes asked for, at most {MAX_RANDOM}")));
    }
    let mut b = vec![0; len as usize];
    getrandom::fill(&mut b).map_err(|e| Stop::Trap(e.to_string()))?;
    Ok(b)
}

pub(super) fn random_u64() -> Result<u64, Stop> {
    Ok(u64::from_le_bytes(random(8)?.try_into().unwrap_or_default()))
}

/// The stack of the thread each call runs on: room for the engine's own frames and the host's
/// work between them, whatever the caller's thread has.
pub(super) const CALL_THREAD_STACK: usize = 8 * 1024 * 1024;

/// The optional `parallel` interface (`wit/parallel.wit`, #1202): not in the world Coxswain
/// binds, so a plugin without it loads, and looked up by name.
pub(super) const PARALLEL: &str = "coxswain:preview/parallel@0.2.0";
/// The optional `switching` interface's `switched` (`wit/preview.wit`): not in the world Coxswain
/// binds, so a plugin without it loads, and is looked up by name.
pub(super) const SWITCHING: &str = "coxswain:preview/switching@0.2.0";
/// A `parallel` call's answer: none when not exported, else the call's outcome and the plugin's.
pub(super) type Parallel<T> = Option<Result<Result<T, String>, Error>>;

/// The calls' worth of fuel a session holds: each event the user makes (not a tick, not a
/// fetch, which a redraw makes too) fills it up again, so normal use never empties it; a plugin
/// busy for ever on ticks or fetches does (`docs/plugins/interactive.md`, "Sessions and caps").
pub(super) const TANK_CALLS: u64 = 100;

/// `used` after one of several things grows from `current` to `desired`, if that keeps the
/// total within `cap`.
pub(super) fn grown(used: usize, current: usize, desired: usize, cap: usize) -> Option<usize> {
    used.checked_sub(current)?
        .checked_add(desired)
        .filter(|&t| t <= cap)
}

use super::types as w;
#[cfg(any(test, not(wasmtime)))]
use super::{interp, screen};
use super::{Error, Limits, Usage};
use crate::preview::Files;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// A session's fuel and time, kept the same way for both engines: what each call may take, and
/// whether there is another.
pub(super) struct Meter {
    limits: Limits,
    /// Fuel left in the session's store.
    tank: u64,
    /// What the last call used (`coxswain --plugin test`).
    usage: Usage,
    /// The instance trapped, or ran past a cap: it takes no more calls.
    dead: bool,
    /// The least the next call takes from the fuel store, whatever it used (`floor`).
    floor: u64,
    /// While the session opens: when all of it must be done, its start and the call that opens
    /// it together (#1512). None once it is open (`deadline`).
    opening: Option<Instant>,
}

impl Meter {
    pub(super) fn new(limits: &Limits) -> Meter {
        Meter {
            limits: limits.clone(),
            tank: limits.fuel.saturating_mul(TANK_CALLS),
            usage: Usage::default(),
            dead: false,
            floor: 0,
            opening: Some(Instant::now() + limits.deadline),
        }
    }

    /// Before a call: its fuel, and when it must end. `input` when it is made for the user (it
    /// fills the fuel store up again); `stopped` when a Stop is set. An error, and no call, when
    /// the instance takes none.
    pub(super) fn begin(&mut self, input: bool, stopped: bool) -> Result<(u64, Instant), Error> {
        if self.dead {
            return Err(Error::Trap("the plugin is not running".into()));
        }
        // Stopped: no call starts, said as a deadline passed (the caller knows its Stop).
        if stopped {
            return Err(self.failed(Error::TimedOut));
        }
        if input {
            self.tank = self.limits.fuel.saturating_mul(TANK_CALLS);
        }
        let fuel = self.limits.fuel.min(self.tank);
        if fuel == 0 {
            return Err(self.failed(Error::OutOfFuel));
        }
        let now = Instant::now();
        let end = self.opening.unwrap_or(now + self.limits.deadline);
        if end <= now {
            return Err(self.failed(Error::TimedOut));
        }
        Ok((fuel, end))
    }

    /// After a call: `ran` the fuel its own code took, `memory` what its memories hold (they only
    /// grow, so the most they held), `host` what reads cost of it, and its WASI's part.
    pub(super) fn end(&mut self, ran: u64, memory: usize, _host: u64, wasi: &mut Sealed) {
        let used = ran.saturating_add(wasi.spent).max(std::mem::take(&mut self.floor));
        self.usage = Usage {
            fuel: used,
            memory,
            output: std::mem::take(&mut wasi.output),
            output_dropped: wasi.dropped,
            #[cfg(test)]
            host: _host + wasi.spent,
        };
        self.tank = self.tank.saturating_sub(used);
    }

    /// A call failed as `e`: the instance takes no more.
    pub(super) fn failed(&mut self, e: Error) -> Error {
        self.dead = true;
        e
    }
}

/// A plugin loaded into this system's engine: wasmtime where it runs, wasmi on OpenBSD and
/// NetBSD. The plugin tests run on wasmi everywhere with `COXSWAIN_PLUGIN_ENGINE=wasmi`.
pub struct Plugin(Loaded);

enum Loaded {
    #[cfg(wasmtime)]
    Wasmtime(super::wasm::Plugin),
    #[cfg(any(test, not(wasmtime)))]
    Wasmi(interp::Plugin),
}

/// Whether plugins run in wasmi here.
#[cfg(any(test, not(wasmtime)))]
pub(super) fn on_wasmi() -> bool {
    !cfg!(wasmtime) || std::env::var_os("COXSWAIN_PLUGIN_ENGINE").is_some_and(|e| e == "wasmi")
}

impl Plugin {
    /// Loads a component in this process under its tight caps (`screen::IN_PROCESS`).
    pub fn load(wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
        #[cfg(any(test, not(wasmtime)))]
        if on_wasmi() {
            if wasm.len() > limits.wasm_bytes {
                return Err(Error::TooLarge);
            }
            return interp::Plugin::load(wasm, &screen::IN_PROCESS).map(|p| Plugin(Loaded::Wasmi(p)));
        }
        #[cfg(wasmtime)]
        return super::wasm::Plugin::load(wasm, limits).map(|p| Plugin(Loaded::Wasmtime(p)));
        #[cfg(not(wasmtime))]
        unreachable!()
    }

    /// `load`, as the apps load an installed plugin: with wasmtime compiled once in a child
    /// process and kept (`cache`); with wasmi, which compiles nothing ahead, under the child's
    /// caps in this process, so the same plugins load on every system.
    pub fn load_cached(wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
        #[cfg(any(test, not(wasmtime)))]
        if on_wasmi() {
            if wasm.len() > limits.wasm_bytes {
                return Err(Error::TooLarge);
            }
            return interp::Plugin::load(wasm, &screen::CHILD).map(|p| Plugin(Loaded::Wasmi(p)));
        }
        #[cfg(wasmtime)]
        return super::wasm::Plugin::load_cached(wasm, limits).map(|p| Plugin(Loaded::Wasmtime(p)));
        #[cfg(not(wasmtime))]
        unreachable!()
    }

    #[cfg(all(test, wasmtime))]
    pub(super) fn load_kept_in(folder: &std::path::Path, wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
        super::wasm::Plugin::load_kept_in(folder, wasm, limits).map(|p| Plugin(Loaded::Wasmtime(p)))
    }

    /// `load` under the caps of the child that compiles at install, for tests.
    #[cfg(test)]
    pub(super) fn load_as_child(wasm: &[u8]) -> Result<Plugin, Error> {
        #[cfg(any(test, not(wasmtime)))]
        if on_wasmi() {
            return interp::Plugin::load(wasm, &screen::CHILD).map(|p| Plugin(Loaded::Wasmi(p)));
        }
        #[cfg(wasmtime)]
        return super::wasm::Plugin::load_as_child(wasm).map(|p| Plugin(Loaded::Wasmtime(p)));
        #[cfg(not(wasmtime))]
        unreachable!()
    }

    /// `load_as_child` in the engine asked for, whatever `COXSWAIN_PLUGIN_ENGINE` says.
    #[cfg(all(test, wasmtime))]
    pub(super) fn load_as_child_in(wasmi: bool, wasm: &[u8]) -> Result<Plugin, Error> {
        if wasmi {
            return interp::Plugin::load(wasm, &screen::CHILD).map(|p| Plugin(Loaded::Wasmi(p)));
        }
        super::wasm::Plugin::load_as_child(wasm).map(|p| Plugin(Loaded::Wasmtime(p)))
    }

    /// Its calls in flight now.
    #[cfg(test)]
    pub(super) fn calls_in_flight(&self) -> usize {
        match &self.0 {
            #[cfg(wasmtime)]
            Loaded::Wasmtime(p) => p.calls_in_flight(),
            #[cfg(any(test, not(wasmtime)))]
            Loaded::Wasmi(p) => p.calls_in_flight(),
        }
    }

    /// Whether it exports `parallel` (`wit/parallel.wit`): Find and Ask read it on threads.
    pub fn parallel(&self) -> bool {
        match &self.0 {
            #[cfg(wasmtime)]
            Loaded::Wasmtime(p) => p.parallel(),
            #[cfg(any(test, not(wasmtime)))]
            Loaded::Wasmi(p) => p.parallel(),
        }
    }

    pub(super) fn instance(&self, files: Files, limits: &Limits) -> Result<Instance, Error> {
        self.instance_stopped(files, limits, &[])
    }

    /// `instance`, ended by any of `stops` from its start on.
    pub(super) fn instance_stopped(&self, files: Files, limits: &Limits, stops: &[Arc<AtomicBool>]) -> Result<Instance, Error> {
        Ok(match &self.0 {
            #[cfg(wasmtime)]
            Loaded::Wasmtime(p) => Instance::Wasmtime(p.instance_stopped(files, limits, stops)?),
            #[cfg(any(test, not(wasmtime)))]
            Loaded::Wasmi(p) => Instance::Wasmi(p.instance(files, limits, stops)?),
        })
    }
}

/// A session's handle, as the host holds it.
#[derive(Clone, Copy, Debug)]
pub(super) enum Handle {
    #[cfg(wasmtime)]
    Wasmtime(super::wasm::Handle),
    #[cfg(any(test, not(wasmtime)))]
    Wasmi(interp::Session),
}

/// One running instance of a plugin, in its engine. Not boxed: a session holds one, and it is
/// never moved in a loop.
#[allow(clippy::large_enum_variant)]
pub(super) enum Instance {
    #[cfg(wasmtime)]
    Wasmtime(super::wasm::Instance),
    #[cfg(any(test, not(wasmtime)))]
    Wasmi(interp::Instance),
}

pub(super) type Answer<T> = Result<Result<T, String>, Error>;

/// Each of the contract's calls, in either engine: `$wt` how wasmtime makes it (with `store`
/// and the previewer `p`), `$wi` how wasmi does (with `i`).
macro_rules! calls {
    ($self:ident, |$store:ident, $p:ident, $h:ident| $wt:expr, |$i:ident, $hi:ident| $wi:expr, $input:expr, $handle:expr) => {
        match $self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => {
                #[allow(irrefutable_let_patterns)]
                let Handle::Wasmtime($h) = $handle else { unreachable!() };
                i.call($input, move |$store, $p| $wt)
            }
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi($i) => {
                #[allow(irrefutable_let_patterns)]
                let Handle::Wasmi($hi) = $handle else { unreachable!() };
                $wi
            }
        }
    };
}

impl Instance {
    fn meter(&self) -> &Meter {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => &i.meter,
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => &i.meter,
        }
    }
    fn meter_mut(&mut self) -> &mut Meter {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => &mut i.meter,
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => &mut i.meter,
        }
    }
    /// What the last call used.
    pub(super) fn usage(&self) -> &Usage {
        &self.meter().usage
    }
    /// The next call takes at least a twentieth of a call's fuel from the store: a call no user
    /// asked for (a tick, a frame's message) that answers cheaply still empties it in time.
    pub(super) fn floor(&mut self) {
        let m = self.meter_mut();
        m.floor = m.limits.fuel / 20;
    }
    /// One call's worth of fuel taken from the session's store for host work the plugin asked
    /// for (drawing its SVG); false, and nothing taken, when the store holds less.
    pub(super) fn spend_call(&mut self) -> bool {
        let call = self.fuel().0;
        self.spend(call)
    }
    /// `parallel::split`: none when the plugin does not export it.
    pub(super) fn split(&mut self, kind: &str, parts: u32) -> Parallel<Vec<(u64, u64)>> {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.split(kind, parts),
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => i.split(kind, parts),
        }
    }
    /// `parallel::work` on the chunk `offset`, `length` from `cursor`.
    pub(super) fn work(&mut self, kind: &str, offset: u64, length: u64, cursor: u64) -> Parallel<(String, Option<u64>)> {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.work(kind, offset, length, cursor),
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => i.work(kind, offset, length, cursor),
        }
    }
    /// `switching::switched` for the session `h`: none when the plugin does not export it.
    pub(super) fn switch_view(&mut self, input: bool, h: Handle, kind: w::Kind) -> Option<Answer<w::View>> {
        match (self, h) {
            #[cfg(wasmtime)]
            (Instance::Wasmtime(i), Handle::Wasmtime(h)) => i.switch_view(input, h, kind),
            #[cfg(any(test, not(wasmtime)))]
            (Instance::Wasmi(i), Handle::Wasmi(h)) => i.switch_view(input, h, kind),
            #[allow(unreachable_patterns)]
            _ => unreachable!("a handle of the other engine"),
        }
    }
    /// The fuel left in the store, to share one store among several instances.
    pub(super) fn tank(&mut self, fuel: u64) {
        self.meter_mut().tank = fuel;
    }
    /// The fuel left in the store.
    pub(super) fn tank_left(&self) -> u64 {
        self.meter().tank
    }
    #[cfg(test)]
    fn handed(&mut self) -> &mut super::handed::Handed {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.handed(),
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => i.handed(),
        }
    }
    /// Each read waits `d` first, as on a slow disk.
    #[cfg(test)]
    pub(super) fn slow_reads(&mut self, d: Duration) {
        self.handed().read_delay = d;
    }
    /// The reads made so far.
    #[cfg(test)]
    pub(super) fn reads(&mut self) -> u32 {
        self.handed().reads
    }
    /// `spend_call` for `fuel`; false, and nothing taken, when the store holds less.
    pub(super) fn spend(&mut self, fuel: u64) -> bool {
        let m = self.meter_mut();
        let Some(left) = m.tank.checked_sub(fuel) else { return false };
        m.tank = left;
        true
    }
    /// One call's fuel, and what the session's store holds now.
    pub(super) fn fuel(&self) -> (u64, u64) {
        let m = self.meter();
        (m.limits.fuel, m.tank)
    }
    /// The session stops, as at a cap: no call is made after this.
    pub(super) fn stop(&mut self) {
        self.meter_mut().dead = true;
    }
    /// The session is open: each call from now on ends at `d`.
    pub(super) fn deadline(&mut self, d: Duration) {
        let m = self.meter_mut();
        m.opening = None;
        m.limits.deadline = d;
    }
    #[cfg(test)]
    pub(super) fn opening(&mut self) -> &mut Option<Instant> {
        &mut self.meter_mut().opening
    }
    /// A call that does nothing, under the call's limits.
    #[cfg(test)]
    pub(super) fn noop(&mut self, input: bool) -> Result<(), Error> {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.call(input, |_, _| Ok(())),
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => i.noop(input),
        }
    }

    pub(super) fn open(&mut self, kind: &str, offer: &w::Offer, state: Option<&[u8]>) -> Answer<(Handle, w::Kind, w::View)> {
        Ok(match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.call(true, move |store, p| p.coxswain_preview_preview().session().call_open(store, kind, offer, state))?.map(|(h, k, v)| (Handle::Wasmtime(h), k, v)),
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => i.open(kind, offer, state)?.map(|(h, k, v)| (Handle::Wasmi(h), k, v)),
        })
    }
    pub(super) fn open_text(&mut self, kind: &str) -> Answer<Handle> {
        Ok(match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.call(true, move |store, p| p.coxswain_preview_preview().session().call_open_text(store, kind))?.map(Handle::Wasmtime),
            #[cfg(any(test, not(wasmtime)))]
            Instance::Wasmi(i) => i.open_text(kind)?.map(Handle::Wasmi),
        })
    }
    pub(super) fn event(&mut self, input: bool, h: Handle, e: &w::Event) -> Answer<w::Next> {
        calls!(self, |store, p, h| p.coxswain_preview_preview().session().call_event(store, h, e), |i, h| i.event(input, h, e), input, h)
    }
    pub(super) fn fetch(&mut self, h: Handle, block: u32, revision: u32, want: w::Want) -> Answer<w::Chunk> {
        calls!(self, |store, p, h| p.coxswain_preview_preview().session().call_fetch(store, h, block, revision, want), |i, h| i.fetch(h, block, revision, &want), false, h)
    }
    pub(super) fn text(&mut self, input: bool, h: Handle, cursor: u64) -> Answer<(String, Option<u64>)> {
        calls!(self, |store, p, h| p.coxswain_preview_preview().session().call_text(store, h, cursor), |i, h| i.text(input, h, cursor), input, h)
    }
    pub(super) fn proposed(&mut self, h: Handle, offset: u64, length: u32) -> Answer<Vec<u8>> {
        calls!(self, |store, p, h| p.coxswain_preview_preview().session().call_proposed(store, h, offset, length), |i, h| i.proposed(h, offset, length), false, h)
    }
    pub(super) fn decided(&mut self, h: Handle, saved: bool) -> Answer<w::Next> {
        calls!(self, |store, p, h| p.coxswain_preview_preview().session().call_decided(store, h, saved), |i, h| i.decided(h, saved), true, h)
    }
}
