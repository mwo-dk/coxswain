//! What no engine is handed (#1216): a function too large to compile in reasonable time, or
//! strings in an encoding other than UTF-8. The same screen in both engines, so a plugin that
//! loads on one system loads on every other.

/// What Cranelift is handed at most: the `.wasm` file, and one function's code (Cranelift's time
/// grows about with the square of a function's size, so one huge function could hold a load for
/// minutes). In this process the caps stay tight; in the apps' child process, which is stopped
/// on a deadline (`cache::deadline`) and held to `cache::CHILD_MEMORY`, they make room for the
/// interpreters other languages' toolchains embed (#1216).
pub(super) struct Caps {
    pub wasm_bytes: usize,
    pub function_bytes: u64,
    /// Cranelift on every core.
    #[cfg_attr(not(wasmtime), allow(dead_code))]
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
