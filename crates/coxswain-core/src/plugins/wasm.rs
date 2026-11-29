//! The WebAssembly host (#1192): a plugin's component compiled by wasmtime (Cranelift), run
//! sealed for one call.
//!
//! The seal: the linker holds the contract's `host` interface and nothing else, so a component
//! that imports anything more (WASI, a clock, a socket) is refused when it is loaded. The only
//! files a plugin reaches are the ones handed in, read-only and by number. Each call gets a fresh
//! instance with its own memory cap and fuel; reads cost fuel by their size. Whatever comes back
//! is checked against the contract's limits (`content`) before anyone sees it.

use super::content::{
    self, Board, Content, Field, Game, Picture, PictureFormat, Preview, Table, TreeNode,
};
use super::{Error, Limits};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, ResourceLimiter, Store, StoreContextMut, Trap};

mod bindings {
    wasmtime::component::bindgen!({ world: "plugin", path: "wit" });
}

use bindings::PluginPre;
use bindings::coxswain::plugin::types as w;

/// `read` hands out at most this much a call.
pub const MAX_READ: u32 = 1024 * 1024;
/// Fuel a `read` costs: a fixed part and one per this many bytes read.
const READ_CALL_FUEL: u64 = 100;
const BYTES_PER_FUEL: u64 = 8;
/// Core instances one call may make: a component holds its module and a few shims.
const MAX_INSTANCES: usize = 16;
/// Its tables (the module's function table, the shims') and their elements, all together.
const MAX_TABLES: usize = 8;
const MAX_TABLE_ELEMENTS: usize = 100_000;
/// One linear memory: a component's own module has one, its shims none.
const MAX_MEMORIES: usize = 1;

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
}

impl State {
    fn new(files: Vec<(File, u64)>, memory: usize) -> State {
        State {
            files,
            memory,
            memory_used: 0,
            hit_memory: false,
            table_elements: 0,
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

fn engine() -> Result<Engine, Error> {
    let mut c = Config::new();
    // Threads and shared memory are left out of the build (wasmtime's `threads` feature).
    c.consume_fuel(true)
        .wasm_component_model(true)
        .wasm_multi_memory(false)
        .max_wasm_stack(1024 * 1024);
    // Compiled on the caller's thread: wasmtime's `parallel-compilation` feature is left out.
    Engine::new(&c).map_err(|e| Error::Load(e.to_string()))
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
            let mut buf = Vec::new();
            f.seek(SeekFrom::Start(offset))?;
            f.take(u64::from(length)).read_to_end(&mut buf)?;
            Ok((Some(buf),))
        },
    )?;
    Ok(linker)
}

impl Plugin {
    /// Compile a component and link it against the contract. A file that is no component, is
    /// too large, or imports anything but the contract is refused here.
    pub fn load(wasm: &[u8], limits: &Limits) -> Result<Plugin, Error> {
        if wasm.len() > limits.wasm_bytes {
            return Err(Error::TooLarge);
        }
        let engine = engine()?;
        let component = Component::new(&engine, wasm).map_err(|e| Error::Load(format!("{e:#}")))?;
        let linker = link(&engine).map_err(|e| Error::Load(format!("{e:#}")))?;
        let pre = linker
            .instantiate_pre(&component)
            .and_then(PluginPre::new)
            .map_err(|e| Error::Load(format!("{e:#}")))?;
        Ok(Plugin { engine, pre })
    }

    /// The preview of `files[0]`, its companions after it, for the manifest's read `kind`.
    pub fn preview(&self, kind: &str, files: Vec<File>, limits: &Limits) -> Result<Preview, Error> {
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
        let mut store = Store::new(&self.engine, State::new(files, limits.memory));
        store.limiter(|s| s as &mut dyn ResourceLimiter);
        // What lifting the result may allocate here, counted by wasmtime per string and element
        // as it copies them out, so a result past it costs no more than this.
        store.set_hostcall_fuel(content::MAX_RESULT);
        store
            .set_fuel(limits.fuel)
            .map_err(|e| Error::Load(e.to_string()))?;
        let fail = |store: &Store<State>, e: wasmtime::Error| {
            if e.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel) {
                Error::OutOfFuel
            } else if e.downcast_ref::<Trap>() == Some(&Trap::HostcallFuelExhausted) {
                Error::Contract(format!(
                    "the result is larger than {} MiB",
                    content::MAX_RESULT >> 20
                ))
            } else if store.data().hit_memory {
                Error::OutOfMemory
            } else {
                Error::Trap(content::plain_error(&format!("{e:#}")))
            }
        };
        let plugin = match self.pre.instantiate(&mut store) {
            Ok(p) => p,
            Err(e) => return Err(fail(&store, e)),
        };
        let got = plugin
            .coxswain_plugin_reader()
            .call_read_file(&mut store, kind);
        let p = match got {
            Ok(Ok(p)) => p,
            Ok(Err(m)) => return Err(Error::Plugin(content::plain_error(&m))),
            Err(e) => return Err(fail(&store, e)),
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
        let mut s = State::new(Vec::new(), 100);
        assert!(s.memory_growing(0, 60, None).unwrap());
        // A second memory of the same size would pass a cap checked per memory.
        assert!(!s.memory_growing(0, 60, None).unwrap());
        assert!(s.hit_memory);
        assert!(s.memory_growing(60, 100, None).unwrap());
        assert!(!s.memory_growing(100, 101, None).unwrap());
        let mut t = State::new(Vec::new(), 0);
        assert!(t.table_growing(0, MAX_TABLE_ELEMENTS / 2, None).unwrap());
        assert!(
            !t.table_growing(0, MAX_TABLE_ELEMENTS / 2 + 1, None)
                .unwrap()
        );
    }
}
