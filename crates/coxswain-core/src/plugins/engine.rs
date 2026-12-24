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
pub(super) const MAX_HANDLES: usize = 10_000;
/// What a call costs, as `host.read` does: about a thousand plain instructions.
pub(super) const CALL_FUEL: u64 = 1000;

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
use super::{Error, Limits, Usage, interp, screen};
use crate::preview::Files;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// A plugin loaded into this system's engine: wasmtime where it runs, wasmi on OpenBSD and
/// NetBSD. The plugin tests run on wasmi everywhere with `COXSWAIN_PLUGIN_ENGINE=wasmi`.
pub struct Plugin(Loaded);

enum Loaded {
    #[cfg(wasmtime)]
    Wasmtime(super::wasm::Plugin),
    Wasmi(interp::Plugin),
}

/// Whether plugins run in wasmi here.
pub(super) fn on_wasmi() -> bool {
    !cfg!(wasmtime) || cfg!(test) && std::env::var_os("COXSWAIN_PLUGIN_ENGINE").is_some_and(|e| e == "wasmi")
}

impl Plugin {
    /// Loads a component in this process under its tight caps (`screen::IN_PROCESS`).
    pub fn load(wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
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
            Loaded::Wasmi(p) => p.calls_in_flight(),
        }
    }

    /// Whether it exports `parallel` (`wit/parallel.wit`): Find and Ask read it on threads.
    pub fn parallel(&self) -> bool {
        match &self.0 {
            #[cfg(wasmtime)]
            Loaded::Wasmtime(p) => p.parallel(),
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
            Loaded::Wasmi(p) => Instance::Wasmi(p.instance(files, limits, stops)?),
        })
    }
}

/// A session's handle, as the host holds it.
#[derive(Clone, Copy, Debug)]
pub(super) enum Handle {
    #[cfg(wasmtime)]
    Wasmtime(super::wasm::Handle),
    Wasmi(interp::Session),
}

/// One running instance of a plugin, in its engine. Not boxed: a session holds one, and it is
/// never moved in a loop.
#[allow(clippy::large_enum_variant)]
pub(super) enum Instance {
    #[cfg(wasmtime)]
    Wasmtime(super::wasm::Instance),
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
            Instance::Wasmi($i) => {
                #[allow(irrefutable_let_patterns)]
                let Handle::Wasmi($hi) = $handle else { unreachable!() };
                $wi
            }
        }
    };
}

impl Instance {
    pub(super) fn usage(&self) -> &Usage {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => &i.usage,
            Instance::Wasmi(i) => &i.usage,
        }
    }
    pub(super) fn floor(&mut self) {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.floor(),
            Instance::Wasmi(i) => i.floor(),
        }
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
            Instance::Wasmi(i) => i.split(kind, parts),
        }
    }
    /// `parallel::work` on the chunk `offset`, `length` from `cursor`.
    pub(super) fn work(&mut self, kind: &str, offset: u64, length: u64, cursor: u64) -> Parallel<(String, Option<u64>)> {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.work(kind, offset, length, cursor),
            Instance::Wasmi(i) => i.work(kind, offset, length, cursor),
        }
    }
    /// `switching::switched` for the session `h`: none when the plugin does not export it.
    pub(super) fn switch_view(&mut self, input: bool, h: Handle, kind: w::Kind) -> Option<Answer<w::View>> {
        match (self, h) {
            #[cfg(wasmtime)]
            (Instance::Wasmtime(i), Handle::Wasmtime(h)) => i.switch_view(input, h, kind),
            (Instance::Wasmi(i), Handle::Wasmi(h)) => i.switch_view(input, h, kind),
            #[allow(unreachable_patterns)]
            _ => unreachable!("a handle of the other engine"),
        }
    }
    /// The fuel left in the store, to share one store among several instances.
    pub(super) fn tank(&mut self, fuel: u64) {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.tank(fuel),
            Instance::Wasmi(i) => i.tank(fuel),
        }
    }
    /// The fuel left in the store.
    pub(super) fn tank_left(&self) -> u64 {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.tank_left(),
            Instance::Wasmi(i) => i.tank_left(),
        }
    }
    #[cfg(test)]
    fn handed(&mut self) -> &mut super::handed::Handed {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.handed(),
            Instance::Wasmi(i) => i.handed(),
        }
    }
    /// Each read waits `d` first, as on a slow disk.
    #[cfg(test)]
    pub(super) fn slow_reads(&mut self, d: std::time::Duration) {
        self.handed().read_delay = d;
    }
    /// The reads made so far.
    #[cfg(test)]
    pub(super) fn reads(&mut self) -> u32 {
        self.handed().reads
    }
    /// `spend_call` for `fuel`.
    pub(super) fn spend(&mut self, fuel: u64) -> bool {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.spend(fuel),
            Instance::Wasmi(i) => i.spend(fuel),
        }
    }
    /// One call's fuel, and what the session's store holds now.
    pub(super) fn fuel(&self) -> (u64, u64) {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.fuel(),
            Instance::Wasmi(i) => i.fuel(),
        }
    }
    /// The session stops, as at a cap: no call is made after this.
    pub(super) fn stop(&mut self) {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.stop(),
            Instance::Wasmi(i) => i.stop(),
        }
    }
    pub(super) fn deadline(&mut self, d: std::time::Duration) {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.deadline(d),
            Instance::Wasmi(i) => i.deadline(d),
        }
    }
    #[cfg(test)]
    pub(super) fn opening(&mut self) -> &mut Option<std::time::Instant> {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => &mut i.opening,
            Instance::Wasmi(i) => &mut i.opening,
        }
    }
    /// A call that does nothing, under the call's limits.
    #[cfg(test)]
    pub(super) fn noop(&mut self, input: bool) -> Result<(), Error> {
        match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.call(input, |_, _| Ok(())),
            Instance::Wasmi(i) => i.noop(input),
        }
    }

    pub(super) fn open(&mut self, kind: &str, offer: &w::Offer, state: Option<&[u8]>) -> Answer<(Handle, w::Kind, w::View)> {
        Ok(match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.call(true, move |store, p| p.coxswain_preview_preview().session().call_open(store, kind, offer, state))?.map(|(h, k, v)| (Handle::Wasmtime(h), k, v)),
            Instance::Wasmi(i) => i.open(kind, offer, state)?.map(|(h, k, v)| (Handle::Wasmi(h), k, v)),
        })
    }
    pub(super) fn open_text(&mut self, kind: &str) -> Answer<Handle> {
        Ok(match self {
            #[cfg(wasmtime)]
            Instance::Wasmtime(i) => i.call(true, move |store, p| p.coxswain_preview_preview().session().call_open_text(store, kind))?.map(Handle::Wasmtime),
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
