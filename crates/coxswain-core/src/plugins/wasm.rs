//! The WebAssembly host (#1192): a plugin's component compiled by wasmtime (Cranelift), run
//! sealed, one instance a preview session (`session`).
//!
//! The seal: the linker holds the contract's `host` interface and a sealed WASI 0.2 (`wasi`: no
//! folders, sockets, environment or real clock; stdout and stderr into a bounded buffer), so a
//! component built with another language's toolchain loads, and one that imports anything more
//! is refused when it is loaded. The only files a plugin reaches are the ones handed in,
//! read-only and by number. Each session gets an instance of its own with its own memory cap; each
//! call its fuel and deadline; reads cost fuel by their size. Whatever comes back is checked
//! against the contract (`check`) before anyone sees it.

use super::cache;
use super::content;
use super::engine::*;
use super::handed::Handed;
pub(super) use super::screen::*;
use super::limits::{MAX_READ, MAX_RESULT};
use super::wasi::{self, Wasi};
use super::{Error, Limits, Usage};
use crate::preview::Files;
use std::time::{Duration, Instant};
use wasmtime::component::{Component, Linker, ResourceAny};
use wasmtime::{Config, Engine, ResourceLimiter, Store, StoreContextMut, Trap};

pub(super) mod bindings {
    wasmtime::component::bindgen!({ world: "previewer", path: "wit" });
}

use bindings::{Previewer, PreviewerPre};

/// The deadline is counted in ticks of this.
const TICK: Duration = Duration::from_millis(100);

/// A plugin compiled and linked, ready for calls.
pub struct Plugin {
    engine: Engine,
    pre: PreviewerPre<State>,
}

pub(super) struct State {
    /// The files handed in, by number.
    files: Handed,
    /// The cap on all memories together, and what they hold now.
    memory: usize,
    memory_used: usize,
    /// The memory cap refused a growth: what a trap after it means.
    hit_memory: bool,
    table_elements: usize,
    wasi: Wasi,
}

impl State {
    fn new(files: Files, memory: usize, fuel: u64) -> State {
        State {
            files: Handed::new(files),
            memory,
            memory_used: 0,
            hit_memory: false,
            table_elements: 0,
            wasi: Wasi::new(fuel),
        }
    }
}

impl ResourceLimiter for State {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let next = grown(self.memory_used, current, desired, self.memory);
        match next {
            Some(t) => self.memory_used = t,
            None => self.hit_memory = true,
        }
        Ok(next.is_some())
    }
    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(
            match grown(self.table_elements, current, desired, MAX_TABLE_ELEMENTS) {
                Some(t) => {
                    self.table_elements = t;
                    true
                }
                None => false,
            },
        )
    }
    fn instances(&self) -> usize {
        MAX_INSTANCES
    }
    fn tables(&self) -> usize {
        MAX_TABLES
    }
    fn memories(&self) -> usize {
        MAX_MEMORIES
    }
}

/// The engine, the same in the app and in the compiling child but for `parallel`: the child
/// compiles a plugin's functions on every core; the app on the caller's thread.
pub(super) fn engine_with(parallel: bool) -> Result<Engine, Error> {
    let mut c = Config::new();
    c.parallel_compilation(parallel);
    // Threads and shared memory are left out of the build (wasmtime's `threads` feature).
    c.consume_fuel(true)
        .wasm_component_model(true)
        .wasm_multi_memory(false)
        .epoch_interruption(true)
        .max_wasm_stack(WASM_STACK);
    Engine::new(&c).map_err(|e| Error::Load(e.to_string()))
}

fn engine() -> Result<Engine, Error> {
    engine_with(false)
}

/// Charge a call's fuel; out of it is the same trap as running out in WebAssembly.
fn charge(store: &mut StoreContextMut<State>, cost: u64) -> wasmtime::Result<()> {
    let left = store.get_fuel()?;
    if left < cost {
        store.set_fuel(0)?;
        return Err(Trap::OutOfFuel.into());
    }
    store.set_fuel(left - cost)
}

fn link(engine: &Engine) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::new(engine);
    // The types interface holds types only; components import it as an empty instance.
    linker.instance("coxswain:preview/types@0.2.0")?;
    let mut host = linker.instance("coxswain:preview/host@0.2.0")?;
    host.func_wrap(
        "size",
        |mut store: StoreContextMut<State>, (file,): (u32,)| {
            charge(&mut store, READ_CALL_FUEL)?;
            Ok((store.data_mut().files.size(file),))
        },
    )?;
    host.func_wrap(
        "read",
        |mut store: StoreContextMut<State>, (file, offset, length): (u32, u64, u32)| {
            if length > MAX_READ {
                wasmtime::bail!("read of {length} bytes asked for, at most {MAX_READ}");
            }
            charge(
                &mut store,
                READ_CALL_FUEL + u64::from(length) / BYTES_PER_FUEL,
            )?;
            Ok((store.data_mut().files.read(file, offset, length)?,))
        },
    )?;
    wasi::link(&mut linker, |s| &mut s.wasi)?;
    Ok(linker)
}


fn load_error(e: String) -> Error {
    Error::Load(content::plain_error(&e))
}

/// Screens and compiles `wasm` under `caps`: the engine and Cranelift's code, serialized.
pub(super) fn compile(wasm: &[u8], caps: &Caps) -> Result<(Engine, Vec<u8>), Error> {
    if wasm.len() > caps.wasm_bytes {
        return Err(Error::TooLarge);
    }
    screen(wasm, caps).map_err(load_error)?;
    let engine = engine_with(caps.parallel)?;
    let component = Component::new(&engine, wasm).map_err(|e| load_error(format!("{e:#}")))?;
    // Linked once here too, so a component importing what the contract does not give is
    // refused before it is kept.
    link(&engine)
        .and_then(|l| l.instantiate_pre(&component))
        .and_then(PreviewerPre::new)
        .map_err(|e| load_error(format!("{e:#}")))?;
    let body = component
        .serialize()
        .map_err(|e| load_error(format!("{e:#}")))?;
    Ok((engine, body))
}

/// The only place compiled code is taken back: bytes `cache::read` vouched for (our header, our
/// key, our hash), or bytes this process just compiled.
fn unsafe_deserialize(engine: &Engine, body: &[u8]) -> Result<Component, Error> {
    // SAFETY: `body` is wasmtime's own output for this engine, written by us under a key that
    // names this engine and Coxswain version, and checked against its SHA-256 before this call.
    unsafe { Component::deserialize(engine, body) }.map_err(|e| load_error(format!("{e:#}")))
}

/// The engines with a call in flight, one entry per call, and whether the ticker runs.
static TICKING: std::sync::Mutex<(Vec<Engine>, bool)> = std::sync::Mutex::new((Vec::new(), false));

fn ticking() -> std::sync::MutexGuard<'static, (Vec<Engine>, bool)> {
    TICKING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A call in flight on its engine: while one is, one thread for the whole process moves each
/// such engine's epoch on every tick, what deadlines count; it ends when no call is left.
struct Ticked(Engine);

impl Ticked {
    /// An error, and no call, when the thread cannot be started: without it no deadline passes,
    /// and a call could hold a core for as long as its fuel lasts (#1512).
    fn start(engine: &Engine) -> Result<Ticked, Error> {
        let mut t = ticking();
        if !t.1 {
            std::thread::Builder::new()
                .name("plugin-ticks".into())
                .spawn(ticks)
                .map_err(|e| Error::Again(format!("no thread can be started to time it: {e}")))?;
            t.1 = true;
        }
        t.0.push(engine.clone());
        Ok(Ticked(engine.clone()))
    }
}

impl Drop for Ticked {
    fn drop(&mut self) {
        let mut t = ticking();
        if let Some(at) = t.0.iter().position(|e| Engine::same(e, &self.0)) {
            t.0.swap_remove(at);
        }
    }
}

fn ticks() {
    loop {
        // A tick first: a call's deadline counts whole ticks from when it was set.
        std::thread::sleep(TICK);
        {
            let mut t = ticking();
            if t.0.is_empty() {
                t.1 = false;
                return;
            }
            // Each engine once a tick, however many calls it has in flight.
            for (i, e) in t.0.iter().enumerate() {
                if !t.0[..i].iter().any(|o| Engine::same(o, e)) {
                    e.increment_epoch();
                }
            }
        }
    }
}

impl Plugin {
    /// Compile a component and link it against the contract, in this process under its tight
    /// caps. A file that is no component, is too large, holds a function too large to compile,
    /// or imports anything but the contract and WASI 0.2 is refused here.
    pub fn load(wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
        if wasm.len() > limits.wasm_bytes.min(IN_PROCESS.wasm_bytes) {
            return Err(Error::TooLarge);
        }
        let engine = engine()?;
        screen(wasm, &IN_PROCESS).map_err(load_error)?;
        let component = Component::new(&engine, wasm).map_err(|e| load_error(format!("{e:#}")))?;
        Plugin::linked(engine, &component)
    }

    /// `load`, from the compiled cache (#1201): compiled once per plugin, Coxswain version and
    /// engine, in a child process stopped on a deadline where the app can start one, and kept
    /// in the cache folder; a cache file that is not wholly ours is compiled again.
    pub fn load_cached(wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
        match cache::folder() {
            Some(folder) => Plugin::load_kept_in(&folder, wasm, limits),
            None => Plugin::load(wasm, limits),
        }
    }

    /// `load_cached` with its folder. One that cannot be used (not this user's alone, a disk
    /// that has no owners) keeps nothing: the plugin is compiled in this process, under its
    /// tight caps, as where there is no cache folder at all, and a notice says so (#1335).
    pub(super) fn load_kept_in(folder: &std::path::Path, wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
        if wasm.len() > limits.wasm_bytes.min(CHILD.wasm_bytes) {
            return Err(Error::TooLarge);
        }
        let dir = match cache::Dir::open(folder, true) {
            Ok(d) => {
                cache::unusable(None);
                d
            }
            Err(e) => {
                let why = content::plain_error(&e.to_string());
                let said = Error::Again(format!("the plugin cache {} cannot be used: {why}", folder.display()));
                cache::unusable(Some((folder.to_path_buf(), why)));
                // Past this process's caps it would load but for the folder: that is said, and
                // tried again later.
                if wasm.len() > IN_PROCESS.wasm_bytes || screen(wasm, &CHILD).is_ok() && screen(wasm, &IN_PROCESS).is_err() {
                    return Err(said);
                }
                return Plugin::load(wasm, limits);
            }
        };
        let engine = engine()?;
        let key = cache::Key::new(&engine, wasm);
        cache::sweep(&dir, &key);
        if let Some(p) = Plugin::from_cache(&engine, &dir, &key) {
            return p;
        }
        if let Some(e) = cache::failed(&key) {
            return Err(e);
        }
        // One compile per key: another load waits here, then finds the file.
        let lock = cache::lock(&dir, &key);
        if let Some(p) = Plugin::from_cache(&engine, &dir, &key) {
            return p;
        }
        let got = match cache::compile_in_child(&dir, &key, wasm) {
            // Read twice: once more after a passing fault.
            Some(Ok(())) => Plugin::from_cache(&engine, &dir, &key)
                .or_else(|| Plugin::from_cache(&engine, &dir, &key))
                .unwrap_or_else(|| Err(Error::Again("the compiled plugin was not kept".into()))),
            Some(Err(e)) => Err(e),
            // No compiler registered (a library user, a test): compiled in this process, under
            // its tight caps, and kept.
            None => (|| {
                if wasm.len() > IN_PROCESS.wasm_bytes {
                    return Err(Error::TooLarge);
                }
                let (_, body) = compile(wasm, &IN_PROCESS)?;
                // Not kept is no failure: it is compiled again next time.
                let _ = cache::write(&dir, &key, &body);
                let component = unsafe_deserialize(&engine, &body)?;
                Plugin::linked(engine, &component)
            })(),
        };
        // The plugin removed while it compiled (`cache::forget` took the lock): what was
        // written for it goes too. This call still gets it.
        if got.is_ok() && lock.is_some() && !cache::still_locked(&dir, &key) {
            cache::drop_file(&dir, &key);
        }
        if let Err(e) = &got {
            // One that may pass is tried again (`run`'s slots say when).
            let again = matches!(e, Error::Again(_));
            if !again {
                cache::note_failed(&key, e);
            }
            // Nothing to wait for any more: its lock goes.
            cache::unlock_failed(&dir, &key, lock, again);
        }
        got
    }

    fn from_cache(
        engine: &Engine,
        dir: &cache::Dir,
        key: &cache::Key,
    ) -> Option<Result<Plugin, Error>> {
        let body = cache::read(dir, key)?;
        match unsafe_deserialize(engine, &body) {
            Ok(c) => Some(Plugin::linked(engine.clone(), &c)),
            // Whole by its header, yet wasmtime refuses it: compiled again.
            Err(_) => {
                cache::drop_file(dir, key);
                None
            }
        }
    }

    fn linked(engine: Engine, component: &Component) -> Result<Plugin, Error> {
        let linker = link(&engine).map_err(|e| load_error(format!("{e:#}")))?;
        let pre = linker
            .instantiate_pre(component)
            .and_then(PreviewerPre::new)
            .map_err(|e| load_error(format!("{e:#}")))?;
        Ok(Plugin { engine, pre })
    }

    /// `load` under the caps of the child that compiles at install (a componentize-js or
    /// componentize-py component is past this process's), for tests, which register no compiler.
    #[cfg(test)]
    pub(super) fn load_as_child(wasm: &[u8]) -> Result<Plugin, Error> {
        let (engine, body) = compile(wasm, &CHILD)?;
        let component = unsafe_deserialize(&engine, &body)?;
        Plugin::linked(engine, &component)
    }

    /// Its calls in flight now, as the ticker counts them.
    #[cfg(test)]
    pub(super) fn calls_in_flight(&self) -> usize {
        ticking().0.iter().filter(|e| Engine::same(e, &self.engine)).count()
    }

}


/// One running instance of a plugin: a preview session's, or a text session's for Find and Ask.
/// Its memory lives while it does; each call gets its fuel, its deadline and its answer's budget.
pub(super) struct Instance {
    engine: Engine,
    store: Store<State>,
    previewer: Option<Previewer>,
    limits: Limits,
    /// Fuel left in the session's store.
    tank: u64,
    /// What the last call used (`coxswain --plugin test`).
    pub(super) usage: Usage,
    /// The instance trapped, or ran past a cap: it takes no more calls.
    dead: bool,
    /// The least the next call takes from the fuel store, whatever it used (`floor`).
    floor: u64,
    /// While the session opens: when all of it must be done, its start and the call that opens
    /// it together (#1512). None once it is open (`deadline`).
    pub(super) opening: Option<Instant>,
}

impl Plugin {
    /// A new instance on `files`, its start run under `limits` like any call; the deadline is for
    /// it and the calls after it together, until `Instance::deadline` is set.
    pub(super) fn instance(&self, files: Files, limits: &Limits) -> Result<Instance, Error> {
        let mut store = Store::new(&self.engine, State::new(files, limits.memory, limits.fuel));
        store.limiter(|s| s as &mut dyn ResourceLimiter);
        let mut i = Instance {
            engine: self.engine.clone(),
            store,
            previewer: None,
            limits: limits.clone(),
            tank: limits.fuel.saturating_mul(TANK_CALLS),
            usage: Usage::default(),
            dead: false,
            floor: 0,
            opening: Some(Instant::now() + limits.deadline),
        };
        let pre = self.pre.clone();
        let p = i.run(true, true, move |store, _| pre.instantiate(store))?;
        i.previewer = Some(p);
        Ok(i)
    }
}

impl Instance {
    /// The next call takes at least a twentieth of a call's fuel from the store: a call no user
    /// asked for (a tick, a frame's message) that answers cheaply still empties it in time.
    pub(super) fn floor(&mut self) {
        self.floor = self.limits.fuel / 20;
    }

    /// `spend_call` for `fuel`; false, and nothing taken, when the store holds less.
    pub(super) fn spend(&mut self, fuel: u64) -> bool {
        let Some(left) = self.tank.checked_sub(fuel) else { return false };
        self.tank = left;
        true
    }

    /// One call's fuel, and what the session's store holds now.
    pub(super) fn fuel(&self) -> (u64, u64) {
        (self.limits.fuel, self.tank)
    }

    /// The session stops, as at a cap: no call is made after this.
    pub(super) fn stop(&mut self) {
        self.dead = true;
    }

    /// The session is open: each call from now on ends at `d`.
    pub(super) fn deadline(&mut self, d: Duration) {
        self.opening = None;
        self.limits.deadline = d;
    }

    /// One call into the plugin: `input` when it is made for the user (it fills the fuel store
    /// up again). Runs on a thread of its own with a known stack, so a deep plugin traps
    /// whatever the caller's stack holds. A trap or a cap leaves the instance dead.
    pub(super) fn call<T: Send>(
        &mut self,
        input: bool,
        f: impl FnOnce(&mut Store<State>, &Previewer) -> wasmtime::Result<T> + Send,
    ) -> Result<T, Error> {
        let Some(p) = self.previewer.take() else {
            return Err(Error::Trap("the plugin is not running".into()));
        };
        let r = self.run(input, false, |store, _| f(store, &p));
        self.previewer = Some(p);
        r
    }

    fn run<T: Send>(
        &mut self,
        input: bool,
        starting: bool,
        f: impl FnOnce(&mut Store<State>, ()) -> wasmtime::Result<T> + Send,
    ) -> Result<T, Error> {
        if self.dead {
            return Err(Error::Trap("the plugin is not running".into()));
        }
        if input {
            self.tank = self.limits.fuel.saturating_mul(TANK_CALLS);
        }
        let fuel = self.limits.fuel.min(self.tank);
        if fuel == 0 {
            self.dead = true;
            return Err(Error::OutOfFuel);
        }
        let time = self.opening.map_or(self.limits.deadline, |end| end.saturating_duration_since(Instant::now()));
        if time.is_zero() {
            self.dead = true;
            return Err(Error::TimedOut);
        }
        // Before the plugin runs: without it no deadline would pass.
        let ticked = Ticked::start(&self.engine)?;
        let store = &mut self.store;
        store.set_fuel(fuel).map_err(|e| Error::Load(e.to_string()))?;
        store.data_mut().wasi.renew(fuel);
        store.data_mut().wasi.output.clear();
        store.data_mut().wasi.dropped = 0;
        // What lifting the answer may allocate here, counted by wasmtime per string and element as
        // it copies them out, so an answer past it costs no more than this.
        store.set_hostcall_fuel(MAX_RESULT);
        let ticks = time.as_millis().div_ceil(TICK.as_millis()).max(1);
        store.set_epoch_deadline(u64::try_from(ticks).unwrap_or(u64::MAX));
        store.epoch_deadline_trap();
        let got = std::thread::scope(|s| {
            std::thread::Builder::new()
                .name("plugin-call".into())
                .stack_size(CALL_THREAD_STACK)
                .spawn_scoped(s, || f(&mut *store, ()))
                .map_err(|e| wasmtime::Error::msg(e.to_string()))?
                .join()
                .unwrap_or_else(|_| Err(wasmtime::Error::msg("the call panicked")))
        });
        drop(ticked);
        let left = store.get_fuel().unwrap_or(0);
        let w = &mut store.data_mut().wasi;
        let used = fuel.saturating_sub(left).saturating_add(w.spent).max(std::mem::take(&mut self.floor));
        self.usage = Usage {
            fuel: used,
            // Memories only grow, so what they hold now is the most they held.
            memory: 0,
            output: std::mem::take(&mut w.output),
            output_dropped: w.dropped,
        };
        self.usage.memory = self.store.data().memory_used;
        self.tank = self.tank.saturating_sub(used);
        got.map_err(|e| {
            self.dead = true;
            let e = fail(&self.store, e, starting);
            // The store ran dry, not the call: the session's cap, said as such.
            if e == Error::OutOfFuel && fuel < self.limits.fuel { Error::OutOfFuel } else { e }
        })
    }
}

/// What a failed call means: a cap passed, or a trap with its reason (`starting`: instantiation,
/// where a refused memory is an error, not a trap).
fn fail(store: &Store<State>, e: wasmtime::Error, starting: bool) -> Error {
    let trap = e.downcast_ref::<Trap>().copied();
    if trap == Some(Trap::OutOfFuel) {
        Error::OutOfFuel
    } else if trap == Some(Trap::Interrupt) {
        Error::TimedOut
    } else if trap == Some(Trap::HostcallFuelExhausted) {
        Error::Contract(vec![format!(
            "the answer, or what the plugin handed the host, is larger than {} MiB",
            MAX_RESULT >> 20
        )])
    // A refused growth, then the allocator's abort (or instantiation failing on it).
    } else if store.data().hit_memory && (trap == Some(Trap::UnreachableCodeReached) || starting && trap.is_none()) {
        Error::OutOfMemory
    } else {
        // The reason, not the wasm backtrace wasmtime puts before it, which the cut to 1 KiB
        // would keep: the trap's, or a host function's own error.
        let why = trap.map_or_else(|| e.root_cause().to_string(), |t| t.to_string());
        Error::Trap(content::plain_error(&why))
    }
}

/// The session resource a plugin's `open` made, as the calls name it.
pub(super) type Handle = ResourceAny;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_cap_holds_for_all_memories_together() {
        let mut s = State::new(Files::default(), 100, 0);
        assert!(s.memory_growing(0, 60, None).unwrap());
        // A second memory of the same size would pass a cap checked per memory.
        assert!(!s.memory_growing(0, 60, None).unwrap());
        assert!(s.hit_memory);
        assert!(s.memory_growing(60, 100, None).unwrap());
        assert!(!s.memory_growing(100, 101, None).unwrap());
        let mut t = State::new(Files::default(), 0, 0);
        assert!(t.table_growing(0, MAX_TABLE_ELEMENTS / 2, None).unwrap());
        assert!(
            !t.table_growing(0, MAX_TABLE_ELEMENTS / 2 + 1, None)
                .unwrap()
        );
    }
}
