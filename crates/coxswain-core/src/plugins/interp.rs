//! The wasmi engine (#1198): a plugin's component run in wasmi, an interpreter in pure Rust, on
//! OpenBSD and NetBSD, where wasmtime does not build or run (#863's spike). The same contract,
//! seal and limits as `wasm` (wasmtime), so a plugin behaves alike on every system:
//!
//! - wasmi runs core modules only, so the component is taken apart here: its core modules,
//!   instances, aliases and canonical functions are replayed into one store, and every value
//!   crosses through `cabi`, the canonical ABI by hand. A component of a shape this does not
//!   take (a start function at the component level, values, async, an encoding other than
//!   UTF-8, a component nested in any way but wit-component's shim) is refused when it loads.
//! - What it may import is what wasmtime's linker gives: the contract's `host` and the sealed
//!   WASI (`wasi_interp`); the contract's exports are checked against its types when it loads.
//! - Fuel is wasmi's own; the store holds a slice of it at a time, and between slices the
//!   deadline is looked at, so a call stops at its deadline as with wasmtime's epochs. Memory,
//!   tables and instances are capped by the same `ResourceLimiter` counts; the stack by wasmi's
//!   own limit; what is lifted by the same budget (`limits::MAX_RESULT`).
//! - Nothing is compiled ahead: wasmi translates each function as it is first called, so there
//!   is no cache of compiled code, and no child process.

use super::cabi::{self, Fault, Guest, Handles, Lift, Ty, Val};
use super::engine::*;
use super::handed::Handed;
use super::limits::{MAX_READ, MAX_RESULT};
use super::screen::{self, Caps};
use super::types::{self as w, Abi};
use super::wasi_interp::{self, Wasi};
use super::{Error, Limits, Usage, content};
use crate::preview::Files;
use std::collections::HashMap;
use wasmparser::component_types::ComponentFuncTypeId;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wasmi::{AsContext, AsContextMut, Caller, Engine, Extern, Func, FuncType, Memory, Module, ResumableCall, Store, TrapCode, Val as W, ValType};
use wasmparser::component_types::{AliasableResourceId, ComponentAnyTypeId, ComponentDefinedType as D, ComponentEntityType, ComponentValType, ResourceId};
use wasmparser::types::TypesRef;
use wasmparser::PrimitiveValType as P;

const HOST: &str = "coxswain:preview/host@0.2.0";
const TYPES: &str = "coxswain:preview/types@0.2.0";
const PREVIEW: &str = "coxswain:preview/preview@0.2.0";
/// The contract's exports, in the order `Instance` names them.
const EXPORTS: [&str; 7] = [
    "[static]session.open",
    "[static]session.open-text",
    "[method]session.event",
    "[method]session.fetch",
    "[method]session.text",
    "[method]session.proposed",
    "[method]session.decided",
];
const OPEN: usize = 0;
const OPEN_TEXT: usize = 1;
const EVENT: usize = 2;
const FETCH: usize = 3;
const TEXT: usize = 4;
const PROPOSED: usize = 5;
const DECIDED: usize = 6;
/// Calls into the plugin under way at once: the contract's call, and in it one the host makes
/// (`cabi_realloc` for an answer, a destructor). Each holds frames on the thread's stack.
const MAX_NESTED: u32 = 4;
/// Calls within each other in the plugin: more than wasmtime's 512 KiB stack holds of small
/// frames, so a recursive plugin that runs there runs here.
const MAX_DEPTH: usize = 20_000;
/// What a module's start function is exported as, so that it runs as any call does.
const START: &str = "coxswain:start";
/// Fuel the store holds at once: the deadline and the Stops are looked at each time it runs out,
/// at most tens of milliseconds apart. In wasmi's own fuel, which is never less than the operators
/// run that do work (`nop`, `drop`, `block`, `end` and the like cost nothing), so at most a million
/// of those run between two looks.
const SLICE: u64 = 1_000_000;
/// wasmi's fuel for one of the contract's. wasmi charges a block's operators when control enters
/// it, a loop's whole body at each turn, every arm of a `br_table` in it included: an
/// interpreter's dispatch loop (the JavaScript sample's StarlingMonkey) pays about 115 times what
/// it runs, which wasmtime counts. So a call gets this many times its fuel in wasmi's, and its
/// use is told back divided by it: the interpreter's then counts close to wasmtime's, a plain
/// plugin's less (its loop runs up to this many times its fuel before it runs out, and the
/// deadline and Stop bound its time as before). Host calls cost the same as with wasmtime.
pub(super) const SCALE: u64 = 128;
/// The canonical ABI's most flat parameters and results before they go through memory.
const MAX_FLAT_PARAMS: usize = 16;

/// Why a call stopped, as the host's own error inside wasmi.
#[derive(Debug)]
enum Halt {
    OutOfFuel,
    TimedOut,
    /// More than `MAX_RESULT` lifted.
    Budget,
    Trap(String),
}

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Halt::OutOfFuel => write!(f, "out of fuel"),
            Halt::TimedOut => write!(f, "past the deadline"),
            Halt::Budget => write!(f, "past the lifting budget"),
            Halt::Trap(m) => write!(f, "{m}"),
        }
    }
}

impl wasmi::errors::HostError for Halt {}

fn halt(h: Halt) -> wasmi::Error {
    wasmi::Error::host(h)
}

fn fault(f: Fault) -> wasmi::Error {
    match f {
        Fault::Trap(m) => halt(Halt::Trap(m)),
        Fault::Budget => halt(Halt::Budget),
        Fault::Guest(e) => e,
    }
}

fn load_error(e: impl std::fmt::Display) -> Error {
    Error::Load(content::plain_error(&e.to_string()))
}

#[derive(Clone, Debug, PartialEq)]
struct Sig {
    params: Vec<Ty>,
    result: Option<Ty>,
}

impl Sig {
    fn flat_params(&self) -> usize {
        self.params.iter().map(Ty::flat_len).sum()
    }
    fn flat_result(&self) -> usize {
        self.result.as_ref().map_or(0, Ty::flat_len)
    }
}

#[derive(Clone, Copy, Default)]
struct Opts {
    memory: Option<u32>,
    realloc: Option<u32>,
    post: Option<u32>,
}

#[derive(Clone)]
enum HostFn {
    Size,
    Read,
    /// A WASI function: its interface without the version, its name.
    Wasi(Arc<str>, Arc<str>),
    /// A WASI function the sealed WASI does not answer (`wasi_interp::expected` has no type for
    /// it): it traps before anything the plugin passed is read.
    Gone,
}

#[derive(Clone)]
enum CompFunc {
    Host(HostFn, Arc<Sig>),
    Lift(u32, Arc<Sig>, Opts),
}

enum CoreFunc {
    Export(u32, String),
    Lower(u32, Opts),
    New(u32),
    Drop(u32),
    Rep(u32),
}

#[derive(Clone, Copy)]
enum Item {
    Func(u32),
    Memory(u32),
    Table(u32),
    Global(u32),
}

enum CoreInst {
    Module(u32, HashMap<String, u32>),
    Bag(HashMap<String, Item>),
}

#[derive(Clone)]
enum CompInst {
    Import(String),
    /// What an instance gives: its functions by name.
    Made(HashMap<String, u32>),
}

/// A resource type of the component's: one it defines (`session`) or one WASI gives.
struct Res {
    local: bool,
    dtor: Option<u32>,
}

/// A component taken apart, ready to be put together in a store for each session.
struct Plan {
    /// Each core module, and whether it has a start function (exported as `START`).
    modules: Vec<(Module, bool)>,
    insts: Vec<CoreInst>,
    funcs: Vec<CoreFunc>,
    memories: Vec<(u32, String)>,
    tables: Vec<(u32, String)>,
    globals: Vec<(u32, String)>,
    comp: Vec<CompFunc>,
    /// The component functions of `EXPORTS`, then `parallel`'s `split` and `work` and
    /// `switching`'s `switched`, each when it exports them.
    exports: Vec<u32>,
    /// Where `split` (and `work` after it) is in `exports`, when exported.
    parallel: Option<usize>,
    /// Where `switched` is in `exports`, when exported.
    switched: Option<usize>,
    res: Vec<Res>,
}

/// A plugin loaded, ready for instances.
pub(super) struct Plugin {
    engine: Engine,
    plan: Arc<Plan>,
    /// Calls under way in all its instances, as the tests count them.
    #[cfg(test)]
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
}

fn engine() -> Engine {
    let mut c = wasmi::Config::default();
    c.consume_fuel(true).wasm_multi_memory(false).wasm_custom_page_sizes(false).wasm_wide_arithmetic(false);
    // Translated in full when it loads, as wasmtime compiles it: a call's fuel is its own work
    // alone, never the translation of what it reaches first.
    c.compilation_mode(wasmi::CompilationMode::Eager);
    // A deep plugin traps on wasmi's own stack, never the thread's: the same 512 KiB as
    // wasmtime's, and wasmi's own limit on how deep its calls go.
    c.set_max_stack_height(WASM_STACK);
    // wasmi keeps its frames on the heap, held by the stack height above: as many calls deep as
    // wasmtime's stack takes, not wasmi's 1,000.
    c.set_max_recursion_depth(MAX_DEPTH);
    Engine::new(&c)
}

impl Plugin {
    /// Loads a component under `caps`: screened as for wasmtime, validated, taken apart and
    /// checked against the contract. Refused here, as by wasmtime's linker: a file that is no
    /// component, imports anything but the contract and the sealed WASI, or lacks an export of
    /// the contract's type.
    pub(super) fn load(wasm: &[u8], caps: &Caps) -> Result<Plugin, Error> {
        if wasm.len() > caps.wasm_bytes {
            return Err(Error::TooLarge);
        }
        screen::screen(wasm, caps).map_err(load_error)?;
        if !wasmparser::Parser::is_component(wasm) {
            return Err(load_error("not a component"));
        }
        let types = wasmparser::Validator::new().validate_all(wasm).map_err(load_error)?;
        let engine = engine();
        let plan = Reader::new(&engine, types.as_ref()).read(wasm).map_err(load_error)?;
        Ok(Plugin {
            engine,
            plan: Arc::new(plan),
            #[cfg(test)]
            in_flight: Arc::default(),
        })
    }
}

/// Reads a component into a `Plan`, following its index spaces as the validator does.
struct Reader<'a> {
    engine: &'a Engine,
    t: TypesRef<'a>,
    plan: Plan,
    comp_insts: Vec<CompInst>,
    components: Vec<std::ops::Range<usize>>,
    /// Component types so far, to find each resource a type section defines.
    types: u32,
    res: HashMap<ResourceId, u32>,
    /// Each function type's signature, made once however many functions have it.
    sigs: std::cell::RefCell<HashMap<ComponentFuncTypeId, Arc<Sig>>>,
    /// The types made for the signature being made (`MAX_TYPE_NODES`).
    nodes: std::cell::Cell<usize>,
    /// How deep in a type `ty` is now (`MAX_TYPE_DEPTH`).
    depth: std::cell::Cell<usize>,
}

/// The most types one function's signature may hold, nested ones counted: the contract's and
/// WASI's hold a few hundred, and a few bytes of nested tuples can name millions.
const MAX_TYPE_NODES: usize = 20_000;
/// The most types one type may hold within each other, wasmtime's limit: what lifts, lowers,
/// lays out and checks a value walks it as deep, on the host's stack.
const MAX_TYPE_DEPTH: usize = 100;

impl<'a> Reader<'a> {
    fn new(engine: &'a Engine, t: TypesRef<'a>) -> Reader<'a> {
        Reader {
            engine,
            t,
            plan: Plan { modules: vec![], insts: vec![], funcs: vec![], memories: vec![], tables: vec![], globals: vec![], comp: vec![], exports: vec![], parallel: None, switched: None, res: vec![] },
            comp_insts: vec![],
            components: vec![],
            types: 0,
            res: HashMap::new(),
            sigs: Default::default(),
            nodes: Default::default(),
            depth: Default::default(),
        }
    }

    fn resource(&mut self, id: ResourceId, local: bool, dtor: Option<u32>) -> u32 {
        if let Some(&r) = self.res.get(&id) {
            return r;
        }
        self.plan.res.push(Res { local, dtor });
        let r = self.plan.res.len() as u32 - 1;
        self.res.insert(id, r);
        r
    }

    fn resource_of_type(&mut self, index: u32) -> Result<u32, String> {
        match self.t.component_any_type_at(index) {
            ComponentAnyTypeId::Resource(a) => self.res.get(&a.resource()).copied().ok_or_else(|| "a resource not yet defined".into()),
            _ => Err("not a resource".into()),
        }
    }

    fn ty(&self, v: &ComponentValType) -> Result<Ty, String> {
        self.nodes.set(self.nodes.get() + 1);
        if self.nodes.get() > MAX_TYPE_NODES {
            return Err(format!("a function whose types hold more than {MAX_TYPE_NODES} types"));
        }
        if self.depth.get() >= MAX_TYPE_DEPTH {
            return Err(format!("a type more than {MAX_TYPE_DEPTH} types deep"));
        }
        self.depth.set(self.depth.get() + 1);
        let got = self.ty_within(v);
        self.depth.set(self.depth.get() - 1);
        got
    }

    fn ty_within(&self, v: &ComponentValType) -> Result<Ty, String> {
        let prim = |p: &P| -> Result<Ty, String> {
            Ok(match p {
                P::Bool => Ty::Bool,
                P::S8 => Ty::S8,
                P::U8 => Ty::U8,
                P::S16 => Ty::S16,
                P::U16 => Ty::U16,
                P::S32 => Ty::S32,
                P::U32 => Ty::U32,
                P::S64 => Ty::S64,
                P::U64 => Ty::U64,
                P::F32 => Ty::F32,
                P::F64 => Ty::F64,
                P::Char => Ty::Char,
                P::String => Ty::String,
                #[allow(unreachable_patterns)]
                _ => return Err("a type this engine does not take".into()),
            })
        };
        let id = match v {
            ComponentValType::Primitive(p) => return prim(p),
            ComponentValType::Type(id) => *id,
        };
        let res = |a: &AliasableResourceId| self.res.get(&a.resource()).copied().ok_or_else(|| "a resource not yet defined".to_string());
        let b = |v: &ComponentValType| self.ty(v).map(Box::new);
        Ok(match &self.t[id] {
            D::Primitive(p) => prim(p)?,
            D::Record(r) => Ty::Record(r.fields.iter().map(|(n, v)| Ok((n.to_string(), self.ty(v)?))).collect::<Result<_, String>>()?),
            D::Variant(v) => Ty::Variant(v.cases.iter().map(|(n, c)| Ok((n.to_string(), c.ty.as_ref().map(|t| self.ty(t)).transpose()?))).collect::<Result<_, String>>()?),
            D::List { element, .. } => Ty::List(b(element)?),
            D::Tuple(t) => Ty::Tuple(t.types.iter().map(|v| self.ty(v)).collect::<Result<_, _>>()?),
            D::Flags(names) if names.len() <= 32 => Ty::Flags(names.iter().map(|n| n.to_string()).collect()),
            D::Enum(names) => Ty::Enum(names.iter().map(|n| n.to_string()).collect()),
            D::Option { ty, .. } => Ty::Option(b(ty)?),
            D::Result { ok, err, .. } => Ty::Result(ok.as_ref().map(b).transpose()?, err.as_ref().map(b).transpose()?),
            D::Own(a) => Ty::Own(res(a)?),
            D::Borrow(a) => Ty::Borrow(res(a)?),
            _ => return Err("a type this engine does not take (more than 32 flags, a map, a fixed-length list, a future or a stream)".into()),
        })
    }

    /// The type of component function `index`.
    fn sig(&self, index: u32) -> Result<Arc<Sig>, String> {
        self.func_sig(self.t.component_function_at(index))
    }

    fn func_sig(&self, id: ComponentFuncTypeId) -> Result<Arc<Sig>, String> {
        if let Some(s) = self.sigs.borrow().get(&id) {
            return Ok(s.clone());
        }
        let f = &self.t[id];
        if f.async_ {
            return Err("an async function".into());
        }
        self.nodes.set(0);
        let s = Arc::new(Sig {
            params: f.params.iter().map(|(_, v)| self.ty(v)).collect::<Result<_, _>>()?,
            result: f.result.as_ref().map(|v| self.ty(v)).transpose()?,
        });
        self.sigs.borrow_mut().insert(id, s.clone());
        Ok(s)
    }

    /// Refused unless the core function `i` is a core instance's export: the one a `realloc`, a
    /// post-return or a destructor is, as every toolchain makes them (`cabi_realloc` and the
    /// rest), not a function the component lowers or makes itself here (#1826). An export of a
    /// bag can still name one: `MAX_LINKS` is what bounds how deep that goes.
    fn core_export(&self, i: Option<u32>, what: &str) -> Result<(), String> {
        match i.map(|i| self.plan.funcs.get(i as usize)) {
            None | Some(Some(CoreFunc::Export(..))) => Ok(()),
            _ => Err(format!("a {what} that is not a core instance's export")),
        }
    }

    /// `options` read, and checked: a `realloc` and a post-return a core export (`core_export`).
    fn checked_opts(&self, options: &[wasmparser::CanonicalOption]) -> Result<Opts, String> {
        let o = Self::opts(options)?;
        self.core_export(o.realloc, "realloc")?;
        self.core_export(o.post, "post-return")?;
        Ok(o)
    }

    fn opts(options: &[wasmparser::CanonicalOption]) -> Result<Opts, String> {
        use wasmparser::CanonicalOption as O;
        let mut o = Opts::default();
        for opt in options {
            match opt {
                O::UTF8 => {}
                O::Memory(m) => o.memory = Some(*m),
                O::Realloc(f) => o.realloc = Some(*f),
                O::PostReturn(f) => o.post = Some(*f),
                O::UTF16 | O::CompactUTF16 => return Err("strings not in UTF-8".into()),
                _ => return Err("an async or GC canonical option".into()),
            }
        }
        Ok(o)
    }

    /// Checks what an imported instance gives against what Coxswain gives under that name.
    fn import(&mut self, name: &str) -> Result<(), String> {
        let refuse = |what: &str| Err(format!("it imports {name}{what}, which Coxswain does not give"));
        let base = name.split('@').next().unwrap_or(name);
        let version = name.split_once('@').map_or("", |v| v.1);
        let wasi = wasi_interp::sealed().get(base).filter(|_| version.starts_with("0.2."));
        let Some(item) = self.t.component_item_for_import(name) else { return refuse("") };
        let ComponentEntityType::Instance(id) = item.ty else { return refuse(" as no instance") };
        let t = self.t;
        // An instance of types alone (componentize-py's `componentize-py:init/types`) needs
        // nothing at run time: wasmtime's linker takes it whatever its name, and so does this.
        let plain_type = |e: &ComponentEntityType| matches!(e, ComponentEntityType::Type { referenced, .. } if !matches!(referenced, ComponentAnyTypeId::Resource(_)));
        if t[id].exports.values().all(|i| plain_type(&i.ty)) {
            return Ok(());
        }
        if name != HOST && name != TYPES && wasi.is_none() {
            return refuse("");
        }
        for (export, item) in t[id].exports.iter() {
            let given = match &item.ty {
                // Of the type the host gives it: what the host reads and answers is that type.
                ComponentEntityType::Func(f) => {
                    let named = match name {
                        HOST => export == "size" || export == "read",
                        TYPES => false,
                        _ => wasi.is_some_and(|w| w.contains(export.as_str())),
                    };
                    let want = match name {
                        HOST => Some(host_sig(export)),
                        _ => wasi_interp::expected(base, export),
                    };
                    let got = self.func_sig(*f)?;
                    named && want.is_none_or(|(p, r)| p.len() == got.params.len() && p.iter().zip(&got.params).all(|(w, g)| cabi::fits(w, g)) && match (&r, &got.result) {
                        (Some(w), Some(g)) => cabi::fits(w, g),
                        (None, None) => true,
                        _ => false,
                    })
                }
                ComponentEntityType::Type { referenced: ComponentAnyTypeId::Resource(a), .. } => {
                    // Its own, or one another WASI interface gave and this one uses (streams'
                    // `error`, from wasi:io/error).
                    let known = self.res.get(&a.resource()).map(|&r| self.plan.res[r as usize].local);
                    match known {
                        None if wasi.is_some_and(|w| w.contains(export.as_str())) => {
                            self.resource(a.resource(), false, None);
                            true
                        }
                        Some(false) => wasi.is_some(),
                        // Never the plugin's own: its handles would reach the host's things.
                        _ => false,
                    }
                }
                ComponentEntityType::Type { .. } => true,
                _ => false,
            };
            if !given {
                return refuse(&format!(" with {export}"));
            }
        }
        Ok(())
    }

    fn read(mut self, wasm: &[u8]) -> Result<Plan, String> {
        use wasmparser::{ComponentExternalKind as K, ComponentTypeRef, ExternalKind as E, Payload as Pl};
        let mut depth = 0usize;
        let mut preview = None;
        let mut parallel = None;
        let mut switching = None;
        for payload in wasmparser::Parser::new(0).parse_all(wasm) {
            let payload = payload.map_err(|e| e.to_string())?;
            if depth > 0 {
                match payload {
                    Pl::ModuleSection { .. } | Pl::ComponentSection { .. } => depth += 1,
                    Pl::End(_) => depth -= 1,
                    _ => {}
                }
                continue;
            }
            match payload {
                Pl::Version { .. } | Pl::CustomSection(_) | Pl::CoreTypeSection(_) | Pl::End(_) => {}
                Pl::ModuleSection { unchecked_range: r, .. } => {
                    depth += 1;
                    let (bytes, start) = unstarted(&wasm[r.start as usize..r.end as usize])?;
                    self.plan.modules.push((Module::new(self.engine, &bytes).map_err(|e| e.to_string())?, start));
                }
                Pl::ComponentSection { unchecked_range: r, .. } => {
                    depth += 1;
                    self.components.push(r.start as usize..r.end as usize);
                }
                Pl::ComponentTypeSection(s) => {
                    for ty in s {
                        if let wasmparser::ComponentType::Resource { dtor, .. } = ty.map_err(|e| e.to_string())? {
                            self.core_export(dtor, "destructor")?;
                            match self.t.component_any_type_at(self.types) {
                                ComponentAnyTypeId::Resource(a) => {
                                    self.resource(a.resource(), true, dtor);
                                }
                                _ => return Err("the component's types are out of step".into()),
                            }
                        }
                        self.types += 1;
                    }
                }
                Pl::ComponentImportSection(s) => {
                    for i in s {
                        let i = i.map_err(|e| e.to_string())?;
                        let name = i.name.name.to_string();
                        match i.ty {
                            ComponentTypeRef::Instance(_) => {
                                self.import(&name)?;
                                self.comp_insts.push(CompInst::Import(name));
                            }
                            // A type equal to one it has (componentize-py's `symbols`): nothing at
                            // run time, as wasmtime's linker takes it; a new type index.
                            ComponentTypeRef::Type(wasmparser::TypeBounds::Eq(_)) => self.types += 1,
                            _ => return Err(format!("it imports {name}, which Coxswain does not give")),
                        }
                    }
                }
                Pl::InstanceSection(s) => {
                    for i in s {
                        self.plan.insts.push(match i.map_err(|e| e.to_string())? {
                            wasmparser::Instance::Instantiate { module_index, args } => CoreInst::Module(module_index, args.iter().map(|a| (a.name.to_string(), a.index)).collect()),
                            wasmparser::Instance::FromExports(es) => CoreInst::Bag(
                                es.iter()
                                    .map(|e| {
                                        let item = match e.kind {
                                            E::Func | E::FuncExact => Item::Func(e.index),
                                            E::Memory => Item::Memory(e.index),
                                            E::Table => Item::Table(e.index),
                                            E::Global => Item::Global(e.index),
                                            E::Tag => return Err("an exception tag".to_string()),
                                        };
                                        Ok((e.name.to_string(), item))
                                    })
                                    .collect::<Result<_, _>>()?,
                            ),
                        });
                    }
                }
                Pl::ComponentInstanceSection(s) => {
                    for i in s {
                        let made = match i.map_err(|e| e.to_string())? {
                            wasmparser::ComponentInstance::Instantiate { component_index, args } => {
                                let funcs = args.iter().filter(|a| a.kind == K::Func).map(|a| (a.name.to_string(), a.index)).collect();
                                let r = self.components.get(component_index as usize).cloned().ok_or("no such component")?;
                                shim(&wasm[r], &funcs)?
                            }
                            wasmparser::ComponentInstance::FromExports(es) => es.iter().filter(|e| e.kind == K::Func).map(|e| (e.name.name.to_string(), e.index)).collect(),
                        };
                        self.comp_insts.push(CompInst::Made(made));
                    }
                }
                Pl::ComponentAliasSection(s) => {
                    for a in s {
                        match a.map_err(|e| e.to_string())? {
                            wasmparser::ComponentAlias::InstanceExport { kind, instance_index, name } => match kind {
                                K::Func => {
                                    let index = self.plan.comp.len() as u32;
                                    let f = match self.comp_insts.get(instance_index as usize).ok_or("no such instance")? {
                                        CompInst::Import(i) => {
                                            let host = match (i.as_str(), name) {
                                                (HOST, "size") => HostFn::Size,
                                                (HOST, "read") => HostFn::Read,
                                                _ => {
                                                    let iface = i.split('@').next().unwrap_or(i);
                                                    match wasi_interp::expected(iface, name) {
                                                        Some(_) => HostFn::Wasi(iface.into(), name.into()),
                                                        None => HostFn::Gone,
                                                    }
                                                }
                                            };
                                            CompFunc::Host(host, self.sig(index)?)
                                        }
                                        CompInst::Made(m) => self.plan.comp.get(*m.get(name).ok_or("no such function")? as usize).cloned().ok_or("no such function")?,
                                    };
                                    self.plan.comp.push(f);
                                }
                                K::Type => self.types += 1,
                                K::Instance => {
                                    return Err("an instance taken from an instance".into());
                                }
                                _ => return Err("a module, component or value taken from an instance".into()),
                            },
                            wasmparser::ComponentAlias::CoreInstanceExport { kind, instance_index, name } => {
                                let e = (instance_index, name.to_string());
                                match kind {
                                    E::Func | E::FuncExact => self.plan.funcs.push(CoreFunc::Export(e.0, e.1)),
                                    E::Memory => self.plan.memories.push(e),
                                    E::Table => self.plan.tables.push(e),
                                    E::Global => self.plan.globals.push(e),
                                    E::Tag => return Err("an exception tag".into()),
                                }
                            }
                            wasmparser::ComponentAlias::Outer { kind: wasmparser::ComponentOuterAliasKind::Type, .. } => self.types += 1,
                            wasmparser::ComponentAlias::Outer { .. } => return Err("an outer alias".into()),
                        }
                    }
                }
                Pl::ComponentCanonicalSection(s) => {
                    for c in s {
                        use wasmparser::CanonicalFunction as C;
                        match c.map_err(|e| e.to_string())? {
                            C::Lift { core_func_index, options, .. } => {
                                let index = self.plan.comp.len() as u32;
                                let sig = self.sig(index)?;
                                self.plan.comp.push(CompFunc::Lift(core_func_index, sig, self.checked_opts(&options)?));
                            }
                            C::Lower { func_index, options } => {
                                if !matches!(self.plan.comp.get(func_index as usize), Some(CompFunc::Host(..))) {
                                    return Err("a function lowered that the host does not give".into());
                                }
                                self.plan.funcs.push(CoreFunc::Lower(func_index, self.checked_opts(&options)?));
                            }
                            C::ResourceNew { resource } => {
                                let r = self.resource_of_type(resource)?;
                                self.plan.funcs.push(CoreFunc::New(r));
                            }
                            C::ResourceDrop { resource } => {
                                let r = self.resource_of_type(resource)?;
                                self.plan.funcs.push(CoreFunc::Drop(r));
                            }
                            C::ResourceRep { resource } => {
                                let r = self.resource_of_type(resource)?;
                                self.plan.funcs.push(CoreFunc::Rep(r));
                            }
                            _ => return Err("a canonical function this engine does not take (threads, async, GC)".into()),
                        }
                    }
                }
                Pl::ComponentExportSection(s) => {
                    for e in s {
                        let e = e.map_err(|e| e.to_string())?;
                        // An export is a new index of its kind too.
                        match e.kind {
                            K::Instance => {
                                let i = self.comp_insts.get(e.index as usize).cloned().ok_or("no such instance")?;
                                if e.name.name == PREVIEW {
                                    preview = Some((e.index, self.comp_insts.len() as u32));
                                }
                                if e.name.name == PARALLEL {
                                    parallel = Some(e.index);
                                }
                                if e.name.name == SWITCHING {
                                    switching = Some(e.index);
                                }
                                self.comp_insts.push(i);
                            }
                            K::Func => {
                                let f = self.plan.comp.get(e.index as usize).cloned().ok_or("no such function")?;
                                self.plan.comp.push(f);
                            }
                            K::Type => self.types += 1,
                            // Each would be a new module, component or value index this engine
                            // does not keep: refused, so no index after it is off by one.
                            _ => return Err("an export of a module, component or value".into()),
                        }
                    }
                }
                _ => return Err("a part of a component this engine does not take (a start function or a value)".into()),
            }
        }
        let Some((inst, exported)) = preview else {
            return Err(format!("it does not export {PREVIEW}"));
        };
        let CompInst::Made(funcs) = &self.comp_insts[inst as usize] else {
            return Err(format!("its {PREVIEW} is an import"));
        };
        // The session resource, as the exported instance names it.
        let session = match self.t[self.t.component_instance_at(exported)].exports.get("session").map(|i| &i.ty) {
            Some(ComponentEntityType::Type { referenced: ComponentAnyTypeId::Resource(a), .. }) => self.res.get(&a.resource()).copied(),
            _ => None,
        };
        let session = session.or_else(|| {
            let local: Vec<u32> = (0..self.plan.res.len() as u32).filter(|&r| self.plan.res[r as usize].local).collect();
            (local.len() == 1).then(|| local[0])
        });
        let Some(s) = session.filter(|&s| self.plan.res[s as usize].local) else {
            return Err(format!("its {PREVIEW} has no session resource of its own"));
        };
        let want = expected(s);
        for (name, want) in EXPORTS.iter().zip(want) {
            let Some(&f) = funcs.get(*name) else {
                return Err(format!("its {PREVIEW} has no {name}"));
            };
            match &self.plan.comp[f as usize] {
                CompFunc::Lift(_, sig, _) if **sig == want => self.plan.exports.push(f),
                _ => return Err(format!("its {PREVIEW} {name} is not of the contract's type")),
            }
        }
        // `parallel` (#1202) is optional: without both functions it is not there, as with
        // wasmtime; with them, refused when not of its type (wasmtime then fails every start).
        if let Some(inst) = parallel {
            let CompInst::Made(funcs) = &self.comp_insts[inst as usize] else {
                return Err(format!("its {PARALLEL} is an import"));
            };
            let pair = |t: Ty| Ty::Tuple(vec![t.clone(), t]);
            let result = |ok: Ty| Some(Ty::Result(Some(Box::new(ok)), Some(Box::new(Ty::String))));
            let want = [
                ("split", Sig { params: vec![Ty::String, Ty::U32], result: result(Ty::List(Box::new(pair(Ty::U64)))) }),
                ("work", Sig { params: vec![Ty::String, Ty::U64, Ty::U64, Ty::U64], result: result(<(String, Option<u64>)>::ty()) }),
            ];
            if want.iter().all(|(name, _)| funcs.contains_key(*name)) {
                self.plan.parallel = Some(self.plan.exports.len());
                for (name, want) in want {
                    match &self.plan.comp[funcs[name] as usize] {
                        CompFunc::Lift(_, sig, _) if **sig == want => self.plan.exports.push(funcs[name]),
                        _ => return Err(format!("its {PARALLEL} {name} is not of its type")),
                    }
                }
            }
        }
        // `switching` (#1434) is optional too: without `switched` it is not there, as with
        // wasmtime; with it, refused when not of its type (wasmtime then fails every start).
        if let Some(inst) = switching {
            let CompInst::Made(funcs) = &self.comp_insts[inst as usize] else {
                return Err(format!("its {SWITCHING} is an import"));
            };
            if let Some(&f) = funcs.get("switched") {
                let want = Sig { params: vec![Ty::Borrow(s), w::Kind::ty()], result: Some(Ty::Result(Some(Box::new(w::View::ty())), Some(Box::new(Ty::String)))) };
                match &self.plan.comp[f as usize] {
                    CompFunc::Lift(_, sig, _) if **sig == want => {
                        self.plan.switched = Some(self.plan.exports.len());
                        self.plan.exports.push(f);
                    }
                    _ => return Err(format!("its {SWITCHING} switched is not of its type")),
                }
            }
        }
        Ok(self.plan)
    }
}

/// The exports of wit-component's shim component, instantiated with `funcs` (by name, the outer
/// component's functions): what each export name is, of those. It may only take functions and
/// types in and give them out.
fn shim(bytes: &[u8], funcs: &HashMap<String, u32>) -> Result<HashMap<String, u32>, String> {
    use wasmparser::{ComponentExternalKind as K, ComponentTypeRef, Payload as Pl};
    let refuse = || Err("a nested component that is not wit-component's shim".to_string());
    let mut space: Vec<u32> = Vec::new();
    let mut out = HashMap::new();
    let mut first = true;
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        match payload.map_err(|e| e.to_string())? {
            Pl::Version { .. } if first => first = false,
            Pl::End(_) | Pl::CustomSection(_) | Pl::ComponentTypeSection(_) | Pl::CoreTypeSection(_) => {}
            Pl::ComponentImportSection(s) => {
                for i in s {
                    let i = i.map_err(|e| e.to_string())?;
                    match i.ty {
                        ComponentTypeRef::Func(_) => space.push(*funcs.get(i.name.name).ok_or("a shim's function not handed in")?),
                        ComponentTypeRef::Type(_) => {}
                        _ => return refuse(),
                    }
                }
            }
            Pl::ComponentAliasSection(s) => {
                for a in s {
                    match a.map_err(|e| e.to_string())? {
                        wasmparser::ComponentAlias::Outer { kind: wasmparser::ComponentOuterAliasKind::Type, .. } => {}
                        _ => return refuse(),
                    }
                }
            }
            Pl::ComponentExportSection(s) => {
                for e in s {
                    let e = e.map_err(|e| e.to_string())?;
                    match e.kind {
                        K::Func => {
                            let f = *space.get(e.index as usize).ok_or("no such function")?;
                            out.insert(e.name.name.to_string(), f);
                            space.push(f);
                        }
                        K::Type => {}
                        _ => return refuse(),
                    }
                }
            }
            _ => return refuse(),
        }
    }
    Ok(out)
}

/// The contract's `host` functions' types: `size` and `read`.
fn host_sig(name: &str) -> (Vec<Ty>, Option<Ty>) {
    match name {
        "size" => (vec![Ty::U32], Some(<Option<u64>>::ty())),
        _ => (vec![Ty::U32, Ty::U64, Ty::U32], Some(<Option<Vec<u8>>>::ty())),
    }
}

/// The contract's exports' types, with `s` its session resource.
fn expected(s: u32) -> Vec<Sig> {
    let result = |ok: Ty| Some(Ty::Result(Some(Box::new(ok)), Some(Box::new(Ty::String))));
    let method = |more: Vec<Ty>, ok: Ty| Sig { params: [vec![Ty::Borrow(s)], more].concat(), result: result(ok) };
    vec![
        Sig { params: vec![Ty::String, w::Offer::ty(), <Option<Vec<u8>>>::ty()], result: result(Ty::Tuple(vec![Ty::Own(s), w::Kind::ty(), w::View::ty()])) },
        Sig { params: vec![Ty::String], result: result(Ty::Own(s)) },
        method(vec![w::Event::ty()], w::Next::ty()),
        method(vec![Ty::U32, Ty::U32, w::Want::ty()], w::Chunk::ty()),
        method(vec![Ty::U64], <(String, Option<u64>)>::ty()),
        method(vec![Ty::U64, Ty::U32], <Vec<u8>>::ty()),
        method(vec![Ty::Bool], w::Next::ty()),
    ]
}

/// A session handle as the host holds it: the plugin's own representation of its `session`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Session(pub u32);

impl Abi for Session {
    fn ty() -> Ty {
        Ty::Own(u32::MAX)
    }
    fn lift(v: Val) -> Result<Self, String> {
        match v {
            Val::Own(r) => Ok(Session(r)),
            _ => Err("not a session".into()),
        }
    }
    fn lower(&self) -> Val {
        Val::Borrow(self.0)
    }
}

/// One instance's store data.
pub(super) struct State {
    files: Handed,
    memory: usize,
    memory_used: usize,
    hit_memory: bool,
    table_elements: usize,
    /// `memory_used` and `table_elements` before the limiter's last grant: a grow it allowed can
    /// still fail (out of fuel mid-slice, and then asked again after the refill), and is then
    /// taken back, never counted twice.
    memory_before: usize,
    tables_before: usize,
    /// This call's fuel charged for reads, in the contract's (`Usage::host`).
    #[cfg(test)]
    host: u64,
    handles: Handles,
    /// Whether each resource is the plugin's own.
    local: Arc<[bool]>,
    wasi: Wasi,
    /// The call's fuel that is not in the store yet.
    budget: u64,
    deadline: Instant,
    /// What may still be lifted this call.
    lifted: u64,
    /// Whether the plugin may call the host now: not in `cabi_realloc` or a post-return (the
    /// canonical ABI's `may_leave`).
    may_leave: bool,
    /// Calls into the plugin under way (`MAX_NESTED`).
    nested: u32,
    /// Set from outside (a Stop, another part that failed): the call ends at its next slice or
    /// host call.
    stops: Vec<Arc<AtomicBool>>,
}

impl State {
    /// Within the call's deadline and not stopped; else the call ends as at its deadline.
    fn on_time(&self) -> Result<(), wasmi::Error> {
        if Instant::now() >= self.deadline || self.stops.iter().any(|s| s.load(Ordering::Relaxed)) {
            return Err(halt(Halt::TimedOut));
        }
        Ok(())
    }

    fn new(files: Files, limits: &Limits, local: Arc<[bool]>) -> State {
        State {
            files: Handed::new(files),
            memory: limits.memory,
            memory_used: 0,
            hit_memory: false,
            table_elements: 0,
            memory_before: 0,
            tables_before: 0,
            #[cfg(test)]
            host: 0,
            handles: Handles::default(),
            local,
            wasi: Wasi::new(limits.fuel),
            budget: 0,
            deadline: Instant::now(),
            lifted: MAX_RESULT as u64,
            may_leave: true,
            nested: 0,
            stops: Vec::new(),
        }
    }
}

impl wasmi::ResourceLimiter for State {
    fn memory_growing(&mut self, current: usize, desired: usize, _maximum: Option<usize>) -> Result<bool, wasmi::errors::LimiterError> {
        let next = grown(self.memory_used, current, desired, self.memory);
        match next {
            Some(t) => {
                self.memory_before = self.memory_used;
                self.memory_used = t;
            }
            None => self.hit_memory = true,
        }
        Ok(next.is_some())
    }
    // wasmi tells of a failure only right after a grant (`memory_growing` said yes), so the last
    // grant is the one that failed.
    fn memory_grow_failed(&mut self, _error: &wasmi::errors::MemoryError) -> Result<(), wasmi::errors::LimiterError> {
        self.memory_used = self.memory_before;
        Ok(())
    }
    fn table_growing(&mut self, current: usize, desired: usize, _maximum: Option<usize>) -> Result<bool, wasmi::errors::LimiterError> {
        Ok(match grown(self.table_elements, current, desired, MAX_TABLE_ELEMENTS) {
            Some(t) => {
                self.tables_before = self.table_elements;
                self.table_elements = t;
                true
            }
            None => false,
        })
    }
    fn table_grow_failed(&mut self, _error: &wasmi::errors::TableError) -> Result<(), wasmi::errors::LimiterError> {
        self.table_elements = self.tables_before;
        Ok(())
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

/// Calls `f` in the plugin, a slice of fuel at a time: each time the store's runs out, the
/// deadline is looked at and the next slice taken from the call's fuel.
fn call<C: AsContextMut<Data = State>>(cx: &mut C, f: &Func, params: &[W], results: &mut [W]) -> Result<(), wasmi::Error> {
    let mut c = cx.as_context_mut();
    let d = c.data_mut();
    if d.nested >= MAX_NESTED {
        return Err(halt(Halt::Trap(format!("more than {MAX_NESTED} calls into the plugin within each other"))));
    }
    d.nested += 1;
    let got = sliced(cx, f, params, results);
    cx.as_context_mut().data_mut().nested -= 1;
    got
}

/// `call` of `cabi_realloc` or a post-return: the plugin may not call the host in it, as the
/// canonical ABI has it.
fn call_sealed<C: AsContextMut<Data = State>>(cx: &mut C, f: &Func, params: &[W], results: &mut [W]) -> Result<(), wasmi::Error> {
    let mut c = cx.as_context_mut();
    let was = std::mem::replace(&mut c.data_mut().may_leave, false);
    let got = call(cx, f, params, results);
    cx.as_context_mut().data_mut().may_leave = was;
    got
}

fn sliced<C: AsContextMut<Data = State>>(cx: &mut C, f: &Func, params: &[W], results: &mut [W]) -> Result<(), wasmi::Error> {
    // wasmi pauses a call only once it has begun: it starts with fuel in the store.
    refill(cx, 0)?;
    let mut c = f.call_resumable(&mut *cx, params, results)?;
    loop {
        match c {
            ResumableCall::Finished => return Ok(()),
            ResumableCall::HostTrap(t) => return Err(t.into_host_error()),
            ResumableCall::OutOfFuel(o) => {
                refill(cx, o.required_fuel())?;
                c = o.resume(&mut *cx, results)?;
            }
        }
    }
}

fn refill<C: AsContextMut<Data = State>>(cx: &mut C, need: u64) -> Result<(), wasmi::Error> {
    cx.as_context().data().on_time()?;
    let mut s = cx.as_context_mut();
    let have = s.get_fuel()?;
    let d = s.data_mut();
    // Topped up to a slice, never more: a call that starts with fuel in the store (one the host
    // makes within another) must not carry slices past the deadline's next look.
    let give = SLICE.max(need).saturating_sub(have).min(d.budget);
    d.budget -= give;
    if have + give < need.max(1) {
        d.budget = 0;
        s.set_fuel(0)?;
        return Err(halt(Halt::OutOfFuel));
    }
    s.set_fuel(have + give)
}

/// Charges a host call's fuel; out of it is the same as running out in WebAssembly.
fn charge(caller: &mut Caller<'_, State>, cost: u64) -> Result<(), wasmi::Error> {
    #[cfg(test)]
    {
        caller.data_mut().host += cost;
    }
    let cost = cost.saturating_mul(SCALE);
    let f = caller.get_fuel()?;
    if f >= cost {
        return caller.set_fuel(f - cost);
    }
    caller.set_fuel(0)?;
    let d = caller.data_mut();
    match d.budget.checked_sub(cost - f) {
        Some(b) => {
            d.budget = b;
            Ok(())
        }
        None => {
            d.budget = 0;
            Err(halt(Halt::OutOfFuel))
        }
    }
}

/// The plugin's memory and `cabi_realloc`, for writing into it.
struct Cx<'a, C: AsContextMut<Data = State>> {
    cx: &'a mut C,
    memory: Option<Memory>,
    realloc: Option<Func>,
}

impl<C: AsContextMut<Data = State>> Guest for Cx<'_, C> {
    fn alloc(&mut self, align: u32, size: u32) -> cabi::R<u32> {
        let (Some(m), Some(f)) = (self.memory, self.realloc) else {
            return Err(Fault::Trap("no memory to write into".into()));
        };
        let mut out = [W::I32(0)];
        call_sealed(self.cx, &f, &[W::I32(0), W::I32(0), W::I32(align as i32), W::I32(size as i32)], &mut out).map_err(Fault::Guest)?;
        let W::I32(p) = out[0] else { return Err(Fault::Trap("cabi_realloc gave no pointer".into())) };
        let p = p as u32;
        if !p.is_multiple_of(align) || u64::from(p) + u64::from(size) > m.data_size(&*self.cx) as u64 {
            return Err(Fault::Trap("cabi_realloc gave memory out of bounds or not aligned".into()));
        }
        Ok(p)
    }
    fn write(&mut self, at: u32, bytes: &[u8]) -> cabi::R<()> {
        let m = self.memory.ok_or_else(|| Fault::Trap("no memory to write into".into()))?;
        m.write(&mut *self.cx, at as usize, bytes).map_err(|_| Fault::Trap("a write out of the plugin's memory".into()))
    }
    fn own(&mut self, res: u32, rep: u32) -> cabi::R<u32> {
        self.cx.as_context_mut().data_mut().handles.add(res, rep)
    }
    fn local(&self, res: u32) -> bool {
        self.cx.as_context().data().local.get(res as usize).copied().unwrap_or(false)
    }
}

const EMPTY: &[u8] = &[];
const NOT_NOW: &str = "the plugin called the host from cabi_realloc or a post-return";

/// Lifts with the plugin's memory and the call's budget.
fn lifting<C: AsContextMut<Data = State>, T>(cx: &mut C, memory: Option<Memory>, f: impl FnOnce(&mut Lift<'_>) -> cabi::R<T>) -> cabi::R<T> {
    let mut c = cx.as_context_mut();
    let (mem, s): (&[u8], &mut State) = match memory {
        Some(m) => {
            let (mem, s) = m.data_and_store_mut(c);
            (&*mem, s)
        }
        None => (EMPTY, c.data_mut()),
    };
    let State { handles, lifted, .. } = s;
    f(&mut Lift { mem, handles, budget: lifted })
}

/// A host function the plugin called: its arguments lifted, the host's answer lowered.
fn host_call(caller: &mut Caller<'_, State>, f: &HostFn, sig: &Sig, memory: Option<Memory>, realloc: Option<Func>, params: &[W], results: &mut [W]) -> Result<(), wasmi::Error> {
    if !caller.data().may_leave {
        return Err(halt(Halt::Trap(NOT_NOW.into())));
    }
    if matches!(f, HostFn::Gone) {
        return Err(halt(Halt::Trap("a WASI function the sealed WASI does not give".into())));
    }
    let spilled = sig.flat_params() > MAX_FLAT_PARAMS;
    let args = lifting(caller, memory, |l| {
        if spilled {
            let W::I32(p) = params[0] else { return Err(Fault::Trap("no parameters".into())) };
            match l.load(&Ty::Tuple(sig.params.clone()), p as u32)? {
                Val::Record(xs) => Ok(xs),
                _ => Err(Fault::Trap("no parameters".into())),
            }
        } else {
            let mut it = params.iter();
            sig.params.iter().map(|t| l.flat(t, &mut it)).collect()
        }
    })
    .map_err(fault)?;
    let answer = host_answer(caller, f, args)?;
    // The time a host call blocked counts: a slow read ends the call at its deadline.
    caller.data().on_time()?;
    let (Some(t), Some(v)) = (&sig.result, answer) else { return Ok(()) };
    let mut g = Cx { cx: caller, memory, realloc };
    if t.flat_len() <= 1 {
        let mut flat = Vec::new();
        cabi::lower(&mut g, t, &v, &mut flat).map_err(fault)?;
        results.iter_mut().zip(flat).for_each(|(r, v)| *r = v);
    } else {
        let Some(W::I32(at)) = params.last() else { return Err(halt(Halt::Trap("no place for the result".into()))) };
        if !(*at as u32).is_multiple_of(t.align()) {
            return Err(halt(Halt::Trap("a result's place not aligned".into())));
        }
        cabi::store(&mut g, t, &v, *at as u32).map_err(fault)?;
    }
    Ok(())
}

/// What host function `f` answers to `args`, lifted.
fn host_answer(caller: &mut Caller<'_, State>, f: &HostFn, args: Vec<Val>) -> Result<Option<Val>, wasmi::Error> {
    Ok(match f {
        HostFn::Size => {
            charge(caller, READ_CALL_FUEL)?;
            let Some(Val::U32(n)) = args.first() else { return Err(halt(Halt::Trap("size of no file".into()))) };
            Some(caller.data_mut().files.size(*n).map_or(Val::none(), |s| Val::some(Val::U64(s))))
        }
        HostFn::Read => {
            let [Val::U32(file), Val::U64(offset), Val::U32(length)] = args[..] else {
                return Err(halt(Halt::Trap("a read of no file".into())));
            };
            if length > MAX_READ {
                return Err(halt(Halt::Trap(format!("read of {length} bytes asked for, at most {MAX_READ}"))));
            }
            charge(caller, READ_CALL_FUEL + u64::from(length) / BYTES_PER_FUEL)?;
            let got = caller.data_mut().files.read(file, offset, length).map_err(|e| halt(Halt::Trap(e.to_string())))?;
            Some(got.map_or(Val::none(), |b| Val::some(Val::Bytes(b))))
        }
        HostFn::Gone => unreachable!("trapped above"),
        HostFn::Wasi(iface, name) => caller.data_mut().wasi.call(iface, name, args).map_err(|s| match s {
            wasi_interp::Stop::OutOfFuel => halt(Halt::OutOfFuel),
            wasi_interp::Stop::Trap(m) => halt(Halt::Trap(m)),
        })?,
    })
}

/// A host function as the plugin's core code calls it: flat values in and out, through memory
/// past the canonical ABI's flat limits.
fn lowered(store: &mut Store<State>, host: HostFn, sig: Arc<Sig>, memory: Option<Memory>, realloc: Option<Func>) -> Func {
    let mut params = Vec::new();
    sig.params.iter().for_each(|t| t.flat(&mut params));
    if params.len() > MAX_FLAT_PARAMS {
        params = vec![ValType::I32];
    }
    let mut results = Vec::new();
    if let Some(t) = &sig.result {
        t.flat(&mut results);
    }
    if results.len() > 1 {
        params.push(ValType::I32);
        results.clear();
    }
    Func::new(&mut *store, FuncType::new(params, results), move |mut caller, p, r| host_call(&mut caller, &host, &sig, memory, realloc, p, r))
}

/// An export of the contract's, put together.
#[derive(Clone)]
struct Lifted {
    func: Func,
    sig: Arc<Sig>,
    memory: Option<Memory>,
    realloc: Option<Func>,
    post: Option<Func>,
}

/// The component put together in a store.
struct Built<'p> {
    plan: &'p Plan,
    insts: Vec<Option<wasmi::Instance>>,
    funcs: Vec<Option<Func>>,
    /// Bags looked through and core functions put together for the one being found
    /// (`MAX_LINKS`).
    depth: u32,
}

/// How many core instances and core functions a core function or export may be reached
/// through: real components go a few deep, and each one is frames on the host's stack, which is
/// not the plugin's to use up (#1826: a lowered function whose `realloc` is another, thousands
/// deep, overflowed it).
const MAX_LINKS: u32 = 64;

impl Built<'_> {
    fn export(&mut self, store: &mut Store<State>, inst: u32, name: &str) -> Result<Extern, wasmi::Error> {
        let missing = || halt(Halt::Trap(format!("no {name} in a core instance")));
        match self.plan.insts.get(inst as usize).ok_or_else(missing)? {
            CoreInst::Module(..) => self.insts.get(inst as usize).copied().flatten().and_then(|i| i.get_export(&*store, name)).ok_or_else(missing),
            CoreInst::Bag(items) => {
                let item = *items.get(name).ok_or_else(missing)?;
                // A bag may name another's export, which may be a bag's: real components go one
                // or two deep, and the host's stack is not the plugin's to use up.
                if self.depth >= MAX_LINKS {
                    return Err(halt(Halt::Trap(format!("a core export reached through more than {MAX_LINKS} others"))));
                }
                self.depth += 1;
                let got = self.item(store, item);
                self.depth -= 1;
                got
            }
        }
    }

    fn item(&mut self, store: &mut Store<State>, item: Item) -> Result<Extern, wasmi::Error> {
        let named = |list: &[(u32, String)], i: u32| list.get(i as usize).cloned().ok_or_else(|| halt(Halt::Trap("no such item".into())));
        match item {
            Item::Func(i) => self.func(store, i).map(Extern::Func),
            Item::Memory(i) => {
                let (inst, name) = named(&self.plan.memories, i)?;
                self.export(store, inst, &name)
            }
            Item::Table(i) => {
                let (inst, name) = named(&self.plan.tables, i)?;
                self.export(store, inst, &name)
            }
            Item::Global(i) => {
                let (inst, name) = named(&self.plan.globals, i)?;
                self.export(store, inst, &name)
            }
        }
    }

    fn memory(&mut self, store: &mut Store<State>, i: Option<u32>) -> Result<Option<Memory>, wasmi::Error> {
        i.map(|i| match self.item(store, Item::Memory(i))? {
            Extern::Memory(m) => Ok(m),
            _ => Err(halt(Halt::Trap("not a memory".into()))),
        })
        .transpose()
    }

    fn opt_func(&mut self, store: &mut Store<State>, i: Option<u32>) -> Result<Option<Func>, wasmi::Error> {
        i.map(|i| self.func(store, i)).transpose()
    }

    fn func(&mut self, store: &mut Store<State>, i: u32) -> Result<Func, wasmi::Error> {
        if let Some(Some(f)) = self.funcs.get(i as usize) {
            return Ok(*f);
        }
        if self.depth >= MAX_LINKS {
            return Err(halt(Halt::Trap(format!("a core function reached through more than {MAX_LINKS} others"))));
        }
        self.depth += 1;
        let f = self.make(store, i);
        self.depth -= 1;
        let f = f?;
        if self.funcs.len() <= i as usize {
            self.funcs.resize(i as usize + 1, None);
        }
        self.funcs[i as usize] = Some(f);
        Ok(f)
    }

    /// The core function `i` put together, the functions it uses first (`func`).
    fn make(&mut self, store: &mut Store<State>, i: u32) -> Result<Func, wasmi::Error> {
        let i32s = |n: usize| vec![ValType::I32; n];
        let f = match self.plan.funcs.get(i as usize).ok_or_else(|| halt(Halt::Trap("no such function".into())))? {
            CoreFunc::Export(inst, name) => match self.export(store, *inst, &name.clone())? {
                Extern::Func(f) => f,
                _ => return Err(halt(Halt::Trap(format!("{name} is not a function")))),
            },
            CoreFunc::Lower(c, opts) => {
                let CompFunc::Host(host, sig) = self.plan.comp[*c as usize].clone() else {
                    return Err(halt(Halt::Trap("a function lowered that the host does not give".into())));
                };
                let memory = self.memory(store, opts.memory)?;
                let realloc = self.opt_func(store, opts.realloc)?;
                lowered(store, host, sig, memory, realloc)
            }
            CoreFunc::New(res) => {
                let res = *res;
                Func::new(&mut *store, FuncType::new(i32s(1), i32s(1)), move |mut caller, p, r| {
                    let W::I32(rep) = p[0] else { return Err(halt(Halt::Trap("no representation".into()))) };
                    r[0] = W::I32(caller.data_mut().handles.add(res, rep as u32).map_err(fault)? as i32);
                    Ok(())
                })
            }
            CoreFunc::Rep(res) => {
                let res = *res;
                Func::new(&mut *store, FuncType::new(i32s(1), i32s(1)), move |caller, p, r| {
                    let W::I32(h) = p[0] else { return Err(halt(Halt::Trap("no handle".into()))) };
                    r[0] = W::I32(caller.data().handles.rep(h as u32, res).map_err(fault)? as i32);
                    Ok(())
                })
            }
            CoreFunc::Drop(res) => {
                let res = *res;
                let r = &self.plan.res[res as usize];
                let (local, dtor) = (r.local, r.dtor);
                let dtor = self.opt_func(store, dtor)?;
                Func::new(&mut *store, FuncType::new(i32s(1), vec![]), move |mut caller, p, _| {
                    if !caller.data().may_leave {
                        return Err(halt(Halt::Trap(NOT_NOW.into())));
                    }
                    let W::I32(h) = p[0] else { return Err(halt(Halt::Trap("no handle".into()))) };
                    let rep = caller.data_mut().handles.take(h as u32, res).map_err(fault)?;
                    if !local {
                        return caller.data_mut().wasi.drop_handle(rep).map_err(|s| match s {
                            wasi_interp::Stop::OutOfFuel => halt(Halt::OutOfFuel),
                            wasi_interp::Stop::Trap(m) => halt(Halt::Trap(m)),
                        });
                    }
                    match dtor {
                        // As the canonical ABI has it, a destructor may call the host; `MAX_NESTED`
                        // holds how deep that goes.
                        Some(d) => call(&mut caller, &d, &[W::I32(rep as i32)], &mut []),
                        None => Ok(()),
                    }
                })
            }
        };
        Ok(f)
    }

    /// Every core instance in order, then the contract's exports. A start function runs as any
    /// call does, a slice of fuel at a time with the deadline looked at between.
    fn build(plan: &Plan, store: &mut Store<State>) -> Result<Vec<Lifted>, wasmi::Error> {
        let mut b = Built { plan, insts: vec![], funcs: vec![], depth: 0 };
        for (i, inst) in plan.insts.iter().enumerate() {
            let made = match inst {
                CoreInst::Module(m, args) => {
                    let (module, start) = plan.modules.get(*m as usize).ok_or_else(|| halt(Halt::Trap("no such module".into())))?;
                    let mut imports = Vec::new();
                    for (n, imp) in module.imports().enumerate() {
                        // A module may have a million imports: the deadline and a Stop are looked
                        // at as they are found, which costs no fuel.
                        if n % 4096 == 4095 {
                            store.data().on_time()?;
                        }
                        let from = args.get(imp.module()).copied().ok_or_else(|| halt(Halt::Trap(format!("{} not handed to a module", imp.module()))))?;
                        imports.push(b.export(store, from, imp.name())?);
                    }
                    Some(instantiate(store, module, *start, &imports)?)
                }
                CoreInst::Bag(_) => None,
            };
            debug_assert_eq!(b.insts.len(), i);
            b.insts.push(made);
        }
        let mut out = Vec::new();
        for &e in &plan.exports {
            let CompFunc::Lift(core, sig, opts) = &plan.comp[e as usize] else { unreachable!("checked when loaded") };
            let func = b.func(store, *core)?;
            let memory = b.memory(store, opts.memory)?;
            let realloc = b.opt_func(store, opts.realloc)?;
            let post = b.opt_func(store, opts.post)?;
            out.push(Lifted { func, sig: sig.clone(), memory, realloc, post });
        }
        Ok(out)
    }
}

/// A core instance of `module`, its start function (if `start`) run as a call.
fn instantiate(store: &mut Store<State>, module: &Module, start: bool, imports: &[Extern]) -> Result<wasmi::Instance, wasmi::Error> {
    let made = wasmi::Instance::new(&mut *store, module, imports)?;
    if start {
        let f = made.get_func(&*store, START).ok_or_else(|| halt(Halt::Trap("no start function".into())))?;
        call(store, &f, &[], &mut [])?;
    }
    Ok(made)
}

/// A core module without its start section, the start function exported as `START` instead, so
/// it runs under the call's fuel slices and deadline like the rest (wasmi runs a start function
/// as it instantiates, in one go); and whether there was one.
fn unstarted(module: &[u8]) -> Result<(Vec<u8>, bool), String> {
    let bad = || "a core module that cannot be read".to_string();
    let leb = |b: &[u8], at: &mut usize| -> Result<u64, String> {
        let (mut n, mut shift) = (0u64, 0);
        loop {
            let byte = *b.get(*at).ok_or_else(bad)?;
            *at += 1;
            n |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(n);
            }
            shift += 7;
            if shift > 35 {
                return Err(bad());
            }
        }
    };
    let put = |n: u64, out: &mut Vec<u8>| {
        let mut n = n;
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    };
    // The sections: id, contents.
    let mut sections = Vec::new();
    let mut at = 8;
    if module.len() < 8 {
        return Err(bad());
    }
    while at < module.len() {
        let id = module[at];
        at += 1;
        let len = leb(module, &mut at)? as usize;
        let body = module.get(at..at + len).ok_or_else(bad)?;
        at += len;
        sections.push((id, body));
    }
    let Some(start) = sections.iter().find(|s| s.0 == 8).map(|s| s.1) else {
        return Ok((module.to_vec(), false));
    };
    let func = leb(start, &mut 0)?;
    let mut export = Vec::new();
    put(START.len() as u64, &mut export);
    export.extend_from_slice(START.as_bytes());
    export.push(0x00);
    put(func, &mut export);
    let mut out = module[..8].to_vec();
    let section = |id: u8, body: &[u8], out: &mut Vec<u8>| {
        out.push(id);
        put(body.len() as u64, out);
        out.extend_from_slice(body);
    };
    let has_exports = sections.iter().any(|s| s.0 == 7);
    for (id, body) in sections {
        match id {
            7 => {
                let mut at = 0;
                let n = leb(body, &mut at)?;
                let mut b = Vec::new();
                put(n + 1, &mut b);
                b.extend_from_slice(&body[at..]);
                b.extend_from_slice(&export);
                section(7, &b, &mut out);
            }
            // Where the start section was, the export section goes when there was none: right
            // after where it would have been.
            8 if !has_exports => {
                let mut b = vec![1];
                b.extend_from_slice(&export);
                section(7, &b, &mut out);
            }
            8 => {}
            _ => section(id, body, &mut out),
        }
    }
    Ok((out, true))
}

/// Calls an export: its arguments lowered, its result lifted, then its post-return.
fn invoke(store: &mut Store<State>, l: &Lifted, args: &[Val]) -> Result<Val, wasmi::Error> {
    let mut flat = Vec::new();
    {
        let mut g = Cx { cx: &mut *store, memory: l.memory, realloc: l.realloc };
        if l.sig.flat_params() <= MAX_FLAT_PARAMS {
            for (t, a) in l.sig.params.iter().zip(args) {
                cabi::lower(&mut g, t, a, &mut flat).map_err(fault)?;
            }
        } else {
            let all = Ty::Tuple(l.sig.params.clone());
            let at = g.alloc(all.align(), all.size()).map_err(fault)?;
            cabi::store(&mut g, &all, &Val::Record(args.to_vec()), at).map_err(fault)?;
            flat.push(W::I32(at as i32));
        }
    }
    let t = l.sig.result.as_ref().ok_or_else(|| halt(Halt::Trap("an export without a result".into())))?;
    let ty = l.func.ty(&*store);
    let mut out: Vec<W> = ty.results().iter().map(|t| W::default_for_ty(*t)).collect();
    call(store, &l.func, &flat, &mut out)?;
    let v = lifting(store, l.memory, |lift| {
        if l.sig.flat_result() <= 1 {
            lift.flat(t, &mut out.iter())
        } else {
            match out.first() {
                Some(W::I32(p)) => lift.load(t, *p as u32),
                _ => Err(Fault::Trap("no result".into())),
            }
        }
    })
    .map_err(fault)?;
    if let Some(p) = l.post {
        call_sealed(store, &p, &out, &mut [])?;
    }
    Ok(v)
}

/// One running instance of a plugin, as `wasm::Instance` is for wasmtime.
pub(super) struct Instance {
    store: Store<State>,
    exports: Vec<Lifted>,
    /// `Plan::parallel` and `Plan::switched`: where those optional exports are in `exports`.
    parallel: Option<usize>,
    switched: Option<usize>,
    limits: Limits,
    tank: u64,
    pub(super) usage: Usage,
    dead: bool,
    floor: u64,
    pub(super) opening: Option<Instant>,
    #[cfg(test)]
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
}

impl Plugin {
    /// Whether it exports `parallel` (`wit/parallel.wit`): Find and Ask read it on threads.
    pub(super) fn parallel(&self) -> bool {
        self.plan.parallel.is_some()
    }

    #[cfg(test)]
    pub(super) fn calls_in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Relaxed)
    }

    /// A new instance on `files`, its start run under `limits` like any call; the deadline is
    /// for it and the calls after it together, until `Instance::deadline` is set.
    pub(super) fn instance(&self, files: Files, limits: &Limits, stops: &[Arc<AtomicBool>]) -> Result<Instance, Error> {
        let mut state = State::new(files, limits, self.plan.res.iter().map(|r| r.local).collect());
        state.stops = stops.to_vec();
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| s as &mut dyn wasmi::ResourceLimiter);
        let mut i = Instance {
            store,
            exports: vec![],
            parallel: self.plan.parallel,
            switched: self.plan.switched,
            limits: limits.clone(),
            tank: limits.fuel.saturating_mul(TANK_CALLS),
            usage: Usage::default(),
            dead: false,
            floor: 0,
            opening: Some(Instant::now() + limits.deadline),
            #[cfg(test)]
            in_flight: self.in_flight.clone(),
        };
        let plan = self.plan.clone();
        i.exports = i.run(true, true, |store, _| Built::build(&plan, store))?;
        Ok(i)
    }
}

impl Instance {
    pub(super) fn floor(&mut self) {
        self.floor = self.limits.fuel / 20;
    }

    pub(super) fn spend(&mut self, fuel: u64) -> bool {
        let Some(left) = self.tank.checked_sub(fuel) else { return false };
        self.tank = left;
        true
    }

    pub(super) fn fuel(&self) -> (u64, u64) {
        (self.limits.fuel, self.tank)
    }

    pub(super) fn stop(&mut self) {
        self.dead = true;
    }

    pub(super) fn deadline(&mut self, d: Duration) {
        self.opening = None;
        self.limits.deadline = d;
    }

    /// One call of export `which`, its result as the contract's type `T`.
    fn export<T: Abi + Send>(&mut self, input: bool, which: usize, args: Vec<Val>) -> Result<T, Error> {
        self.run(input, false, |store, ex| {
            let v = invoke(store, &ex[which], &args)?;
            T::lift(v).map_err(|m| halt(Halt::Trap(m)))
        })
    }

    pub(super) fn open(&mut self, kind: &str, offer: &w::Offer, state: Option<&[u8]>) -> Answer<(Session, w::Kind, w::View)> {
        self.export(true, OPEN, vec![Val::String(kind.into()), offer.lower(), state.map(<[u8]>::to_vec).lower()])
    }
    /// `parallel::split`: none when the plugin does not export it.
    pub(super) fn split(&mut self, kind: &str, parts: u32) -> Option<Answer<Vec<(u64, u64)>>> {
        let at = self.parallel?;
        Some(self.export(false, at, vec![Val::String(kind.into()), Val::U32(parts)]))
    }

    /// `parallel::work` on the chunk `offset`, `length` from `cursor`.
    pub(super) fn work(&mut self, kind: &str, offset: u64, length: u64, cursor: u64) -> Option<Answer<(String, Option<u64>)>> {
        let at = self.parallel? + 1;
        Some(self.export(false, at, vec![Val::String(kind.into()), Val::U64(offset), Val::U64(length), Val::U64(cursor)]))
    }

    /// `switching::switched` for the session `h`: none when the plugin does not export it.
    pub(super) fn switch_view(&mut self, input: bool, h: Session, kind: w::Kind) -> Option<Answer<w::View>> {
        let at = self.switched?;
        Some(self.export(input, at, vec![h.lower(), kind.lower()]))
    }

    pub(super) fn tank(&mut self, fuel: u64) {
        self.tank = fuel;
    }

    pub(super) fn tank_left(&self) -> u64 {
        self.tank
    }

    #[cfg(test)]
    pub(super) fn handed(&mut self) -> &mut Handed {
        &mut self.store.data_mut().files
    }

    pub(super) fn open_text(&mut self, kind: &str) -> Result<Result<Session, String>, Error> {
        self.export(true, OPEN_TEXT, vec![Val::String(kind.into())])
    }
    pub(super) fn event(&mut self, input: bool, h: Session, e: &w::Event) -> Result<Result<w::Next, String>, Error> {
        self.export(input, EVENT, vec![h.lower(), e.lower()])
    }
    pub(super) fn fetch(&mut self, h: Session, block: u32, revision: u32, want: &w::Want) -> Result<Result<w::Chunk, String>, Error> {
        self.export(false, FETCH, vec![h.lower(), Val::U32(block), Val::U32(revision), want.lower()])
    }
    pub(super) fn text(&mut self, input: bool, h: Session, cursor: u64) -> Result<Result<(String, Option<u64>), String>, Error> {
        self.export(input, TEXT, vec![h.lower(), Val::U64(cursor)])
    }
    pub(super) fn proposed(&mut self, h: Session, offset: u64, length: u32) -> Result<Result<Vec<u8>, String>, Error> {
        self.export(false, PROPOSED, vec![h.lower(), Val::U64(offset), Val::U32(length)])
    }
    pub(super) fn decided(&mut self, h: Session, saved: bool) -> Result<Result<w::Next, String>, Error> {
        self.export(true, DECIDED, vec![h.lower(), Val::Bool(saved)])
    }
    #[cfg(test)]
    pub(super) fn noop(&mut self, input: bool) -> Result<(), Error> {
        self.run(input, false, |_, _| Ok(()))
    }

    /// One call into the plugin, on a thread of its own with a known stack, as with wasmtime.
    fn run<T: Send>(&mut self, input: bool, starting: bool, f: impl FnOnce(&mut Store<State>, &[Lifted]) -> Result<T, wasmi::Error> + Send) -> Result<T, Error> {
        if self.dead {
            return Err(Error::Trap("the plugin is not running".into()));
        }
        // Stopped: no call starts, said as a deadline passed (the caller knows its Stop).
        if self.store.data().stops.iter().any(|s| s.load(Ordering::Relaxed)) {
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
        let store = &mut self.store;
        store.set_fuel(0).map_err(|e| Error::Load(e.to_string()))?;
        let d = store.data_mut();
        d.budget = fuel.saturating_mul(SCALE);
        d.deadline = Instant::now() + time;
        d.lifted = MAX_RESULT as u64;
        d.wasi.renew(fuel);
        #[cfg(test)]
        {
            d.host = 0;
        }
        d.wasi.output.clear();
        d.wasi.dropped = 0;
        d.may_leave = true;
        d.nested = 0;
        let exports = &self.exports;
        #[cfg(test)]
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        let got = std::thread::scope(|s| {
            std::thread::Builder::new()
                .name("plugin-call".into())
                .stack_size(CALL_THREAD_STACK)
                .spawn_scoped(s, || f(&mut *store, exports))
                .map_err(|e| halt(Halt::Trap(e.to_string())))?
                .join()
                .unwrap_or_else(|_| Err(halt(Halt::Trap("the call panicked".into()))))
        });
        #[cfg(test)]
        self.in_flight.fetch_sub(1, Ordering::Relaxed);
        let left = store.get_fuel().unwrap_or(0).saturating_add(store.data().budget);
        let d = store.data_mut();
        let run = fuel.saturating_mul(SCALE).saturating_sub(left).div_ceil(SCALE);
        let used = run.saturating_add(d.wasi.spent).max(std::mem::take(&mut self.floor));
        self.usage = Usage {
            fuel: used,
            memory: d.memory_used,
            output: std::mem::take(&mut d.wasi.output),
            output_dropped: d.wasi.dropped,
            #[cfg(test)]
            host: d.host + d.wasi.spent,
        };
        self.tank = self.tank.saturating_sub(used);
        got.map_err(|e| {
            self.dead = true;
            let e = fail(self.store.data(), e, starting);
            // The store ran dry, not the call: the session's cap, said as such.
            if e == Error::OutOfFuel && fuel < self.limits.fuel { Error::OutOfFuel } else { e }
        })
    }
}

/// What a failed call means, as `wasm::fail` says it for wasmtime.
fn fail(s: &State, e: wasmi::Error, starting: bool) -> Error {
    if let Some(h) = e.downcast_ref::<Halt>() {
        return match h {
            Halt::OutOfFuel => Error::OutOfFuel,
            Halt::TimedOut => Error::TimedOut,
            Halt::Budget => Error::Contract(vec![format!("the answer, or what the plugin handed the host, is larger than {} MiB", MAX_RESULT >> 20)]),
            Halt::Trap(m) => Error::Trap(content::plain_error(m)),
        };
    }
    let code = e.as_trap_code();
    // Out of fuel where wasmi cannot pause (a call that could not begin).
    if code == Some(TrapCode::OutOfFuel) || matches!(e.kind(), wasmi::errors::ErrorKind::ResumableOutOfFuel(_)) {
        Error::OutOfFuel
    } else if s.hit_memory && (code == Some(TrapCode::UnreachableCodeReached) || starting && code.is_none()) {
        Error::OutOfMemory
    } else {
        Error::Trap(content::plain_error(&code.map_or_else(|| e.to_string(), |c| c.to_string())))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store<State> {
        let mut s = Store::new(&engine(), State::new(Files::default(), &Limits::default(), Arc::from([])));
        s.limiter(|s| s as &mut dyn wasmi::ResourceLimiter);
        let d = s.data_mut();
        d.budget = u64::MAX;
        d.deadline = Instant::now() + crate::test_limit(Duration::from_secs(60));
        s
    }

    fn module(s: &Store<State>, bytes: &[u8]) -> (Module, bool) {
        let (bytes, start) = unstarted(bytes).unwrap();
        (Module::new(s.engine(), &bytes).unwrap(), start)
    }

    /// A start function that never returns stops at the deadline, as a call does: wasmi would
    /// run it in one go as it instantiates, with no deadline looked at.
    #[test]
    fn a_looping_start_function_stops_at_its_deadline() {
        let looping = [
            0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, // the header
            1, 4, 1, 0x60, 0, 0, // () -> ()
            3, 2, 1, 0, // function 0 of it
            8, 1, 0, // the start: function 0
            10, 9, 1, 7, 0, 0x03, 0x40, 0x0c, 0x00, 0x0b, 0x0b, // loop br 0 end
        ];
        let mut s = store();
        let (m, start) = module(&s, &looping);
        assert!(start);
        s.data_mut().deadline = Instant::now();
        let e = instantiate(&mut s, &m, start, &[]).unwrap_err();
        assert!(matches!(e.downcast_ref::<Halt>(), Some(Halt::TimedOut)), "{e}");
        // And by its fuel, when that ends first.
        let mut s = store();
        s.data_mut().budget = 10_000_000;
        let (m, start) = module(&s, &looping);
        let e = instantiate(&mut s, &m, start, &[]).unwrap_err();
        assert!(matches!(e.downcast_ref::<Halt>(), Some(Halt::OutOfFuel)), "{e}");
        assert_eq!(unstarted(&looping[..18]).unwrap(), (looping[..18].to_vec(), false), "a module without a start is kept as it is");
    }

    /// A module with one function `run`, a loop whose body counts its turns in the exported
    /// global `turns` and then runs `body` plain operators (`i32.const 0`, `drop`).
    fn long_loop(body: u32) -> Vec<u8> {
        fn leb(mut n: u32, out: &mut Vec<u8>) {
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    out.push(b);
                    return;
                }
                out.push(b | 0x80);
            }
        }
        let mut code = vec![0, 0x03, 0x40, 0x23, 0, 0x41, 1, 0x6a, 0x24, 0]; // locals; loop; turns += 1
        for _ in 0..body {
            code.extend([0x41, 0, 0x1a]);
        }
        code.extend([0x0c, 0, 0x0b, 0x0b]); // br 0; end; end
        let mut func = Vec::new();
        leb(code.len() as u32, &mut func);
        func.extend(code);
        let mut section = vec![1]; // one function
        section.extend(func);
        let mut m = vec![
            0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, // the header
            1, 4, 1, 0x60, 0, 0, // () -> ()
            3, 2, 1, 0, // function 0 of it
            6, 6, 1, 0x7f, 1, 0x41, 0, 0x0b, // a mutable i32 global, 0
            7, 15, 2, 3, b'r', b'u', b'n', 0, 0, 5, b't', b'u', b'r', b'n', b's', 3, 0, // run, turns
            10,
        ];
        leb(section.len() as u32, &mut m);
        m.extend(section);
        m
    }

    /// wasmi's fuel is never less than the operators that do work in a call: a loop whose body is
    /// a long run of them pays for all at each turn (its `drop`s cost nothing, as with wasmtime). With the store holding a slice
    /// at most, at most a slice of operators (and one block) runs between two looks at the
    /// deadline and the Stops, whatever the call's fuel: proved by turns counted, not by time.
    #[test]
    fn a_long_loop_body_pays_for_every_operator_that_works() {
        const BODY: u32 = 100_000;
        let m = long_loop(BODY);
        let turns = |s: &Store<State>, i: &wasmi::Instance| i.get_global(s, "turns").unwrap().get(s).i32().unwrap();
        // Fuel without end and the deadline passed: stopped at the first look, nothing run.
        let mut s = store();
        s.data_mut().deadline = Instant::now();
        let (module, _) = module(&s, &m);
        let i = instantiate(&mut s, &module, false, &[]).unwrap();
        let run = i.get_func(&s, "run").unwrap();
        let e = call(&mut s, &run, &[], &mut []).unwrap_err();
        assert!(matches!(e.downcast_ref::<Halt>(), Some(Halt::TimedOut)), "{e}");
        assert_eq!(turns(&s, &i), 0);
        assert!(s.get_fuel().unwrap() <= SLICE, "no more than a slice in the store");
        // Fuel without end and a Stop: the same.
        let mut s = store();
        s.data_mut().stops = vec![Arc::new(AtomicBool::new(true))];
        let (module, _) = self::module(&s, &m);
        let i = instantiate(&mut s, &module, false, &[]).unwrap();
        let run = i.get_func(&s, "run").unwrap();
        let e = call(&mut s, &run, &[], &mut []).unwrap_err();
        assert!(matches!(e.downcast_ref::<Halt>(), Some(Halt::TimedOut)), "{e}");
        assert_eq!(turns(&s, &i), 0);
        // Ten slices of fuel: each turn pays its 100,000 `i32.const`s, so at most ten turns ran,
        // and a slice (the time between two looks) holds at most ten turns' worth.
        let mut s = store();
        s.data_mut().budget = 10 * SLICE;
        let (module, _) = self::module(&s, &m);
        let i = instantiate(&mut s, &module, false, &[]).unwrap();
        let run = i.get_func(&s, "run").unwrap();
        let e = call(&mut s, &run, &[], &mut []).unwrap_err();
        assert!(matches!(e.downcast_ref::<Halt>(), Some(Halt::OutOfFuel)), "{e}");
        assert!((1..=10 * SLICE / u64::from(BODY)).contains(&(turns(&s, &i) as u64)), "{} turns", turns(&s, &i));
    }

    /// A grow of more than a slice's fuel (over 64 MiB) runs out of fuel once, is refilled and
    /// asked for again: counted once, so it fits a cap that holds it once but not twice.
    #[test]
    fn a_big_grow_that_waits_for_fuel_is_counted_once() {
        let growing = [
            0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, // the header
            1, 6, 1, 0x60, 1, 0x7f, 1, 0x7f, // (i32) -> i32
            3, 2, 1, 0, // function 0 of it
            5, 3, 1, 0, 1, // a memory of one page
            7, 8, 1, 4, b'g', b'r', b'o', b'w', 0, 0, // exported as grow
            10, 8, 1, 6, 0, 0x20, 0, 0x40, 0, 0x0b, // memory.grow(pages)
        ];
        const PAGE: usize = 64 * 1024;
        let pages = 1200; // 75 MiB
        let mut s = store();
        s.data_mut().memory = 100 * 1024 * 1024;
        let (m, _) = module(&s, &growing);
        let i = instantiate(&mut s, &m, false, &[]).unwrap();
        let grow = i.get_func(&s, "grow").unwrap();
        let mut out = [W::I32(0)];
        call(&mut s, &grow, &[W::I32(pages)], &mut out).unwrap();
        assert!(matches!(out[0], W::I32(1)), "grown from one page: {:?}", out[0]);
        assert_eq!(s.data().memory_used, PAGE * (1 + pages as usize));
        assert!(!s.data().hit_memory);
    }

    /// `cabi_realloc` that calls the host traps: the plugin may not leave in it (the canonical
    /// ABI's `may_leave`), so the host is never asked for more while it writes an answer.
    #[test]
    fn a_call_to_the_host_from_cabi_realloc_traps() {
        let calling = [
            0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, // the header
            1, 14, 2, 0x60, 2, 0x7f, 0x7f, 0, 0x60, 4, 0x7f, 0x7f, 0x7f, 0x7f, 1, 0x7f, // (i32 i32) -> (), (i32 i32 i32 i32) -> i32
            2, 10, 1, 1, b'h', 4, b's', b'i', b'z', b'e', 0, 0, // import h.size: the first
            3, 2, 1, 1, // function 1: the second type
            7, 11, 1, 7, b'r', b'e', b'a', b'l', b'l', b'o', b'c', 0, 1, // exported as realloc
            10, 12, 1, 10, 0, 0x41, 0, 0x41, 0, 0x10, 0, 0x41, 8, 0x0b, // size(0, 0); 8
        ];
        let mut s = store();
        let (m, _) = module(&s, &calling);
        let size = lowered(&mut s, HostFn::Size, Arc::new(Sig { params: vec![Ty::U32], result: Some(<Option<u64>>::ty()) }), None, None);
        let i = instantiate(&mut s, &m, false, &[Extern::Func(size)]).unwrap();
        let realloc = i.get_func(&s, "realloc").unwrap();
        let args = [W::I32(0), W::I32(0), W::I32(1), W::I32(8)];
        let e = call_sealed(&mut s, &realloc, &args, &mut [W::I32(0)]).unwrap_err();
        assert!(e.to_string().contains("cabi_realloc"), "{e}");
        // Outside it the same call reaches the host, which finds no memory to answer in.
        let e = call(&mut s, &realloc, &args, &mut [W::I32(0)]).unwrap_err();
        assert!(!e.to_string().contains("cabi_realloc"), "{e}");
    }

    /// A call the host makes within another starts with fuel already in the store: it is
    /// topped up to a slice, never given one more, so slices never pile up past the deadline's
    /// next look.
    #[test]
    fn a_nested_call_tops_the_store_up_and_takes_no_more() {
        let mut s = store();
        s.data_mut().budget = 10 * SLICE;
        refill(&mut s, 0).unwrap();
        assert_eq!((s.get_fuel().unwrap(), s.data().budget), (SLICE, 9 * SLICE));
        for _ in 0..100 {
            refill(&mut s, 0).unwrap();
        }
        assert_eq!((s.get_fuel().unwrap(), s.data().budget), (SLICE, 9 * SLICE));
        // A call's fuel scaled to wasmi's (`SCALE`), here without end: still one slice in the
        // store, so the deadline is looked at after at most a slice of real fuel; more only
        // for one block that needs more at once, and then just that.
        let mut s = store();
        refill(&mut s, 0).unwrap();
        assert_eq!(s.get_fuel().unwrap(), SLICE);
        s.set_fuel(0).unwrap();
        refill(&mut s, 3 * SLICE).unwrap();
        assert_eq!(s.get_fuel().unwrap(), 3 * SLICE);
    }

    /// A plugin may recurse as deep as wasmtime lets it, past wasmi's own 1,000 frames.
    #[test]
    fn a_plugin_recurses_past_wasmis_own_depth() {
        let deep = [
            0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, // the header
            1, 6, 1, 0x60, 1, 0x7f, 1, 0x7f, // (i32) -> i32
            3, 2, 1, 0, // function 0 of it
            7, 5, 1, 1, b'f', 0, 0, // exported as f
            // if n == 0 { 0 } else { f(n - 1) }
            10, 20, 1, 18, 0, 0x20, 0, 0x45, 0x04, 0x7f, 0x41, 0, 0x05, 0x20, 0, 0x41, 1, 0x6b, 0x10, 0, 0x0b, 0x0b,
        ];
        let mut s = store();
        let (m, _) = module(&s, &deep);
        let i = instantiate(&mut s, &m, false, &[]).unwrap();
        let f = i.get_func(&s, "f").unwrap();
        let mut out = [W::I32(1)];
        std::thread::scope(|t| {
            std::thread::Builder::new().stack_size(CALL_THREAD_STACK).spawn_scoped(t, || call(&mut s, &f, &[W::I32(5_000)], &mut out).unwrap()).unwrap().join().unwrap()
        });
        assert!(matches!(out[0], W::I32(0)));
    }

    /// A component of 10,000 lists within each other: refused when it loads, before anything
    /// walks the type on the host's stack.
    #[test]
    fn a_type_ten_thousand_deep_is_refused() {
        fn leb(mut n: usize, out: &mut Vec<u8>) {
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    return out.push(b);
                }
                out.push(b | 0x80);
            }
        }
        // A value type's index is signed (s33).
        fn sleb(mut n: usize, out: &mut Vec<u8>) {
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 && b & 0x40 == 0 {
                    return out.push(b);
                }
                out.push(b | 0x80);
            }
        }
        fn name(n: &str, out: &mut Vec<u8>) {
            leb(n.len(), out);
            out.extend_from_slice(n.as_bytes());
        }
        const N: usize = 10_000;
        // An instance type: list<u8>, then each a list of the one before, a function taking the
        // last, exported as `size`.
        let mut decls = Vec::new();
        leb(N + 2, &mut decls);
        decls.extend_from_slice(&[0x01, 0x70, 0x7b]);
        for i in 1..N {
            decls.extend_from_slice(&[0x01, 0x70]);
            sleb(i - 1, &mut decls);
        }
        decls.extend_from_slice(&[0x01, 0x40, 0x01]);
        name("x", &mut decls);
        sleb(N - 1, &mut decls);
        decls.extend_from_slice(&[0x01, 0x00]);
        decls.extend_from_slice(&[0x04, 0x00]);
        name("size", &mut decls);
        decls.push(0x01);
        leb(N, &mut decls);
        let mut types = vec![0x01, 0x42];
        types.extend_from_slice(&decls);
        let mut imports = vec![0x01, 0x00];
        name(HOST, &mut imports);
        imports.extend_from_slice(&[0x05, 0x00]);
        let mut wasm = vec![0, 0x61, 0x73, 0x6d, 0x0d, 0, 0x01, 0];
        for (id, body) in [(7u8, types), (10, imports)] {
            wasm.push(id);
            leb(body.len(), &mut wasm);
            wasm.extend_from_slice(&body);
        }
        let got = std::thread::scope(|t| {
            std::thread::Builder::new().stack_size(1 << 20).spawn_scoped(t, || Plugin::load(&wasm, &screen::IN_PROCESS).err()).unwrap().join().unwrap()
        });
        let e = got.expect("refused");
        assert!(format!("{e:?}").contains("deep"), "{e:?}");
    }

    /// `bytes` with every `from` written as `to`, of the same length: an export renamed so, and
    /// everything naming it, is one this engine does not look for, as if the plugin had none.
    fn renamed(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
        assert_eq!(from.len(), to.len());
        let (from, to) = (from.as_bytes(), to.as_bytes());
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        let mut hits = 0;
        while i < bytes.len() {
            if bytes[i..].starts_with(from) {
                out.extend_from_slice(to);
                i += from.len();
                hits += 1;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        assert!(hits > 0, "the sample names no {}", String::from_utf8_lossy(from));
        out
    }

    /// Where the optional exports sit in the plan, with each, either or neither of them, and with
    /// a `switching` that has no `switched`: the sample exports both, so each other case is the
    /// sample with that export renamed. A position off by one would call the wrong function.
    #[test]
    fn the_optional_exports_are_found_in_any_combination() {
        let path = std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").expect("COXSWAIN_SAMPLE_PLUGIN: build the sample with plugins/build.sh (these tests need the plugins feature)");
        let sample = std::fs::read(path).unwrap();
        let (parallel, switching) = (PARALLEL.to_string(), SWITCHING.to_string());
        let no_parallel = |b: &[u8]| renamed(b, &parallel, &parallel.replace("parallel@", "parallez@"));
        let no_switching = |b: &[u8]| renamed(b, &switching, &switching.replace("switching@", "switchinz@"));
        let n = EXPORTS.len();
        for (what, wasm, want) in [
            ("both", sample.clone(), (Some(n), Some(n + 2))),
            ("parallel only", no_switching(&sample), (Some(n), None)),
            ("switching only", no_parallel(&sample), (None, Some(n))),
            ("neither", no_parallel(&no_switching(&sample)), (None, None)),
            ("switching without switched", renamed(&sample, "switched", "switchex"), (Some(n), None)),
        ] {
            let p = std::thread::scope(|t| {
                std::thread::Builder::new().stack_size(CALL_THREAD_STACK).spawn_scoped(t, || Plugin::load(&wasm, &screen::IN_PROCESS)).unwrap().join().unwrap()
            });
            let p = p.unwrap_or_else(|e| panic!("{what}: not loaded: {e:?}"));
            assert_eq!((p.plan.parallel, p.plan.switched), want, "{what}");
            assert_eq!(p.plan.exports.len(), n + 2 * usize::from(want.0.is_some()) + usize::from(want.1.is_some()), "{what}");
            assert_eq!(p.parallel(), want.0.is_some(), "{what}");
            // And the positions reach the calls: a missing export answers none, without a call.
            let mut i = std::thread::scope(|t| {
                std::thread::Builder::new().stack_size(CALL_THREAD_STACK).spawn_scoped(t, || p.instance(Files::default(), &Limits::default(), &[])).unwrap().join().unwrap()
            })
            .unwrap_or_else(|e| panic!("{what}: no instance: {e:?}"));
            if want.0.is_none() {
                assert!(i.split("sample", 4).is_none(), "{what}: split");
                assert!(i.work("sample", 0, 1, 0).is_none(), "{what}: work");
            }
            if want.1.is_none() {
                assert!(i.switch_view(false, Session(0), w::Kind::Blocks).is_none(), "{what}: switch_view");
            }
        }
    }

    /// #1826: lowered functions that each use the one before as their `realloc`, 100,000 deep:
    /// putting the last together stops at `MAX_LINKS` with a trap, on a thread of 1 MiB of
    /// stack, never following the chain down the host's stack.
    #[test]
    fn a_chain_of_lowered_functions_is_refused_not_followed_down_the_stack() {
        const N: u32 = 100_000;
        let sig = Arc::new(Sig { params: vec![Ty::U32; 4], result: Some(Ty::U32) });
        let mut funcs = vec![CoreFunc::Lower(0, Opts::default())];
        funcs.extend((1..N).map(|i| CoreFunc::Lower(0, Opts { realloc: Some(i - 1), ..Opts::default() })));
        let plan = Plan { modules: vec![], insts: vec![], funcs, memories: vec![], tables: vec![], globals: vec![], comp: vec![CompFunc::Host(HostFn::Gone, sig)], exports: vec![], parallel: None, switched: None, res: vec![] };
        let got = std::thread::scope(|t| {
            std::thread::Builder::new()
                .stack_size(1 << 20)
                .spawn_scoped(t, || {
                    let mut s = store();
                    let mut b = Built { plan: &plan, insts: vec![], funcs: vec![], depth: 0 };
                    let e = b.func(&mut s, N - 1).err();
                    // Short ones are put together, each once.
                    assert!(b.func(&mut s, 3).is_ok(), "a chain of four");
                    e.map(|e| format!("{:?}", e.downcast_ref::<Halt>()))
                })
                .unwrap()
                .join()
                .unwrap()
        });
        let e = got.expect("refused");
        assert!(e.contains("more than 64 others"), "{e}");
    }

    /// #1826: a component whose lowered function's `realloc` is another lowered function, not a
    /// core instance's export (`cabi_realloc` in every toolchain's), is refused as it loads.
    #[test]
    fn a_realloc_that_is_no_core_export_is_refused_as_it_loads() {
        fn leb(mut n: usize, out: &mut Vec<u8>) {
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    return out.push(b);
                }
                out.push(b | 0x80);
            }
        }
        fn name(n: &str, out: &mut Vec<u8>) {
            leb(n.len(), out);
            out.extend_from_slice(n.as_bytes());
        }
        // A core module with a memory, exported as `mem`.
        let module = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 5, 3, 1, 0, 1, 7, 7, 1, 3, b'm', b'e', b'm', 2, 0];
        // An instance type: a function of four u32s to a u32, exported under a name the sealed
        // WASI has and gives no type for (so any type passes), as `filesystem-error-code`.
        let mut types = vec![0x01, 0x42, 0x02, 0x01, 0x40, 0x04];
        for p in ["a", "b", "c", "d"] {
            name(p, &mut types);
            types.push(0x79);
        }
        types.extend_from_slice(&[0x00, 0x79, 0x04, 0x00]);
        name("filesystem-error-code", &mut types);
        types.extend_from_slice(&[0x01, 0x00]);
        let mut imports = vec![0x01, 0x00];
        name("wasi:filesystem/types@0.2.0", &mut imports);
        imports.extend_from_slice(&[0x05, 0x00]);
        // The function taken from the import, and the memory from the module's instance.
        let mut aliases = vec![0x02, 0x01, 0x00, 0x00];
        name("filesystem-error-code", &mut aliases);
        aliases.extend_from_slice(&[0x00, 0x02, 0x01, 0x00]);
        name("mem", &mut aliases);
        // Lowered twice: the second with the first as its `realloc`.
        let canon = vec![0x02, 0x01, 0x00, 0x00, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x02, 0x03, 0x00, 0x04, 0x00];
        let mut wasm = vec![0, 0x61, 0x73, 0x6d, 0x0d, 0, 0x01, 0];
        for (id, body) in [(1u8, module.to_vec()), (2, vec![0x01, 0x00, 0x00, 0x00]), (7, types), (10, imports), (6, aliases), (8, canon)] {
            wasm.push(id);
            leb(body.len(), &mut wasm);
            wasm.extend_from_slice(&body);
        }
        let e = Plugin::load(&wasm, &screen::IN_PROCESS).err().expect("refused");
        assert!(format!("{e:?}").contains("a realloc that is not a core instance's export"), "{e:?}");
    }
}
