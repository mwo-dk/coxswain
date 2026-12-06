//! The WebAssembly host (#1192): a plugin's component compiled by wasmtime (Cranelift), run
//! sealed for one call.
//!
//! The seal: the linker holds the contract's `host` interface and a sealed WASI 0.2 (`wasi`: no
//! folders, sockets, environment or real clock; stdout and stderr into a bounded buffer), so a
//! component built with another language's toolchain loads, and one that imports anything more
//! is refused when it is loaded. The only files a plugin reaches are the ones handed in,
//! read-only and by number. Each call gets a fresh
//! instance with its own memory cap and fuel; reads cost fuel by their size. Whatever comes back
//! is checked against the contract's limits (`content`) before anyone sees it.

use super::cache;
use super::content::{
    self, Board, Content, Field, Game, Picture, PictureFormat, Preview, Table, TreeNode,
};
use super::limits::MAX_READ;
use super::wasi::{self, Wasi};
use super::{Error, Limits, Usage};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, ResourceLimiter, Store, StoreContextMut, Trap};

mod bindings {
    wasmtime::component::bindgen!({ world: "plugin", path: "wit" });
}

use bindings::PluginPre;
use bindings::coxswain::plugin::types as w;

/// Fuel a `size` or `read` costs: a fixed part (a call costs as much time as about a thousand
/// plain instructions) and, for `read`, one per this many bytes read.
const READ_CALL_FUEL: u64 = 1000;
const BYTES_PER_FUEL: u64 = 8;
/// Core instances one call may make: a component holds its module and a few shims.
const MAX_INSTANCES: usize = 16;
/// Its tables (the module's function table, the shims') and their elements, all together.
const MAX_TABLES: usize = 8;
const MAX_TABLE_ELEMENTS: usize = 100_000;
/// One linear memory: a component's own module has one, its shims none.
const MAX_MEMORIES: usize = 1;
/// What Cranelift is handed at most: the `.wasm` file, and one function's code (Cranelift's time
/// grows about with the square of a function's size, so one huge function could hold a load for
/// minutes). In this process the caps stay tight; in the apps' child process, which is stopped
/// on a deadline (`cache::deadline`) and held to `cache::CHILD_MEMORY`, they make room for the
/// interpreters other languages' toolchains embed (#1216).
pub(super) struct Caps {
    pub wasm_bytes: usize,
    pub function_bytes: u64,
    /// Cranelift on every core.
    pub parallel: bool,
}
pub(super) const IN_PROCESS: Caps = Caps {
    wasm_bytes: 8 * 1024 * 1024,
    function_bytes: 128 * 1024,
    parallel: false,
};
/// Measured (#1216): componentize-py 0.25's smallest component is 18 MB with a 417 KiB function,
/// componentize-js's 12 MB with a 168 KiB one; each compiles in 3-5 s on every core.
pub(super) const CHILD: Caps = Caps {
    wasm_bytes: 64 * 1024 * 1024,
    function_bytes: 512 * 1024,
    parallel: true,
};
/// One function's locals, blocks, and locals times blocks at most. Cranelift's SSA building takes
/// memory of about locals times blocks (a function of 64 KiB holding 50,000 locals and a block
/// each few bytes took 3.5 GB), and its time grows with the square of the blocks (100,000 `if`s
/// in 500 KB took 69 s and 0.7 GB; 20,000 take 3 s and 0.13 GB). Measured largest (#1216):
/// componentize-py 271 locals, 3,112 blocks, 67,479 locals times blocks; componentize-js 118,
/// 5,352 and 200,600; TinyGo's sample 66, 378 and 24,948; the Rust sample 20, 154 and 3,080.
/// The same in both places.
const MAX_LOCALS: u64 = 4096;
const MAX_BLOCKS: u64 = 20_000;
const MAX_LOCALS_BY_BLOCKS: u64 = 2_000_000;
/// The deadline is counted in ticks of this.
const TICK: Duration = Duration::from_millis(100);
/// The plugin's stack, and the stack of the thread a call runs on: room for it and for
/// wasmtime's own frames, so a deep plugin traps instead of overflowing the thread.
const WASM_STACK: usize = 512 * 1024;
const CALL_THREAD_STACK: usize = 8 * 1024 * 1024;

/// A plugin compiled and linked, ready for calls.
pub struct Plugin {
    engine: Engine,
    pre: PluginPre<State>,
}

struct State {
    files: Vec<(File, u64)>,
    /// The cap on all memories together, and what they hold now.
    memory: usize,
    memory_used: usize,
    /// The memory cap refused a growth: what a trap after it means.
    hit_memory: bool,
    table_elements: usize,
    wasi: Wasi,
}

impl State {
    fn new(files: Vec<(File, u64)>, memory: usize, fuel: u64) -> State {
        State {
            files,
            memory,
            memory_used: 0,
            hit_memory: false,
            table_elements: 0,
            wasi: Wasi::new(fuel),
        }
    }
}

/// `used` after one of several things grows from `current` to `desired`, if that keeps the
/// total within `cap`.
fn grown(used: usize, current: usize, desired: usize, cap: usize) -> Option<usize> {
    used.checked_sub(current)?
        .checked_add(desired)
        .filter(|&t| t <= cap)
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
    linker.instance("coxswain:plugin/types@0.1.0")?;
    let mut host = linker.instance("coxswain:plugin/host@0.1.0")?;
    host.func_wrap(
        "size",
        |mut store: StoreContextMut<State>, (file,): (u32,)| {
            charge(&mut store, READ_CALL_FUEL)?;
            Ok((store.data().files.get(file as usize).map(|f| f.1),))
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
            let Some((f, size)) = store.data_mut().files.get_mut(file as usize) else {
                return Ok((None,));
            };
            if offset > *size {
                return Ok((None,));
            }
            // Never past the size the plugin was told, even when the file grows meanwhile.
            let take = u64::from(length).min(*size - offset);
            let mut buf = Vec::new();
            f.seek(SeekFrom::Start(offset))?;
            f.take(take).read_to_end(&mut buf)?;
            Ok((Some(buf),))
        },
    )?;
    wasi::link(&mut linker, |s| &mut s.wasi)?;
    Ok(linker)
}

/// What Cranelift is not handed: a function too large to compile in reasonable time, or strings
/// in an encoding other than UTF-8 (the contract's, and what the lifting budget counts).
pub(super) fn screen(wasm: &[u8], caps: &Caps) -> Result<(), String> {
    use wasmparser::{CanonicalFunction, CanonicalOption, Operator, Parser, Payload};
    for payload in Parser::new(0).parse_all(wasm) {
        match payload.map_err(|e| e.to_string())? {
            Payload::CodeSectionEntry(body) => {
                let size = body.range().end.saturating_sub(body.range().start);
                if size > caps.function_bytes {
                    return Err(format!(
                        "a function of {} KiB, at most {} KiB",
                        size / 1024,
                        caps.function_bytes / 1024
                    ));
                }
                let mut locals: u64 = 0;
                for l in body.get_locals_reader().map_err(|e| e.to_string())? {
                    locals += u64::from(l.map_err(|e| e.to_string())?.0);
                    if locals > MAX_LOCALS {
                        return Err(format!("a function of more than {MAX_LOCALS} locals"));
                    }
                }
                // Counted, never compiled: the work is linear in the function's size.
                let mut blocks: u64 = 1;
                let mut ops = body.get_operators_reader().map_err(|e| e.to_string())?;
                while !ops.eof() {
                    if matches!(
                        ops.read().map_err(|e| e.to_string())?,
                        Operator::Block { .. }
                            | Operator::Loop { .. }
                            | Operator::If { .. }
                            | Operator::Else
                            | Operator::TryTable { .. }
                    ) {
                        blocks += 1;
                        if blocks > MAX_BLOCKS {
                            return Err(format!("a function of more than {MAX_BLOCKS} blocks"));
                        }
                        if locals * blocks > MAX_LOCALS_BY_BLOCKS {
                            return Err(format!(
                                "a function of {locals} locals and more than {} blocks",
                                MAX_LOCALS_BY_BLOCKS / locals.max(1)
                            ));
                        }
                    }
                }
            }
            Payload::ComponentCanonicalSection(section) => {
                for f in section {
                    let options = match f.map_err(|e| e.to_string())? {
                        CanonicalFunction::Lift { options, .. }
                        | CanonicalFunction::Lower { options, .. } => options,
                        // The others that carry options are async only, refused while
                        // wasmtime's `component-model-async` stays out of the build.
                        _ => continue,
                    };
                    if options.iter().any(|o| {
                        matches!(o, CanonicalOption::UTF16 | CanonicalOption::CompactUTF16)
                    }) {
                        return Err("strings not in UTF-8".into());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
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
        .and_then(PluginPre::new)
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

/// Moves the engine's epoch on every tick until the plugin is dropped: what deadlines count.
fn tick(engine: &Engine) {
    let weak = engine.weak();
    let spawned = std::thread::Builder::new()
        .name("plugin-ticks".into())
        .spawn(move || {
            while let Some(engine) = weak.upgrade() {
                engine.increment_epoch();
                drop(engine);
                std::thread::sleep(TICK);
            }
        });
    // Without the thread no deadline passes; fuel still ends every call.
    drop(spawned);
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
        let Some(folder) = cache::folder() else {
            return Plugin::load(wasm, limits);
        };
        if wasm.len() > limits.wasm_bytes.min(CHILD.wasm_bytes) {
            return Err(Error::TooLarge);
        }
        let dir = cache::Dir::open(&folder, true).map_err(|e| {
            Error::Load(format!(
                "the plugin cache {} cannot be used: {e}",
                folder.display()
            ))
        })?;
        let engine = engine()?;
        let key = cache::Key::new(&engine, wasm);
        if let Some(p) = Plugin::from_cache(&engine, &dir, &key) {
            return p;
        }
        if let Some(e) = cache::failed(&key) {
            return Err(e);
        }
        // One compile per key: another load waits here, then finds the file.
        let _lock = cache::lock(&dir, &key);
        if let Some(p) = Plugin::from_cache(&engine, &dir, &key) {
            return p;
        }
        let got = match cache::compile_in_child(&dir, &key, wasm) {
            // Read twice: once more after a passing fault.
            Some(Ok(())) => Plugin::from_cache(&engine, &dir, &key)
                .or_else(|| Plugin::from_cache(&engine, &dir, &key))
                .unwrap_or_else(|| Err(Error::Load("the compiled plugin was not kept".into()))),
            Some(Err(e)) => Err(e),
            // No compiler registered (a library user, a test): compiled in this process, under
            // its tight caps, and kept.
            None => {
                if wasm.len() > IN_PROCESS.wasm_bytes {
                    return Err(Error::TooLarge);
                }
                let (_, body) = compile(wasm, &IN_PROCESS)?;
                // Not kept is no failure: it is compiled again next time.
                let _ = cache::write(&dir, &key, &body);
                let component = unsafe_deserialize(&engine, &body)?;
                return Plugin::linked(engine, &component);
            }
        };
        if let Err(e) = &got {
            cache::note_failed(&key, e);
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
            .and_then(PluginPre::new)
            .map_err(|e| load_error(format!("{e:#}")))?;
        tick(&engine);
        Ok(Plugin { engine, pre })
    }

    /// The preview of `files[0]`, its companions after it, for the manifest's read `kind`. Runs
    /// on a thread of its own with a known stack, so a deep plugin traps whatever the caller's
    /// stack holds.
    pub fn preview(&self, kind: &str, files: Vec<File>, limits: &Limits) -> Result<Preview, Error> {
        self.preview_measured(kind, files, limits).0
    }

    /// `preview`, and what the call used against its limits (`coxswain --plugin test`).
    pub fn preview_measured(
        &self,
        kind: &str,
        files: Vec<File>,
        limits: &Limits,
    ) -> (Result<Preview, Error>, Usage) {
        let mut usage = Usage::default();
        let got = std::thread::scope(|s| {
            std::thread::Builder::new()
                .name("plugin-call".into())
                .stack_size(CALL_THREAD_STACK)
                .spawn_scoped(s, || self.call(kind, files, limits, &mut usage))
                .map_err(|e| Error::Trap(e.to_string()))?
                .join()
                .unwrap_or_else(|_| Err(Error::Trap("the call panicked".into())))
        });
        (got, usage)
    }

    fn call(
        &self,
        kind: &str,
        files: Vec<File>,
        limits: &Limits,
        usage: &mut Usage,
    ) -> Result<Preview, Error> {
        let files = files
            .into_iter()
            .map(|f| {
                let meta = f.metadata()?;
                if !meta.is_file() {
                    return Err(std::io::Error::other("not a regular file"));
                }
                Ok((f, meta.len()))
            })
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| Error::Io(e.to_string()))?;
        let mut store = Store::new(&self.engine, State::new(files, limits.memory, limits.fuel));
        store.limiter(|s| s as &mut dyn ResourceLimiter);
        // What lifting the result may allocate here, counted by wasmtime per string and element
        // as it copies them out, so a result past it costs no more than this.
        store.set_hostcall_fuel(content::MAX_RESULT);
        store
            .set_fuel(limits.fuel)
            .map_err(|e| Error::Load(e.to_string()))?;
        let ticks = limits
            .deadline
            .as_millis()
            .div_ceil(TICK.as_millis())
            .max(1);
        store.set_epoch_deadline(u64::try_from(ticks).unwrap_or(u64::MAX));
        store.epoch_deadline_trap();
        let got = self.run(&mut store, kind);
        usage.fuel = limits.fuel.saturating_sub(store.get_fuel().unwrap_or(0));
        // Memories only grow, so what they hold at the end is the most they held.
        usage.memory = store.data().memory_used;
        let w = &mut store.data_mut().wasi;
        // WASI's calls count on their own budget (`wasi`), both shown as one.
        usage.fuel = usage.fuel.saturating_add(w.spent);
        usage.output = std::mem::take(&mut w.output);
        usage.output_dropped = w.dropped;
        got
    }

    fn run(&self, store: &mut Store<State>, kind: &str) -> Result<Preview, Error> {
        // `starting`: instantiation, where a refused memory is an error, not a trap.
        let fail = |store: &Store<State>, e: wasmtime::Error, starting: bool| {
            let trap = e.downcast_ref::<Trap>().copied();
            if trap == Some(Trap::OutOfFuel) {
                Error::OutOfFuel
            } else if trap == Some(Trap::Interrupt) {
                Error::TimedOut
            } else if trap == Some(Trap::HostcallFuelExhausted) {
                Error::Contract(vec![format!(
                    "the result, or what the plugin handed the host, is larger than {} MiB",
                    content::MAX_RESULT >> 20
                )])
            // A refused growth, then the allocator's abort (or instantiation failing on it).
            } else if store.data().hit_memory
                && (trap == Some(Trap::UnreachableCodeReached) || starting && trap.is_none())
            {
                Error::OutOfMemory
            } else {
                // The reason, not the wasm backtrace wasmtime puts before it, which the cut to
                // 1 KiB would keep: the trap's, or a host function's own error.
                let why = trap.map_or_else(|| e.root_cause().to_string(), |t| t.to_string());
                Error::Trap(content::plain_error(&why))
            }
        };
        let plugin = match self.pre.instantiate(&mut *store) {
            Ok(p) => p,
            Err(e) => return Err(fail(store, e, true)),
        };
        let got = plugin
            .coxswain_plugin_reader()
            .call_read_file(&mut *store, kind);
        let p = match got {
            Ok(Ok(p)) => p,
            Ok(Err(m)) => return Err(Error::Plugin(content::plain_error(&m))),
            Err(e) => return Err(fail(store, e, false)),
        };
        let p = preview(p);
        p.check().map_err(Error::Contract)?;
        Ok(p)
    }
}

fn preview(p: w::Preview) -> Preview {
    use w::Content as C;
    let board = |b: w::Board| Board {
        files: b.files,
        ranks: b.ranks,
        squares: b.squares,
    };

    let content = match p.content {
        C::Text(t) => Content::Text(t),
        C::Table(t) => Content::Table(Table {
            columns: t.columns,
            rows: t.rows,
            total: t.total,
        }),
        C::Tree(n) => Content::Tree(
            n.into_iter()
                .map(|n| TreeNode {
                    depth: n.depth,
                    label: n.label,
                    detail: n.detail,
                })
                .collect(),
        ),
        C::Picture(p) => Content::Picture(Picture {
            format: match p.format {
                w::PictureFormat::Png => PictureFormat::Png,
                w::PictureFormat::Svg => PictureFormat::Svg,
            },
            data: p.data,
            alt: p.alt,
        }),
        C::Game(g) => Content::Game(Game {
            fields: g
                .fields
                .into_iter()
                .map(|f| Field {
                    name: f.name,
                    value: f.value,
                })
                .collect(),
            pieces: g.pieces,
            moves: g.moves,
            positions: g.positions.into_iter().map(board).collect(),
        }),
    };
    Preview {
        title: p.title,
        text: p.text,
        content,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_cap_holds_for_all_memories_together() {
        let mut s = State::new(Vec::new(), 100, 0);
        assert!(s.memory_growing(0, 60, None).unwrap());
        // A second memory of the same size would pass a cap checked per memory.
        assert!(!s.memory_growing(0, 60, None).unwrap());
        assert!(s.hit_memory);
        assert!(s.memory_growing(60, 100, None).unwrap());
        assert!(!s.memory_growing(100, 101, None).unwrap());
        let mut t = State::new(Vec::new(), 0, 0);
        assert!(t.table_growing(0, MAX_TABLE_ELEMENTS / 2, None).unwrap());
        assert!(
            !t.table_growing(0, MAX_TABLE_ELEMENTS / 2 + 1, None)
                .unwrap()
        );
    }
}
