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
use super::limits::{MAX_READ, MAX_RESULT};
use super::wasi::{self, Wasi};
use super::{Error, Limits, Usage};
use crate::preview::Files;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use wasmtime::component::{Component, ComponentExportIndex, Linker, ResourceAny, TypedFunc};
use wasmtime::{Config, Engine, ResourceLimiter, Store, StoreContextMut, Trap, UpdateDeadline};

pub(super) mod bindings {
    // The serde derives carry the same types over a separate program's pipes (`program`): its
    // JSON is these types' serde form, so it cannot drift from the `.wit`.
    // Marks are flags, which take no derives: their serde form is below.
    wasmtime::component::bindgen!({ world: "previewer", path: "wit", additional_derives: [serde::Serialize, serde::Deserialize] });

    pub mod marks {
        use super::coxswain::preview::types::Marks;

        const NAMES: [(&str, Marks); 6] = [
            ("Selected", Marks::SELECTED),
            ("Target", Marks::TARGET),
            ("Last", Marks::LAST),
            ("Alert", Marks::ALERT),
            ("Hit", Marks::HIT),
            ("Pickable", Marks::PICKABLE),
        ];

        /// The names of the marks set, as a list.
        impl serde::Serialize for Marks {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_seq(NAMES.iter().filter(|(_, m)| self.contains(*m)).map(|(n, _)| n))
            }
        }

        impl<'de> serde::Deserialize<'de> for Marks {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Marks, D::Error> {
                let names: Vec<std::borrow::Cow<'de, str>> = serde::Deserialize::deserialize(d)?;
                names.iter().try_fold(Marks::empty(), |all, n| {
                    NAMES.iter().find(|(name, _)| name == n).map(|(_, m)| all | *m).ok_or_else(|| serde::de::Error::custom(format!("no mark {n}")))
                })
            }
        }
    }
}

use bindings::{Previewer, PreviewerPre};

/// The optional `parallel` interface (`wit/parallel.wit`, #1202): not in the world Coxswain
/// binds, so a plugin without it loads, and looked up by name.
const PARALLEL: &str = "coxswain:preview/parallel@0.2.0";
type Split = TypedFunc<(String, u32), (Result<Vec<(u64, u64)>, String>,)>;
type Work = TypedFunc<(String, u64, u64, u64), (Result<(String, Option<u64>), String>,)>;
/// A `parallel` call's answer: none when not exported, else the call's outcome and the plugin's.
pub(super) type Parallel<T> = Option<Result<Result<T, String>, Error>>;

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
    /// Blocks and branches in all the file's functions together, when nothing else bounds the
    /// compile's time (in this process: no deadline, no memory limit).
    pub file_blocks: Option<u64>,
}
pub(super) const IN_PROCESS: Caps = Caps {
    wasm_bytes: 8 * 1024 * 1024,
    function_bytes: 128 * 1024,
    parallel: false,
    // Two functions at the per-function cap: 32,000 `br_if`s each took 5 s on one thread (three
    // 15.5 s, 0.22 GB). The TinyGo sample has 13,528, the Rust sample 3,090.
    file_blocks: Some(64_000),
};
/// Measured (#1216): componentize-py 0.25's smallest component is 18 MB with a 417 KiB function,
/// componentize-js's 12 MB with a 168 KiB one; each compiles in 3-5 s on every core.
pub(super) const CHILD: Caps = Caps {
    wasm_bytes: 64 * 1024 * 1024,
    function_bytes: 512 * 1024,
    parallel: true,
    // Bounded by the deadline and the memory limit instead: componentize-py has 419,715,
    // componentize-js 502,725.
    file_blocks: None,
};
/// What Cranelift's cost for one function depends on, at most (#1216, measured on a release
/// build, 8 threads; `docs/plugins/security.md` has the table):
/// - variables: parameters, locals, and the most values its operand stack holds at once;
/// - blocks and branches: every block, `else`, branch, `br_table` target and return, and what
///   wasmtime makes several blocks of weighted (`edges`; plain calls cost little: 64,000 took
///   0.9 s); time grows with their square (20,000 `if`s 3.2 s, 32,000 8 s,
///   64,000 26 s, 125,000 `br_if`s 125 s);
/// - variables times blocks, the memory of SSA building when values live across blocks (62
///   locals read after 32,000 `if`s: 0.37 GB; eight such functions at once 2.8 GB);
/// - blocks that take or give values, and those values added up, each far dearer than a plain
///   block (16,000 `if`s with a result: 1.6 GB; 4,000: 0.12 GB).
///
/// Largest in real components: componentize-py 280 variables, 16,299 blocks, 246,240 variables
/// times blocks, 1 block with values; componentize-js 186, 9,795, 780,084, 1,254 carrying
/// 1,254 values; TinyGo's sample 117, 636, 66,780, 8; the Rust sample 28, 401, 11,228, 0. The
/// same in both places.
pub(super) const MAX_VARIABLES: u64 = 4_096;
pub(super) const MAX_BLOCKS: u64 = 32_000;
pub(super) const MAX_VARIABLES_BY_BLOCKS: u64 = 2_000_000;
pub(super) const MAX_TYPED_BLOCKS: u64 = 4_000;
pub(super) const MAX_CARRIED: u64 = 20_000;
/// The deadline and a Stop are looked at once a tick of this.
const TICK: Duration = Duration::from_millis(100);
/// The plugin's stack, and the stack of the thread a call runs on: room for it and for
/// wasmtime's own frames, so a deep plugin traps instead of overflowing the thread.
const WASM_STACK: usize = 512 * 1024;
const CALL_THREAD_STACK: usize = 8 * 1024 * 1024;

/// A plugin compiled and linked, ready for calls.
pub struct Plugin {
    engine: Engine,
    pre: PreviewerPre<State>,
    /// `parallel`'s `split` and `work`, when the component exports them.
    parallel: Option<(ComponentExportIndex, ComponentExportIndex)>,
}

pub(super) struct State {
    /// The files handed in, by number; each opened at its first `size` or `read`, and its size
    /// then is the most ever read of it.
    files: Files,
    open: Vec<Option<(crate::preview::Reader, u64)>>,
    /// The cap on all memories together, and what they hold now.
    memory: usize,
    memory_used: usize,
    /// The memory cap refused a growth: what a trap after it means.
    hit_memory: bool,
    table_elements: usize,
    wasi: Wasi,
    /// When this call must end: looked at on every tick, so the time a host call blocked counts.
    end: Instant,
    /// Each read waits this long first, for a test of a slow disk.
    #[cfg(test)]
    read_delay: Duration,
    /// The reads made so far.
    #[cfg(test)]
    reads: u32,
    /// Set from outside (a Stop, another part that failed): the call ends at its next tick.
    stops: Vec<Arc<AtomicBool>>,
}

impl State {
    fn new(files: Files, memory: usize, fuel: u64) -> State {
        State {
            files,
            open: Vec::new(),
            memory,
            memory_used: 0,
            hit_memory: false,
            table_elements: 0,
            wasi: Wasi::new(fuel),
            end: Instant::now(),
            #[cfg(test)]
            read_delay: Duration::ZERO,
            #[cfg(test)]
            reads: 0,
            stops: Vec::new(),
        }
    }
}

impl State {
    fn stopped(&self) -> bool {
        self.stops.iter().any(|f| f.load(Ordering::Relaxed))
    }

    /// File `n`, opened at its first use as the apps open it (`Files::open`: file 0 as shown,
    /// the others without following a link), a plain file only. None when there is no such file
    /// or it cannot be read.
    fn file(&mut self, n: u32) -> Option<&mut (crate::preview::Reader, u64)> {
        let i = n as usize;
        if i >= self.open.len() {
            if n >= self.files.len() {
                return None;
            }
            self.open.resize_with(i + 1, || None);
        }
        if self.open[i].is_none() {
            let f = self.files.open(n).ok()?;
            let meta = f.metadata().ok().filter(|m| m.is_file())?;
            self.open[i] = Some((f, meta.len()));
        }
        self.open[i].as_mut()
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
    linker.instance("coxswain:preview/types@0.2.0")?;
    let mut host = linker.instance("coxswain:preview/host@0.2.0")?;
    host.func_wrap(
        "size",
        |mut store: StoreContextMut<State>, (file,): (u32,)| {
            charge(&mut store, READ_CALL_FUEL)?;
            Ok((store.data_mut().file(file).map(|f| f.1),))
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
            #[cfg(test)]
            {
                store.data_mut().reads += 1;
                std::thread::sleep(store.data().read_delay);
            }
            let Some((f, size)) = store.data_mut().file(file) else {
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
/// One function's shape, as `screen` counts it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    pub bytes: u64,
    pub variables: u64,
    pub blocks: u64,
    /// Blocks that take or give values (a result, or a function type), and those values added
    /// up: each costs Cranelift far more than a plain block.
    pub typed: u64,
    pub carried: u64,
}

/// The blocks and edges an instruction adds to a function's graph.
fn edges(op: &wasmparser::Operator) -> u64 {
    use wasmparser::Operator as O;
    match op {
        O::BrTable { targets } => u64::from(targets.len()) + 1,
        O::Block { .. }
        | O::Loop { .. }
        | O::If { .. }
        | O::Else
        | O::Try { .. }
        | O::TryTable { .. }
        | O::Catch { .. }
        | O::CatchAll
        | O::Delegate { .. }
        | O::Br { .. }
        | O::BrIf { .. }
        | O::BrOnNull { .. }
        | O::BrOnNonNull { .. }
        | O::BrOnCast { .. }
        | O::BrOnCastFail { .. }
        | O::Return
        | O::ReturnCall { .. }
        | O::Throw { .. }
        | O::ThrowRef
        | O::Rethrow { .. }
        | O::Unreachable
        | O::TableSet { .. }
        | O::MemoryGrow { .. } => 1,
        O::TableFill { .. } => 2,
        // wasmtime makes several blocks of each (a table's lazy start, a signature check):
        // 25,000 in one function took as long or as much memory as 2-5 times as many `if`s.
        O::CallIndirect { .. }
        | O::ReturnCallIndirect { .. }
        | O::CallRef { .. }
        | O::ReturnCallRef { .. }
        | O::TableGet { .. }
        | O::TableGrow { .. }
        | O::TableInit { .. } => 4,
        O::TableCopy { .. } => 6,
        _ => 0,
    }
}

/// Walks every function of `wasm` (the component's modules too), validating each as it goes so
/// its operand stack is known, and hands `each` the shape so far after every instruction; `each`
/// stops the walk with its reason. Linear in the size: nothing is compiled.
pub(super) fn walk(
    wasm: &[u8],
    mut each: impl FnMut(&Shape) -> Result<(), String>,
) -> Result<(), String> {
    use wasmparser::{BlockType as B, Operator as O};
    use wasmparser::{
        CanonicalFunction, CanonicalOption, FuncValidatorAllocations, Parser, Payload,
        ValidPayload, Validator, WasmFeatures, WasmModuleResources,
    };
    let e = |e: wasmparser::BinaryReaderError| e.to_string();
    // Every proposal: this only counts, and wasmtime refuses what it does not take afterwards.
    let mut validator = Validator::new_with_features(WasmFeatures::all());
    let mut allocs = FuncValidatorAllocations::default();
    for payload in Parser::new(0).parse_all(wasm) {
        let payload = payload.map_err(e)?;
        if let Payload::ComponentCanonicalSection(section) = &payload {
            for f in section.clone() {
                let options = match f.map_err(e)? {
                    CanonicalFunction::Lift { options, .. }
                    | CanonicalFunction::Lower { options, .. } => options,
                    // The others that carry options are async only, refused while wasmtime's
                    // `component-model-async` stays out of the build.
                    _ => continue,
                };
                if options
                    .iter()
                    .any(|o| matches!(o, CanonicalOption::UTF16 | CanonicalOption::CompactUTF16))
                {
                    return Err("strings not in UTF-8".into());
                }
            }
        }
        let ValidPayload::Func(func, body) = validator.payload(&payload).map_err(e)? else {
            continue;
        };
        let mut shape = Shape {
            bytes: body.range().end.saturating_sub(body.range().start),
            ..Shape::default()
        };
        each(&shape)?;
        let mut v = func.into_validator(std::mem::take(&mut allocs));
        v.read_locals(&mut body.get_binary_reader()).map_err(e)?;
        let declared = u64::from(v.len_locals());
        shape.variables = declared;
        shape.blocks = 1;
        each(&shape)?;
        let mut ops = body.get_operators_reader().map_err(e)?;
        while !ops.eof() {
            let (op, at) = ops.read_with_offset().map_err(e)?;
            let n = edges(&op);
            shape.blocks += n;
            v.op(at, &op).map_err(e)?;
            let ty = match &op {
                O::Block { blockty }
                | O::Loop { blockty }
                | O::If { blockty }
                | O::Try { blockty } => Some(*blockty),
                O::TryTable { try_table } => Some(try_table.ty),
                _ => None,
            };
            // Read after `op` validated it, so a function type's index is known to be one.
            let carried = match ty {
                Some(B::Type(_)) => 1,
                Some(B::FuncType(i)) => v.resources().sub_type_at(i).map_or(0, |t| {
                    let f = t.unwrap_func();
                    (f.params().len() + f.results().len()) as u64
                }),
                _ => 0,
            };
            if carried > 0 {
                shape.typed += 1;
                shape.carried += carried;
            }
            shape.variables = shape
                .variables
                .max(declared + u64::from(v.operand_stack_height()));
            each(&shape)?;
        }
        allocs = v.into_allocations();
    }
    Ok(())
}

/// What Cranelift is not handed: a function past `caps` or the counts above, or strings in an
/// encoding other than UTF-8 (the contract's, and what the lifting budget counts).
pub(super) fn screen(wasm: &[u8], caps: &Caps) -> Result<(), String> {
    // The blocks of the functions before this one, and of this one so far (a function's walk
    // starts at 0 blocks).
    let (mut before, mut this) = (0u64, 0u64);
    walk(wasm, |s| {
        if s.blocks == 0 {
            before += this;
        }
        this = s.blocks;
        if s.bytes > caps.function_bytes {
            Err(format!(
                "a function of {} KiB, at most {} KiB",
                s.bytes / 1024,
                caps.function_bytes / 1024
            ))
        } else if s.variables > MAX_VARIABLES {
            Err(format!(
                "a function of more than {MAX_VARIABLES} variables (parameters, locals and values on its stack)"
            ))
        } else if s.blocks > MAX_BLOCKS {
            Err(format!(
                "a function of more than {MAX_BLOCKS} blocks and branches"
            ))
        } else if s.typed > MAX_TYPED_BLOCKS || s.carried > MAX_CARRIED {
            Err(format!(
                "a function of more than {MAX_TYPED_BLOCKS} blocks taking or giving values, or more than {MAX_CARRIED} such values"
            ))
        } else if s.variables * s.blocks > MAX_VARIABLES_BY_BLOCKS {
            Err(format!(
                "a function of {} variables and more than {} blocks and branches",
                s.variables,
                MAX_VARIABLES_BY_BLOCKS / s.variables.max(1)
            ))
        } else if let Some(most) = caps.file_blocks.filter(|m| before + this > *m) {
            Err(format!(
                "more than {most} blocks and branches in all, compiled here"
            ))
        } else {
            Ok(())
        }
    })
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
        let parallel = component.get_export_index(None, PARALLEL).and_then(|i| Some((component.get_export_index(Some(&i), "split")?, component.get_export_index(Some(&i), "work")?)));
        Ok(Plugin { engine, pre, parallel })
    }

    /// `load` under the caps of the child that compiles at install (a componentize-js or
    /// componentize-py component is past this process's), for tests, which register no compiler.
    #[cfg(test)]
    pub(super) fn load_as_child(wasm: &[u8]) -> Result<Plugin, Error> {
        let (engine, body) = compile(wasm, &CHILD)?;
        let component = unsafe_deserialize(&engine, &body)?;
        Plugin::linked(engine, &component)
    }

    /// Whether it exports `parallel` (`wit/parallel.wit`): Find and Ask read it on threads.
    pub fn parallel(&self) -> bool {
        self.parallel.is_some()
    }

    /// Its calls in flight now, as the ticker counts them.
    #[cfg(test)]
    pub(super) fn calls_in_flight(&self) -> usize {
        ticking().0.iter().filter(|e| Engine::same(e, &self.engine)).count()
    }

}

/// The calls' worth of fuel a session holds: each event the user makes (not a tick, not a
/// fetch, which a redraw makes too) fills it up again, so normal use never empties it; a plugin
/// busy for ever on ticks or fetches does (`docs/plugins/interactive.md`, "Sessions and caps").
pub(super) const TANK_CALLS: u64 = 100;

/// One running instance of a plugin: a preview session's, or a text session's for Find and Ask.
/// Its memory lives while it does; each call gets its fuel, its deadline and its answer's budget.
pub(super) struct Instance {
    engine: Engine,
    store: Store<State>,
    previewer: Option<Previewer>,
    parallel: Option<(Split, Work)>,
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
        self.instance_stopped(files, limits, &[])
    }

    /// `instance`, ended by any of `stops` from its start on.
    pub(super) fn instance_stopped(&self, files: Files, limits: &Limits, stops: &[Arc<AtomicBool>]) -> Result<Instance, Error> {
        let mut state = State::new(files, limits.memory, limits.fuel);
        state.stops = stops.to_vec();
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| s as &mut dyn ResourceLimiter);
        // Each tick: the deadline and a Stop looked at.
        store.epoch_deadline_callback(|s| {
            let s = s.data();
            Ok(if s.stopped() || Instant::now() >= s.end { UpdateDeadline::Interrupt } else { UpdateDeadline::Continue(1) })
        });
        let mut i = Instance {
            engine: self.engine.clone(),
            store,
            previewer: None,
            parallel: None,
            limits: limits.clone(),
            tank: limits.fuel.saturating_mul(TANK_CALLS),
            usage: Usage::default(),
            dead: false,
            floor: 0,
            opening: Some(Instant::now() + limits.deadline),
        };
        let (pre, parallel) = (self.pre.clone(), self.parallel);
        let (p, par) = i.run(true, true, move |store, _| {
            let inst = pre.instance_pre().instantiate(&mut *store)?;
            let p = Previewer::new(&mut *store, &inst)?;
            // Exports of those names with other types are refused like a missing contract part.
            let par = parallel.map(|(s, w)| Ok::<_, wasmtime::Error>((inst.get_typed_func(&mut *store, s)?, inst.get_typed_func(&mut *store, w)?))).transpose()?;
            Ok((p, par))
        })?;
        i.previewer = Some(p);
        i.parallel = par;
        Ok(i)
    }
}

impl Instance {
    /// The next call takes at least a twentieth of a call's fuel from the store: a call no user
    /// asked for (a tick, a frame's message) that answers cheaply still empties it in time.
    pub(super) fn floor(&mut self) {
        self.floor = self.limits.fuel / 20;
    }

    /// `parallel::split`: none when the plugin does not export it.
    pub(super) fn split(&mut self, kind: &str, parts: u32) -> Parallel<Vec<(u64, u64)>> {
        let (f, _) = self.parallel?;
        let kind = kind.to_string();
        Some(self.run(false, false, move |store, _| f.call(store, (kind, parts)).map(|(r,)| r)))
    }

    /// `parallel::work` on the chunk `offset`, `length` from `cursor`.
    pub(super) fn work(&mut self, kind: &str, offset: u64, length: u64, cursor: u64) -> Parallel<(String, Option<u64>)> {
        let (_, f) = self.parallel?;
        let kind = kind.to_string();
        Some(self.run(false, false, move |store, _| f.call(store, (kind, offset, length, cursor)).map(|(r,)| r)))
    }

    /// Each read waits `d` first, as on a slow disk.
    #[cfg(test)]
    pub(super) fn slow_reads(&mut self, d: Duration) {
        self.store.data_mut().read_delay = d;
    }

    /// The reads made so far.
    #[cfg(test)]
    pub(super) fn reads(&self) -> u32 {
        self.store.data().reads
    }

    /// The fuel left in the store, to share one store among several instances.
    pub(super) fn tank(&mut self, fuel: u64) {
        self.tank = fuel;
    }

    /// The fuel left in the store.
    pub(super) fn tank_left(&self) -> u64 {
        self.tank
    }

    /// `fuel` taken from the session's store for host work the plugin asked for (drawing its
    /// SVG), which only the user's input fills up again; false, and nothing taken, when the
    /// store holds less.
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
        // Stopped: no call starts, said as a deadline passed (the caller knows its Stop).
        if self.store.data().stopped() {
            self.dead = true;
            return Err(Error::TimedOut);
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
        store.data_mut().end = Instant::now() + time;
        store.set_epoch_deadline(1);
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
