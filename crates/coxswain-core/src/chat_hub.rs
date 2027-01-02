//! A built-in chat model the user names: any GGUF file on Hugging Face (or the mirror set in
//! Settings) whose architecture candle runs. Nothing about it is written into Coxswain: the
//! Hub's listing says, when the user asks for the download, which revision is newest and each
//! file's length and SHA-256; the file's own header says its architecture, its chat template
//! and the model it was made from, whose `tokenizer.json` is taken when its own repository has
//! none. Every file is checked against what the listing said, and what arrived is written down
//! beside it (`RECORD`).
//!
//! Each download goes into a folder of its own, named by the model and the first eight
//! characters of its revision, so a newer version never replaces an older one: the newest one
//! downloaded is used, and the older ones stay until the user deletes them. Nothing is
//! downloaded again unless the user asks for a newer version.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use candle_core::quantized::gguf_file;
use serde::{Deserialize, Serialize};

use crate::meaning::{Pinned, Progress};
use crate::t;

/// The architectures (`general.architecture`) the built-in models run, with candle's code for
/// each. A mixture of experts in a Qwen3 file (`qwen3moe`) runs on CUDA alone, so it is not here.
pub const ARCHITECTURES: &[&str] = &["qwen3", "qwen2", "llama", "phi3", "gemma3", "glm4"];

/// The file in a model's folder that says what was downloaded.
pub const RECORD: &str = "coxswain-model.json";
/// The most a `RECORD` is read to: a larger one is no record of ours.
const MOST_RECORD: u64 = 1 << 20;

/// The `RECORD` in `dir`, of either kind of download (this module's `Record`, a model of
/// `hub_models`): read through `fs::read_small_bytes`, at most `MOST_RECORD`.
pub(crate) fn read_record<T: serde::de::DeserializeOwned>(dir: &Path) -> Option<T> {
    serde_json::from_slice(&crate::fs::read_small_bytes(&dir.join(RECORD), MOST_RECORD).ok()?).ok()
}

/// `record` written to `dir`'s `RECORD` last, by a rename: a folder without it is an
/// unfinished download.
pub(crate) fn write_record<T: Serialize>(dir: &Path, record: &T) -> io::Result<()> {
    let part = dir.join(format!("{RECORD}.part"));
    std::fs::write(&part, serde_json::to_vec_pretty(record).map_err(io::Error::other)?)?;
    crate::fs::while_held(crate::fs::LONG, || std::fs::rename(&part, dir.join(RECORD)))
}

/// The start of every such folder's name.
pub const FOLDER: &str = "hf--";

/// Bytes of a file read to find its header; a header past them is read with four times as many.
const HEAD: u64 = 16 << 20;
pub(crate) const HEAD_MOST: u64 = 64 << 20;

/// What a model file's header may hold before candle parses it. Model files come from
/// strangers, and candle believes a header's counts and lengths up to what the whole file holds:
/// an array of a billion bytes becomes a billion values. Real headers stay far below these.
const MOST_ENTRIES: u64 = 1 << 16;
const MOST_STRING: u64 = 16 << 20;
const MOST_ITEMS: u64 = 1 << 22;
const MOST_DEPTH: usize = 2;
const MOST_KEY: u64 = 4096;
const MOST_ALIGNMENT: i128 = 1 << 16;

/// Why a header cannot be parsed yet: it goes on past what was read, or it is not one to parse.
#[derive(Debug, PartialEq)]
pub(crate) enum Unsafe {
    Short,
    NotGguf,
    /// Any other fault, in English, for a bug report.
    Bad(String),
}

impl Unsafe {
    /// What is wrong with `file`'s header, in words.
    pub(crate) fn said(self, file: &str) -> String {
        let why = match self {
            Unsafe::Short => t!("ask.gguf_short", "size" => HEAD_MOST >> 20),
            Unsafe::NotGguf => t!("ask.gguf_not"),
            Unsafe::Bad(detail) => t!("ask.gguf_bad", "detail" => detail),
        };
        t!("ask.hub_unreadable", "file" => file, "why" => why)
    }
}

/// Walks a GGUF header from where `r` stands without keeping any of it, and says whether it
/// ends within `within` bytes of the start and keeps the limits above. Every count and length
/// is checked before it is used, so a crafted header costs only the bytes it really has.
pub(crate) fn header_bounded<R: Read + Seek>(r: &mut R, within: u64) -> Result<(), Unsafe> {
    let start = r.stream_position().map_err(|_| Unsafe::Short)?;
    let end = start.saturating_add(within);
    let bad = |why: String| Err(Unsafe::Bad(why));
    struct Walk<'a, R> {
        r: &'a mut R,
        end: u64,
        wide: bool,
        items: u64,
    }
    impl<R: Read + Seek> Walk<'_, R> {
        fn bytes<const N: usize>(&mut self) -> Result<[u8; N], Unsafe> {
            let mut b = [0u8; N];
            self.r.read_exact(&mut b).map_err(|_| Unsafe::Short)?;
            self.within()?;
            Ok(b)
        }
        fn u32(&mut self) -> Result<u32, Unsafe> {
            Ok(u32::from_le_bytes(self.bytes::<4>()?))
        }
        fn len(&mut self) -> Result<u64, Unsafe> {
            Ok(if self.wide { u64::from_le_bytes(self.bytes::<8>()?) } else { u64::from(self.u32()?) })
        }
        fn within(&mut self) -> Result<(), Unsafe> {
            match self.r.stream_position() {
                Ok(at) if at <= self.end => Ok(()),
                _ => Err(Unsafe::Short),
            }
        }
        /// Moves on `n` bytes, never past `end`.
        fn skip(&mut self, n: u64) -> Result<(), Unsafe> {
            let at = self.r.stream_position().map_err(|_| Unsafe::Short)?;
            if at.checked_add(n).is_none_or(|to| to > self.end) {
                return Err(Unsafe::Short);
            }
            self.r.seek(SeekFrom::Current(n as i64)).map_err(|_| Unsafe::Short)?;
            Ok(())
        }
        fn string(&mut self) -> Result<(), Unsafe> {
            let n = self.len()?;
            if n > MOST_STRING {
                return Err(Unsafe::Bad(format!("a text of {n} bytes")));
            }
            self.skip(n)
        }
        /// Moves past an entry's key, and says whether it is `general.alignment` as candle reads
        /// keys: NULs at the end dropped.
        fn alignment_key(&mut self) -> Result<bool, Unsafe> {
            const KEY: &[u8] = b"general.alignment";
            let n = self.len()?;
            if n > MOST_KEY {
                return Err(Unsafe::Bad(format!("a key of {n} bytes")));
            }
            if n < KEY.len() as u64 {
                return self.skip(n).map(|_| false);
            }
            let at = self.r.stream_position().map_err(|_| Unsafe::Short)?;
            if at.saturating_add(n) > self.end {
                return Err(Unsafe::Short);
            }
            let mut key = vec![0u8; n as usize];
            self.r.read_exact(&mut key).map_err(|_| Unsafe::Short)?;
            while key.last() == Some(&0) {
                key.pop();
            }
            Ok(key == KEY)
        }
        /// An integer value of `kind`, or `None` for another kind (moved past all the same).
        fn integer(&mut self, kind: u32) -> Result<Option<i128>, Unsafe> {
            Ok(Some(match kind {
                0 => i128::from(self.bytes::<1>()?[0]),
                1 => i128::from(i8::from_le_bytes(self.bytes::<1>()?)),
                2 => i128::from(u16::from_le_bytes(self.bytes::<2>()?)),
                3 => i128::from(i16::from_le_bytes(self.bytes::<2>()?)),
                4 => i128::from(u32::from_le_bytes(self.bytes::<4>()?)),
                5 => i128::from(i32::from_le_bytes(self.bytes::<4>()?)),
                10 => i128::from(u64::from_le_bytes(self.bytes::<8>()?)),
                11 => i128::from(i64::from_le_bytes(self.bytes::<8>()?)),
                _ => {
                    self.value(kind, 0)?;
                    return Ok(None);
                }
            }))
        }
        /// The size on disk of a value of `kind` that has one.
        fn fixed(kind: u32) -> Option<u64> {
            match kind {
                0 | 1 | 7 => Some(1),
                2 | 3 => Some(2),
                4..=6 => Some(4),
                10..=12 => Some(8),
                _ => None,
            }
        }
        fn value(&mut self, kind: u32, depth: usize) -> Result<(), Unsafe> {
            if let Some(n) = Self::fixed(kind) {
                return self.skip(n);
            }
            match kind {
                8 => self.string(),
                9 => {
                    if depth >= MOST_DEPTH {
                        return Err(Unsafe::Bad(format!("arrays nested {} deep", depth + 1)));
                    }
                    let inner = self.u32()?;
                    let n = self.len()?;
                    self.items = self.items.saturating_add(n);
                    if self.items > MOST_ITEMS {
                        return Err(Unsafe::Bad(format!("more than {MOST_ITEMS} values")));
                    }
                    match Self::fixed(inner) {
                        Some(size) => self.skip(n.saturating_mul(size)),
                        None if inner == 8 || inner == 9 => (0..n).try_for_each(|_| self.value(inner, depth + 1)),
                        None => Err(Unsafe::Bad(format!("value type {inner}"))),
                    }
                }
                _ => Err(Unsafe::Bad(format!("value type {kind}"))),
            }
        }
    }
    let mut w = Walk { r, end, wide: true, items: 0 };
    let magic = w.u32()?;
    if magic != 0x4655_4747 {
        return Err(Unsafe::NotGguf);
    }
    w.wide = match w.u32()? {
        1 => false,
        2 | 3 => true,
        v => return bad(format!("GGUF version {v}")),
    };
    let wide = w.wide;
    let tensors = w.len()?;
    let entries = w.len()?;
    if tensors > MOST_ENTRIES || entries > MOST_ENTRIES {
        return bad(format!("{tensors} tensors and {entries} entries"));
    }
    let mut aligned = false;
    for _ in 0..entries {
        let alignment = w.alignment_key()?;
        let kind = w.u32()?;
        if !alignment {
            w.value(kind, 0)?;
            continue;
        }
        // Of two, candle keeps the last: only one is let through, so the one checked is it.
        if std::mem::replace(&mut aligned, true) {
            return bad("two alignments".into());
        }
        // candle divides by it: never 0, and a power of two as GGUF says, of a sane size.
        if let Some(a) = w.integer(kind)?.filter(|&a| a <= 0 || a > MOST_ALIGNMENT || (a & (a - 1)) != 0) {
            return bad(format!("an alignment of {a}"));
        }
    }
    for _ in 0..tensors {
        w.string()?;
        let dims = w.u32()?;
        if dims > 4 {
            return bad(format!("a tensor of {dims} dimensions"));
        }
        w.skip(u64::from(dims) * if wide { 8 } else { 4 } + 4 + 8)?;
    }
    Ok(())
}

/// A model file's header, parsed by candle once [`header_bounded`] has passed it: `within` is
/// how far the header may go, `file_len` how long the whole file is.
pub(crate) fn read_header<R: Read + Seek>(r: &mut R, within: u64, file_len: u64) -> Result<gguf_file::Content, Unsafe> {
    let start = r.stream_position().map_err(|_| Unsafe::Short)?;
    header_bounded(r, within)?;
    r.seek(SeekFrom::Start(start)).map_err(|_| Unsafe::Short)?;
    // A second guard: should candle still panic on a header the walk let through, the file is
    // refused rather than the app ended.
    let c = match caught(|| gguf_file::Content::read(r)) {
        Some(read) => read.map_err(|e| Unsafe::Bad(e.to_string()))?,
        None => return Err(Unsafe::Bad("the header cannot be read".into())),
    };
    sane(&c).map_err(Unsafe::Bad)?;
    shapes(&c).map_err(Unsafe::Bad)?;
    tensors_fit(&c, file_len).map_err(Unsafe::Bad)?;
    Ok(c)
}

/// The sizes a model's header gives that candle builds its model from, and the range each must
/// keep, as `<architecture>.<name>`: candle divides by some, allocates by others and aborts
/// past memory, which no guard can catch. Real models stay far inside.
const SIZES: &[(&str, u64, u64)] = &[
    ("attention.head_count", 1, 128),
    ("attention.head_count_kv", 1, 128),
    ("attention.key_length", 2, 512),
    ("attention.value_length", 2, 512),
    ("attention.sliding_window", 0, 1 << 20),
    ("attention.sliding_window_type", 1, 1024),
    ("block_count", 1, 1024),
    // The model is given no more than the app uses (`chat::CONTEXT`), whatever this says.
    ("context_length", 1, u32::MAX as u64),
    ("embedding_length", 1, 1 << 16),
    ("feed_forward_length", 1, 1 << 16),
    ("rope.dimension_count", 1, 4096),
    ("expert_count", 0, 1024),
    ("expert_used_count", 0, 1024),
];

/// The factors a header gives, which must be numbers above 0 and of a sane size.
const FACTORS: &[&str] = &["rope.freq_base", "rope.local_freq_base", "rope.scaling.factor", "attention.layer_norm_rms_epsilon"];

/// Whether the sizes and factors in a model's header are ones candle can build a model from
/// without dividing by 0 or asking for more memory than there is: why not, in words.
/// A whole number in a header, of any width.
pub(crate) fn int(v: &gguf_file::Value) -> Option<i128> {
    use gguf_file::Value as V;
    Some(match v {
        V::U8(n) => i128::from(*n),
        V::I8(n) => i128::from(*n),
        V::U16(n) => i128::from(*n),
        V::I16(n) => i128::from(*n),
        V::U32(n) => i128::from(*n),
        V::I32(n) => i128::from(*n),
        V::U64(n) => i128::from(*n),
        V::I64(n) => i128::from(*n),
        _ => return None,
    })
}

/// The sizes a header gives under one architecture's name (Gemma's code looks under several).
struct Sizes {
    blocks: i128,
    context: i128,
    heads: i128,
    kv: i128,
    /// A head's width, as candle's code for the architecture takes it.
    width: i128,
    embedding: i128,
    feed_forward: i128,
    rope: i128,
    experts: i128,
}

impl Sizes {
    /// Every set of sizes in `c`, with the key its head count is under.
    fn all(c: &gguf_file::Content) -> Vec<(String, Sizes)> {
        let arch = architecture(c);
        let mut out = Vec::new();
        for (k, v) in &c.metadata {
            let Some(prefix) = k.strip_suffix(".attention.head_count") else { continue };
            let get = |name: &str| c.metadata.get(&format!("{prefix}.{name}")).and_then(int).unwrap_or(0);
            let heads = int(v).unwrap_or(1).max(1);
            let embedding = get("embedding_length");
            let keys = get("attention.key_length");
            out.push((
                k.clone(),
                Sizes {
                    blocks: get("block_count"),
                    context: get("context_length"),
                    heads,
                    kv: get("attention.head_count_kv").max(1),
                    // As candle takes it: Qwen3's, Gemma's and GLM's code read the key length,
                    // the others share the embedding among the heads.
                    width: match arch {
                        "qwen3" | "gemma3" | "glm4" if keys > 0 => keys,
                        _ => embedding / heads,
                    },
                    embedding,
                    feed_forward: get("feed_forward_length"),
                    rope: get("rope.dimension_count"),
                    experts: get("expert_count"),
                },
            ));
        }
        out
    }
}

/// The architecture a header names.
fn architecture(c: &gguf_file::Content) -> &str {
    c.metadata.get("general.architecture").and_then(|v| v.to_string().ok()).map_or("", |a| a.as_str())
}

/// What candle allocates for `c` besides its weights, in values, when the model is given
/// `context` tokens (the largest of its sets of sizes): see [`memory`].
pub(crate) fn estimate(c: &gguf_file::Content, context: usize) -> u64 {
    let (arch, widest) = (architecture(c), widest_in(c));
    Sizes::all(c).iter().filter_map(|(_, s)| memory(arch, s, widest, context as i128)).max().unwrap_or(0).clamp(0, i128::from(u64::MAX)) as u64
}

/// The longest dimension of a layer's tensor in `c`.
fn widest_in(c: &gguf_file::Content) -> i128 {
    c.tensor_infos.iter().filter(|(n, _)| n.starts_with("blk.")).flat_map(|(_, i)| i.shape.dims().iter().copied()).max().unwrap_or(0) as i128
}

/// Values candle keeps for `c` beyond the file's own bytes: what [`estimate`] counts, and the
/// matrices it makes 32-bit (an F16 or BF16 matrix takes twice its bytes in memory).
pub(crate) fn beside(c: &gguf_file::Content, context: usize) -> u64 {
    use candle_core::quantized::GgmlDType as T;
    let widened: u64 = c
        .tensor_infos
        .values()
        .filter(|i| matches!(i.ggml_dtype, T::F16 | T::BF16))
        .map(|i| elements(i).unwrap_or(0) as u64 / 2)
        .fold(0u64, u64::saturating_add);
    estimate(c, context).saturating_add(widened)
}

/// Values more that candle keeps for `c` on a processor where there is room for them: its
/// matrices laid out for its quick kernels (`decoder`).
pub(crate) fn repacked(c: &gguf_file::Content) -> u64 {
    use candle_core::quantized::GgmlDType as T;
    let (q4k, q6k, q8) = repacked_bits();
    let own_output = c.tensor_infos.contains_key("output.weight");
    let head = if own_output { "output.weight" } else { "token_embd.weight" };
    c.tensor_infos
        .iter()
        .filter(|(n, i)| i.shape.dims().len() == 2 && !(own_output && *n == "token_embd.weight"))
        .map(|(n, i)| {
            let bits = match i.ggml_dtype {
                T::Q4K => q4k,
                // The output layer is only asked for one token at a time, for which x86-64's
                // kernels have no layout of Q6_K.
                T::Q6K if cfg!(target_arch = "x86_64") && n == head => 0,
                T::Q6K => q6k,
                T::Q8_0 => q8,
                // ARM's alone has these, at about their own size.
                T::Q4_0 | T::Q5K if cfg!(target_arch = "aarch64") => q4k,
                _ => 0,
            };
            (elements(i).unwrap_or(0) as u64).saturating_mul(bits) / 32
        })
        .fold(0u64, u64::saturating_add)
}

/// The same for a model not downloaded yet, by the weights of its layers and its output layer:
/// a mix of kinds as Q4_K_M files have it, a quarter of the layers and all of the output Q6_K.
pub(crate) fn repacked_about(layers: f64, head: f64) -> u64 {
    let (q4k, q6k, _) = repacked_bits();
    let head = if cfg!(target_arch = "x86_64") { 0.0 } else { head * q6k as f64 };
    ((layers * (3 * q4k + q6k) as f64 / 4.0 + head) / 32.0) as u64
}

/// Values of the keys and values of `context` tokens that [`memory`] leaves out, as it always
/// has (Qwen3's are in it, and Gemma's tables there are larger than its keys and values). Too
/// little to refuse a model that has run for, but not to lay its matrices out on top of.
fn turn(c: &gguf_file::Content, context: usize) -> u64 {
    if matches!(architecture(c), "qwen3" | "gemma3") {
        return 0;
    }
    let most = Sizes::all(c).iter().map(|(_, z)| (2 * z.blocks * z.kv * z.width).saturating_mul(z.context.min(context as i128))).max();
    most.unwrap_or(0).clamp(0, i128::from(u64::MAX)) as u64
}

/// Whether a machine of `ram_gb` GB has room for the quick kernels' layout of `c`, a file of
/// `len` bytes given `context` tokens, beside all else the model takes.
pub(crate) fn room(c: &gguf_file::Content, len: u64, context: usize, ram_gb: u64) -> bool {
    fits_memory(len, beside(c, context).saturating_add(turn(c, context)).saturating_add(repacked(c)), ram_gb)
}

/// The bits a weight takes in that layout for Q4_K, Q6_K and Q8_0, by the kernels this
/// processor has, as candle chooses them (`repack_x86.rs`'s `select` and `amx_available`,
/// `repack.rs`'s `PackedKind`): 0 where it makes none.
fn repacked_bits() -> (u64, u64, u64) {
    #[cfg(target_arch = "x86_64")]
    {
        let avx2 = is_x86_feature_detected!("avx2");
        let wide = is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512vnni");
        let vnni = wide || (avx2 && is_x86_feature_detected!("avxvnni"));
        // Only the plain AVX2 kernels ask for FMA.
        if !(vnni || (avx2 && is_x86_feature_detected!("fma"))) {
            return (0, 0, 0);
        }
        // AMX (tiles and 8-bit products) reads a prompt from a third copy, 10 bits a weight.
        let amx = cfg!(target_os = "linux") && wide && std::arch::x86_64::__cpuid_count(7, 0).edx >> 24 & 3 == 3;
        (if amx { 16 } else { 6 }, 10, if vnni { 9 } else { 0 })
    }
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::is_aarch64_feature_detected as has;
        if has!("dotprod") || has!("i8mm") { (6, 10, 9) } else { (0, 0, 0) }
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    (0, 0, 0)
}

pub(crate) fn sane(c: &gguf_file::Content) -> Result<(), String> {
    use gguf_file::Value as V;
    // By its name after the architecture, whichever that is: Gemma's code looks under several.
    let of = |name: &'static str| c.metadata.iter().filter(move |(k, _)| k.split_once('.').is_some_and(|(_, rest)| rest == name));
    for (name, lo, hi) in SIZES {
        for (k, v) in of(name) {
            match int(v) {
                Some(n) if n >= i128::from(*lo) && n <= i128::from(*hi) => {}
                Some(n) => return Err(format!("{k} is {n}, outside {lo} to {hi}")),
                None => return Err(format!("{k} is not a whole number")),
            }
        }
    }
    for name in FACTORS {
        for (k, v) in of(name) {
            let f = match v {
                V::F32(f) => f64::from(*f),
                V::F64(f) => *f,
                _ => return Err(format!("{k} is not a number")),
            };
            if !(f.is_finite() && f > 0.0 && f < 1e12) {
                return Err(format!("{k} is {f}"));
            }
        }
    }
    let (arch, widest) = (architecture(c), widest_in(c));
    for (k, z) in Sizes::all(c) {
        // The heads share the keys and values evenly.
        if z.heads % z.kv != 0 {
            return Err(format!("{} heads cannot share {} key-value heads", z.heads, z.kv));
        }
        // candle turns half of a head's width each way, GLM a quarter.
        let even = if arch == "glm4" { 4 } else { 2 };
        if z.width % even != 0 {
            return Err(format!("{k}: a head {} wide, not a multiple of {even}", z.width));
        }
        // At the most the app gives any model.
        if memory(arch, &z, widest, crate::chat::CONTEXT as i128).is_some_and(|most| most > MOST_MEMORY) {
            return Err(format!("{k}: its sizes together come to more than {MOST_MEMORY} values"));
        }
    }
    Ok(())
}

/// The values candle allocates for a model of these sizes before its weights, `None` for an
/// architecture not run: the table of turns for every position (Gemma's code makes one for
/// each layer, for 131,072 positions; Llama's for 4096) and the key-value cache Qwen3's code
/// makes for each layer on the CPU (4096 positions). A rough sum, above what candle uses, that
/// real models clear easily. The weights are not counted: they are read from the file, and
/// `tensors_fit` holds each to what the file has.
fn memory(arch: &str, z: &Sizes, widest: i128, given: i128) -> Option<i128> {
    // Llama's and Phi-3's tables are as wide as the header's rope dimensions, as candle reads them.
    let rope = if z.rope > 0 { z.rope } else { z.width };
    // The context candle is given: what the app gives on this device, no more than the header's.
    let context = z.context.min(given);
    let (positions, tables, width, cache) = match arch {
        "qwen3" => (context, 1, z.width, 4096 * z.kv * z.width * 2),
        "qwen2" | "glm4" => (context, 1, z.width, 0),
        "phi3" => (context, 1, rope, 0),
        "llama" => (4096, 1, rope, 0),
        "gemma3" => (131_072, z.blocks, z.width, 0),
        _ => return None,
    };
    // The prompt as it goes through a layer: each token by the widest matrix, a few times over.
    let prompt = context * widest * 4;
    Some(tables * positions * width + z.blocks * cache + prompt)
}

/// The most values candle may allocate for a model besides its weights: 2^32, 16 GB of floats.
/// It only stops headers no model has: whether a model fits is the machine's memory's to say
/// (`fits_memory`). Gemma 3 12B asks for 2.1 billion (a table for each of its 48 layers, and
/// the prompt); a hostile file asked for 32 billion.
const MOST_MEMORY: i128 = 1 << 32;

/// Whether every tensor candle reads has the shape the header's sizes allow: a bias or a norm
/// one row (candle adds a bias to every row of its matrix's output, so `[4096, 1, 1, 1]` would
/// become billions of values), as long as its matrix has rows; a layer's other tensors a row
/// or a matrix (experts a stack of them) no wider than the sizes make one; no dimension past
/// 2^19.
pub(crate) fn shapes(c: &gguf_file::Content) -> Result<(), String> {
    let all = Sizes::all(c);
    // The widest a layer's matrix may be: the embedding, the feed-forward twice (gate and up
    // together; 2^17 when the header gives none), every head's query, key and value together.
    let widest = all
        .iter()
        .map(|(_, z)| {
            let feed_forward = if z.feed_forward > 0 { 2 * z.feed_forward } else { 1 << 17 };
            z.embedding.max(feed_forward).max((z.heads + 2 * z.kv) * z.width)
        })
        .max()
        .unwrap_or(MOST_DIM)
        .min(MOST_DIM);
    let experts = all.iter().map(|(_, z)| z.experts).max().unwrap_or(0).max(1);
    for (name, info) in &c.tensor_infos {
        let dims = info.shape.dims();
        if dims.iter().any(|&d| d as i128 > MOST_DIM) {
            return Err(format!("tensor {name}: dimensions {dims:?}"));
        }
        if name.ends_with(".bias") || name.ends_with("norm.weight") {
            if dims.len() != 1 {
                return Err(format!("tensor {name} should be one row, is {dims:?}"));
            }
            let matrix = name.strip_suffix(".bias").and_then(|n| c.tensor_infos.get(&format!("{n}.weight")));
            if let Some(m) = matrix
                && m.shape.dims().first() != Some(&dims[0])
            {
                return Err(format!("tensor {name}: {} long, its matrix is {:?}", dims[0], m.shape.dims()));
            }
            continue;
        }
        let stacked = name.contains("_exps") && dims.len() == 3 && dims[0] as i128 <= experts;
        let matrix = if stacked { &dims[1..] } else { dims };
        if matrix.len() > 2 {
            return Err(format!("tensor {name} should be a matrix, is {dims:?}"));
        }
        if name.starts_with("blk.") && matrix.iter().any(|&d| d as i128 > widest) {
            return Err(format!("tensor {name}: {dims:?}, wider than the header's sizes allow ({widest})"));
        }
    }
    Ok(())
}

/// The longest any dimension of a tensor may be: 2^19, twice the largest vocabulary.
const MOST_DIM: i128 = 1 << 19;

/// Whether a model of `file_len` bytes, for which candle allocates `values` more, fits in a
/// machine of `ram_gb` GB (0: not known, so it may).
pub(crate) fn fits_memory(file_len: u64, values: u64, ram_gb: u64) -> bool {
    ram_gb == 0 || values.saturating_mul(4).saturating_add(file_len) <= ram_gb.saturating_mul(1 << 30)
}

/// What the user is told when `file` would not fit in this machine's memory.
pub(crate) fn too_big(file: &str, file_len: u64, values: u64) -> String {
    too_big_in(file, file_len, values, crate::setup::ram_gb())
}

/// The same for a machine of `have` GB. Rounded up: as `fits_memory` refused, it reads above.
fn too_big_in(file: &str, file_len: u64, values: u64, have: u64) -> String {
    let need = values.saturating_mul(4).saturating_add(file_len).div_ceil(1 << 30);
    t!("ask.hub_too_big", "file" => file, "need" => need.to_string(), "have" => have.to_string())
}

/// Whether every tensor `c` lists has a shape and fits in a file of `file_len` bytes from its
/// offset, no two sharing a byte: candle multiplies the dimensions without checking, so
/// `[2^32, 2^32]` wraps to 0; and a thousand tensors over the same megabyte would have it read
/// and keep a thousand megabytes from a small file.
pub(crate) fn tensors_fit(c: &gguf_file::Content, file_len: u64) -> Result<(), String> {
    let mut ranges = Vec::with_capacity(c.tensor_infos.len());
    for (name, info) in &c.tensor_infos {
        let elems = elements(info).ok_or_else(|| format!("tensor {name}: dimensions {:?}", info.shape.dims()))?;
        let block = info.ggml_dtype.block_size();
        if elems % block != 0 {
            return Err(format!("tensor {name}: {elems} values, not whole blocks of {block}"));
        }
        let range = (elems / block)
            .checked_mul(info.ggml_dtype.type_size())
            .and_then(|bytes| Some((info.offset, info.offset.checked_add(bytes as u64)?)))
            .filter(|(_, end)| c.tensor_data_offset.checked_add(*end).is_some_and(|end| end <= file_len));
        match range {
            Some(r) => ranges.push((r, name)),
            None => return Err(format!("tensor {name} goes past the end of the file")),
        }
    }
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        let (((_, end), a), ((start, _), b)) = (pair[0], pair[1]);
        if start < end {
            return Err(format!("tensors {a} and {b} share bytes"));
        }
    }
    // Apart and each in the file, so together within it; said in case one day they are not.
    let all = ranges.iter().try_fold(0u64, |n, ((start, end), _)| n.checked_add(end - start));
    if all.is_none_or(|all| all > file_len.saturating_sub(c.tensor_data_offset)) {
        return Err("the tensors together are larger than the file".into());
    }
    Ok(())
}

/// A tensor's values: its dimensions multiplied, each at least 1, `None` past what a number holds.
pub(crate) fn elements(info: &gguf_file::TensorInfo) -> Option<usize> {
    info.shape.dims().iter().try_fold(1usize, |n, &d| if d == 0 { None } else { n.checked_mul(d) })
}

/// Work under way whose panics are caught: in this thread, and in all (candle's workers panic
/// in rayon's threads, unnamed, and the panic comes back to the caller).
static CAUGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

thread_local! {
    static CAUGHT_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a panic in this thread is not shown: caught here, or in a worker (an unnamed thread,
/// or rayon's) while some work is caught. A named thread of the app's own is still shown.
fn quiet_here() -> bool {
    CAUGHT_HERE.get()
        || (CAUGHT.load(std::sync::atomic::Ordering::SeqCst) > 0 && std::thread::current().name().is_none_or(|n| n.starts_with("rayon")))
}

/// `work`, a panic in it caught: `None` then. The panic hook is not called for it, since the
/// terminal app's gives the terminal back as if the program ended (as `preview::parquet_rows`).
/// A panic that ends the program is still shown.
pub(crate) fn caught<T>(work: impl FnOnce() -> T) -> Option<T> {
    static QUIET: std::sync::Once = std::sync::Once::new();
    QUIET.call_once(|| {
        let loud = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            if !quiet_here() {
                loud(panic);
            }
        }));
    });
    let was = CAUGHT_HERE.replace(true);
    CAUGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok();
    CAUGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    CAUGHT_HERE.set(was);
    got
}

/// A file downloaded, as it arrived.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fetched {
    pub repo: String,
    pub revision: String,
    pub name: String,
    pub sha256: String,
    pub len: u64,
}

/// What a downloaded model is: its file and tokenizer, and what its header says that the
/// choices need before it is loaded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub gguf: Fetched,
    pub tokenizer: Fetched,
    pub facts: Facts,
    /// When it was downloaded, in seconds since 1970: the newest is used.
    pub downloaded: u64,
}

/// What a model's header says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub architecture: String,
    /// Tokens it was trained to see.
    pub context: usize,
    /// Millions of weights in its layers, and in its output layer (`chat::Model`).
    pub layers: f64,
    pub head: f64,
    /// Its template turns thinking off when told to: a hybrid model.
    pub hybrid: bool,
    /// The repository of the model it was made from, when the header names one.
    #[serde(default)]
    pub base: Option<String>,
    /// Values candle keeps for it beyond the file's bytes (`beside`), with the context it is
    /// given on the processor: `chat::Model`'s memory counts them.
    #[serde(default)]
    pub memory: u64,
    /// The keys and values `memory` leaves out (`turn`).
    #[serde(default)]
    pub turn: u64,
}

impl Facts {
    /// The facts of a header read; an architecture the built-in models cannot run is refused.
    pub fn of(c: &gguf_file::Content, file: &str) -> Result<Facts, String> {
        let text = |k: &str| c.metadata.get(k).and_then(|v| v.to_string().ok()).cloned();
        let architecture = text("general.architecture").unwrap_or_default();
        if !ARCHITECTURES.contains(&architecture.as_str()) {
            return Err(t!("ask.hub_unsupported", "file" => file, "arch" => if architecture.is_empty() { "?" } else { architecture.as_str() }, "archs" => ARCHITECTURES.join(", ")));
        }
        let context = c
            .metadata
            .get(&format!("{architecture}.context_length"))
            .and_then(|v| v.to_u64().ok())
            .unwrap_or(0) as usize;
        let (mut layers, mut head, mut embed) = (0f64, 0f64, 0f64);
        for (name, info) in &c.tensor_infos {
            let n = elements(info).unwrap_or(0) as f64 / 1e6;
            if name.starts_with("blk.") {
                layers += n;
            } else if name == "output.weight" {
                head = n;
            } else if name == "token_embd.weight" {
                embed = n;
            }
        }
        // Without an output layer of its own, the model writes through its embedding.
        if head == 0.0 {
            head = embed;
        }
        let hybrid = text("tokenizer.chat_template").is_some_and(|t| t.contains("enable_thinking"));
        let base = text("general.base_model.0.repo_url").and_then(|u| repo_of_url(&u));
        Ok(Facts { architecture, context, layers, head, hybrid, base, memory: beside(c, crate::chat::context_on(true)), turn: turn(c, crate::chat::context_on(true)) })
    }

    /// Memory the machine should have for a model of `bytes`, in GB: twice its weights and
    /// room for the rest, rounded up to a size machines come in (8, 16, 32 …). The built-in
    /// suggestions come out at their own: 1.1 GB needs 8, 2.5 GB 16, 9 GB 32.
    pub fn ram(bytes: u64) -> u64 {
        Facts::ram_with(bytes, 0)
    }

    /// The same, with `beside` bytes more that candle keeps (its tables), added once.
    pub fn ram_with(bytes: u64, beside: u64) -> u64 {
        let need = 2.0 * bytes as f64 / 1e9 + beside as f64 / 1e9 + 4.0;
        (need.ceil() as u64).next_power_of_two().max(8)
    }
}

/// `owner/name` of a model page's address (`https://huggingface.co/Qwen/Qwen3-4B`).
fn repo_of_url(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let mut parts = rest.split('/').skip(1).filter(|p| !p.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    valid_repo(&format!("{owner}/{name}")).then(|| format!("{owner}/{name}"))
}

/// Whether `repo` is `owner/name` as the Hub writes them.
pub(crate) fn valid_repo(repo: &str) -> bool {
    // No `--`, and no `-` at either end of a part: `--` separates the parts of a model's folder
    // name (`prefix`), and `a-/b` and `a/-b` would both be `a---b`. The Hub allows neither.
    let ok = |p: &str| !p.is_empty() && p != "." && p != ".." && !p.contains("--") && !p.starts_with('-') && !p.ends_with('-') && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    repo.split_once('/').is_some_and(|(o, n)| ok(o) && ok(n))
}

/// Whether `file` is a path in a repository that a model's folder can hold: no `..`, no root.
pub(crate) fn valid_file(file: &str) -> bool {
    // No `--` (the folder name's separator, `prefix`), and nothing an address would have to escape.
    !file.is_empty()
        && !file.starts_with('/')
        && !file.contains("--")
        && file.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+/".contains(c))
        && file.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.starts_with('-') && !p.ends_with('-'))
}

/// A model the user named: a repository on the Hub and, when known, a GGUF file in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub repo: String,
    pub file: Option<String>,
}

impl Name {
    /// What the user typed: `owner/name`, `owner/name/file.gguf`, the page's address or a file's
    /// (`…/blob/main/file.gguf`, `…/resolve/main/file.gguf`), `hf.co/owner/name`, with or without
    /// `builtin:` before it.
    pub fn parse(input: &str) -> Result<Name, String> {
        Name::parse_as(input, Some(".gguf")).map_err(|_| t!("ask.hub_bad_name", "name" => input.trim()))
    }

    /// The same for another kind of model: `ending` is what its file's name ends with (`None`:
    /// the name has a repository only, no file). The error is for the caller to word.
    pub(crate) fn parse_as(input: &str, ending: Option<&str>) -> Result<Name, ()> {
        let bad = || ();
        let mut s = input.trim().trim_start_matches(crate::chat::PREFIX);
        if let Some((_, rest)) = s.split_once("://") {
            s = rest.split_once('/').map_or("", |(_, path)| path);
        } else if let Some(rest) = ["hf.co/", "huggingface.co/", "www.huggingface.co/"].iter().find_map(|h| s.strip_prefix(h)) {
            s = rest;
        }
        let s = s.split(['?', '#']).next().unwrap_or_default().trim_matches('/');
        let parts: Vec<&str> = s.split('/').collect();
        if parts.len() < 2 {
            return Err(bad());
        }
        let repo = format!("{}/{}", parts[0], parts[1]);
        // A file's page or address has `blob/<revision>/` or `resolve/<revision>/` before its path.
        let rest = match parts.get(2) {
            Some(&("blob" | "resolve" | "tree")) if parts.len() >= 4 => &parts[4.min(parts.len())..],
            _ => &parts[2..],
        };
        let file = (!rest.is_empty()).then(|| rest.join("/"));
        let file_ok = |f: &str| valid_file(f) && ending.is_some_and(|e| f.to_lowercase().ends_with(e));
        if !valid_repo(&repo) || file.as_deref().is_some_and(|f| !file_ok(f)) {
            return Err(bad());
        }
        Ok(Name { repo, file })
    }

    /// `ask_model` for it, when it names a file.
    pub fn key(&self) -> Option<String> {
        Some(format!("{}{}/{}", crate::chat::PREFIX, self.repo, self.file.as_ref()?))
    }
}

/// The start of the folders of `repo`'s `file`: `hf--owner--name--file.gguf--`, a folder of the
/// repository's written with `--` too.
pub fn prefix(repo: &str, file: &str) -> String {
    format!("{FOLDER}{}--{}--", repo.replace('/', "--"), file.replace('/', "--"))
}

/// Every folder of `repo`'s `file` in `models`, whole or not: its prefix and eight characters
/// of a revision, nothing more (so another file whose name starts the same is not taken).
pub fn folders_of(models: &Path, repo: &str, file: &str) -> Vec<PathBuf> {
    let start = prefix(repo, file);
    let Ok(rd) = std::fs::read_dir(models) else { return vec![] };
    rd.flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix(&start).is_some_and(|rev| rev.len() == 8 && rev.chars().all(|c| c.is_ascii_alphanumeric()))
        })
        .map(|e| e.path())
        .collect()
}

/// The newest download of `repo`'s `file` in `models` that is whole, with its record.
pub fn newest_in(models: &Path, repo: &str, file: &str) -> Option<(PathBuf, Record)> {
    folders_of(models, repo, file)
        .into_iter()
        .filter_map(|d| Some((d.clone(), whole(&d)?)))
        .filter(|(_, r)| r.gguf.repo == repo && r.gguf.name == file)
        .max_by_key(|(_, r)| r.downloaded)
}

/// The record of the download in `dir`, when it is whole: its record read, its files there
/// at their lengths.
pub fn whole(dir: &Path) -> Option<Record> {
    let r: Record = read_record(dir)?;
    let there = |f: &Fetched| std::fs::metadata(dir.join(&f.name)).is_ok_and(|m| m.len() == f.len);
    // A tokenizer without a file is the weights file's own (`gguf_tokenizer`).
    (there(&r.gguf) && (r.tokenizer.name.is_empty() || there(&r.tokenizer))).then_some(r)
}

/// Every whole download in `models`, with its folder: what the choices list beside the
/// suggestions, and what the list of models on the disk names.
pub fn all_in(models: &Path) -> Vec<(PathBuf, Record)> {
    let Ok(rd) = std::fs::read_dir(models) else { return vec![] };
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(FOLDER))
        .filter_map(|e| Some((e.path(), whole(&e.path())?)))
        .collect()
}

/// A file in a repository, as the Hub lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct HubFile {
    pub name: String,
    pub size: u64,
    /// Files kept in LFS (the weights) have their SHA-256 listed; small ones in git do not.
    pub sha256: Option<String>,
}

#[derive(Deserialize)]
struct Listing {
    /// The repository's name as the Hub spells it.
    #[serde(default)]
    id: Option<String>,
    sha: String,
    #[serde(default)]
    siblings: Vec<Sibling>,
}

#[derive(Deserialize)]
struct Sibling {
    rfilename: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    sha256: String,
    size: u64,
}

pub(crate) fn agent(hub: &str) -> ureq::Agent {
    crate::meaning::agent(|b| {
        b.https_only(hub.starts_with("https://"))
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
    })
}

/// The newest revision of `repo` on `hub` and its files.
pub(crate) fn listing(hub: &str, repo: &str) -> Result<(String, Vec<HubFile>), String> {
    listing_as(hub, repo).map(|(_, sha, files)| (sha, files))
}

/// The same, with the repository's name as the Hub spells it (its case), when that is the name
/// typed in other case.
pub(crate) fn listing_as(hub: &str, repo: &str) -> Result<(String, String, Vec<HubFile>), String> {
    crate::meaning::check_hub(hub)?;
    let url = format!("{hub}/api/models/{repo}/revision/main?blobs=true");
    let mut res = agent(hub).get(&url).call().map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
    match res.status().as_u16() {
        401 | 403 => return Err(t!("ask.hub_login", "repo" => repo)),
        404 => return Err(t!("ask.hub_not_found", "repo" => repo, "host" => crate::meaning::hub_shown(hub))),
        s if s >= 400 => return Err(crate::meaning::fetch_failed(hub, format!("HTTP {s}")).to_string()),
        _ => {}
    }
    let body = res.body_mut().with_config().limit(32 << 20).read_to_vec().map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
    let l: Listing = serde_json::from_slice(&body).map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
    // A commit's hash: hexadecimal, as the folders and the settings carry its first eight characters.
    if l.sha.len() < 8 || !l.sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(crate::meaning::fetch_failed(hub, "no revision").to_string());
    }
    let files = l
        .siblings
        .into_iter()
        .filter(|s| valid_file(&s.rfilename))
        .map(|s| HubFile {
            size: s.lfs.as_ref().map(|l| l.size).or(s.size).unwrap_or(0),
            sha256: s.lfs.map(|l| l.sha256.to_lowercase()).filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())),
            name: s.rfilename,
        })
        .collect();
    let canonical = l.id.filter(|id| id.eq_ignore_ascii_case(repo) && valid_repo(id)).unwrap_or_else(|| repo.to_string());
    Ok((canonical, l.sha, files))
}

/// Whether the built-in models can take `name` among a repository's files: a GGUF file in one
/// piece, not a picture encoder (`mmproj`) and not of a quantisation candle cannot read (IQ, TQ).
pub fn offered(name: &str) -> bool {
    let n = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let quant_unread = n
        .split(['-', '.', '_'])
        .any(|w| (w.starts_with("iq") || w.starts_with("tq")) && w[2..].starts_with(|c: char| c.is_ascii_digit()));
    valid_file(name) && n.ends_with(".gguf") && !n.contains("mmproj") && !split_part(&n) && !quant_unread
}

/// `…-00001-of-00003.gguf`: one part of a model split over several files.
fn split_part(name: &str) -> bool {
    let n = name.to_lowercase();
    n.split_once("-of-").is_some_and(|(a, b)| a.rsplit('-').next().is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())) && b.trim_end_matches(".gguf").chars().all(|c| c.is_ascii_digit()))
}

/// The GGUF files of `repo` the built-in models can take, with their sizes, smallest first:
/// what the user picks from after naming a repository.
pub fn gguf_files(repo: &str) -> Result<Vec<HubFile>, String> {
    gguf_files_from(&crate::meaning::hub(), repo)
}

pub(crate) fn gguf_files_from(hub: &str, repo: &str) -> Result<Vec<HubFile>, String> {
    if !valid_repo(repo) {
        return Err(t!("ask.hub_bad_name", "name" => repo));
    }
    let (_, files) = listing(hub, repo)?;
    let mut ggufs: Vec<HubFile> = files.into_iter().filter(|f| offered(&f.name)).collect();
    if ggufs.is_empty() {
        return Err(t!("ask.hub_no_gguf", "repo" => repo));
    }
    ggufs.sort_by_key(|f| f.size);
    Ok(ggufs)
}

/// The start of `repo`'s `file` at `revision`, enough to read its header: what it says, and
/// the values candle would keep beside it on the device this machine would run it on.
fn header(hub: &str, repo: &str, revision: &str, file: &str, size: u64) -> Result<(Facts, u64, gguf_file::Content), String> {
    let url = format!("{hub}/{repo}/resolve/{revision}/{file}");
    let mut want = HEAD.min(size.max(1));
    loop {
        let res = agent(hub)
            .get(&url)
            .header("Range", &format!("bytes=0-{}", want - 1))
            .call()
            .map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
        if res.status().as_u16() >= 400 {
            return Err(crate::meaning::fetch_failed(hub, format!("HTTP {}", res.status().as_u16())).to_string());
        }
        // A server that sends the whole file is read only as far as asked.
        let mut head = Vec::new();
        res.into_body()
            .into_reader()
            .take(want)
            .read_to_end(&mut head)
            .map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
        match read_header(&mut io::Cursor::new(&head), head.len() as u64, size) {
            Ok(c) => {
                // On the processor alone (a Mac's setting) it is given less, as it is loaded.
                let cpu_only = !crate::chat::metal(false) || crate::config::Config::load().is_ok_and(|c| c.search.meaning_device == "cpu");
                return Ok((Facts::of(&c, file)?, beside(&c, crate::chat::context_on(cpu_only)), c));
            }
            // The header goes on past what was read: four times as much, up to `HEAD_MOST`.
            Err(Unsafe::Short) if (head.len() as u64) == want && want < HEAD_MOST.min(size) => want = (want * 4).min(HEAD_MOST).min(size),
            Err(e) => return Err(e.said(file)),
        }
    }
}

/// Where the tokenizer comes from: the repository's own `tokenizer.json`, else that of the
/// model the file was made from (its header's base model), else (`None`) the file's own header,
/// built from `own`, its header (`gguf_tokenizer`): why not, when it cannot be.
fn tokenizer(hub: &str, repo: &str, revision: &str, files: &[HubFile], base: Option<&str>, own: &gguf_file::Content) -> Result<Option<(String, String, HubFile)>, String> {
    const NAME: &str = "tokenizer.json";
    if let Some(f) = files.iter().find(|f| f.name == NAME) {
        return Ok(Some((repo.to_string(), revision.to_string(), f.clone())));
    }
    // A base behind a login, not there or without one is no fault: the file's own tokenizer is
    // next. A fault of the network is one.
    // `Err(why, fault)`: the base gave none; a fault is the network's, which stops the download.
    let from_base = || -> Result<(String, String, HubFile), (Option<String>, bool)> {
        let base = base.filter(|b| *b != repo).ok_or((None, false))?;
        let (rev, files) = listing(hub, base).map_err(|e| {
            let gone = e == t!("ask.hub_login", "repo" => base) || e == t!("ask.hub_not_found", "repo" => base, "host" => crate::meaning::hub_shown(hub));
            (Some(e), !gone)
        })?;
        let f = files.into_iter().find(|f| f.name == NAME).ok_or((None, false))?;
        // A gated repository may list its files and still refuse them without a login: asked
        // for one byte now, not after the weights are downloaded.
        match probe(hub, base, &rev, &f.name) {
            Ok(true) => Ok((base.to_string(), rev, f)),
            Ok(false) => Err((None, false)),
            Err(e) => Err((Some(e), true)),
        }
    };
    let why = match from_base() {
        Ok(found) => return Ok(Some(found)),
        Err((Some(e), true)) => return Err(e),
        Err((why, _)) => why,
    };
    match crate::gguf_tokenizer::build(own) {
        Ok(_) => Ok(None),
        Err(own) => {
            let said = t!("ask.hub_no_tokenizer", "repo" => repo, "base" => base.unwrap_or("?"));
            let own = t!("ask.gguf_bad", "detail" => own);
            let why: Vec<String> = why.into_iter().chain([t!("ask.hub_own", "why" => own)]).collect();
            Err(format!("{said} ({})", why.join("; ")))
        }
    }
}

/// Whether `file` of `repo` can be downloaded: `false` for a login or a file not there, a fault
/// of the network or the server said.
fn probe(hub: &str, repo: &str, revision: &str, file: &str) -> Result<bool, String> {
    let url = format!("{hub}/{repo}/resolve/{revision}/{file}");
    let res = agent(hub).get(&url).header("Range", "bytes=0-0").call().map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
    match res.status().as_u16() {
        401 | 403 | 404 => Ok(false),
        s if s >= 400 => Err(crate::meaning::fetch_failed(hub, format!("HTTP {s}")).to_string()),
        _ => Ok(true),
    }
}

/// What to type for a model from Hugging Face, where it comes from and where it goes, and the
/// architectures the built-in models run: under *A model from Hugging Face* in both apps.
pub fn hint(cfg: &crate::config::SearchConfig) -> String {
    let folder = crate::models::folder().map(|p| p.display().to_string()).unwrap_or_default();
    t!("settings.ask_hub_hint", "host" => crate::meaning::hub_host_of(cfg), "folder" => folder, "archs" => ARCHITECTURES.join(", "))
}

/// Download `repo`'s `file` from the address models come from into the built-in models'
/// folder (`newer`: a newer version, if there is one; else only when none is there). Its folder.
pub fn download(repo: &str, file: &str, newer: bool, p: &Progress) -> io::Result<PathBuf> {
    let models = crate::models::folder().ok_or_else(|| io::Error::other("no cache folder"))?;
    download_from(&crate::meaning::hub(), &models, repo, file, newer, p)
}

pub(crate) fn download_from(hub: &str, models: &Path, repo: &str, file: &str, newer: bool, p: &Progress) -> io::Result<PathBuf> {
    let have = newest_in(models, repo, file);
    if let Some((dir, _)) = have.as_ref().filter(|_| !newer) {
        return Ok(dir.clone());
    }
    if !valid_repo(repo) || !valid_file(file) {
        return Err(io::Error::other(t!("ask.hub_bad_name", "name" => format!("{repo}/{file}"))));
    }
    if split_part(file) {
        return Err(io::Error::other(t!("ask.hub_split", "file" => file)));
    }
    let (revision, files) = listing(hub, repo).map_err(io::Error::other)?;
    let Some(gguf) = files.iter().find(|f| f.name == file) else {
        let ggufs: Vec<&str> = files.iter().filter(|f| offered(&f.name)).map(|f| f.name.as_str()).collect();
        return Err(io::Error::other(t!("ask.hub_no_file", "repo" => repo, "file" => file, "files" => if ggufs.is_empty() { "-".into() } else { ggufs.join(", ") })));
    };
    // Weights are in LFS, which lists their SHA-256: without one there is nothing to check them by.
    if gguf.sha256.is_none() {
        return Err(io::Error::other(t!("models.not_expected", "file" => file)));
    }
    // The same file as the one there: nothing to download.
    if let Some((dir, _)) = have.filter(|(_, r)| gguf.sha256.as_deref() == Some(r.gguf.sha256.as_str())) {
        return Ok(dir);
    }
    let (facts, values, header_of) = header(hub, repo, &revision, file, gguf.size).map_err(io::Error::other)?;
    // Nothing is downloaded that this machine could not hold.
    if !fits_memory(gguf.size, values, crate::setup::ram_gb()) {
        return Err(io::Error::other(too_big(file, gguf.size, values)));
    }
    let tok = tokenizer(hub, repo, &revision, &files, facts.base.as_deref(), &header_of).map_err(io::Error::other)?;
    let dir = models.join(format!("{}{}", prefix(repo, file), &revision[..8]));
    let mut wants = vec![Pinned { repo, revision: &revision, name: file, sha: gguf.sha256.as_deref(), len: gguf.size }];
    if let Some((tok_repo, tok_rev, tok)) = &tok {
        wants.push(Pinned { repo: tok_repo, revision: tok_rev, name: &tok.name, sha: tok.sha256.as_deref(), len: tok.size });
    }
    let shas = crate::meaning::fetch_from(hub, &dir, &wants, p)?;
    // No name: the tokenizer is built from the weights file's header each time it is loaded.
    let tokenizer = match tok {
        Some((repo, revision, t)) => Fetched { repo, revision, name: t.name, sha256: shas[1].clone(), len: t.size },
        None => Fetched { repo: String::new(), revision: String::new(), name: String::new(), sha256: String::new(), len: 0 },
    };
    let record = Record {
        gguf: Fetched { repo: repo.into(), revision: revision.clone(), name: file.into(), sha256: shas[0].clone(), len: gguf.size },
        tokenizer,
        facts,
        downloaded: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    };
    write_record(&dir, &record)?;
    Ok(dir)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use candle_core::quantized::{gguf_file::Value, QTensor};
    use candle_core::{Device, Tensor};

    #[test]
    fn a_name_is_read_however_it_is_written() {
        let n = |s: &str| Name::parse(s).map(|n| (n.repo, n.file));
        let file = |r: &str, f: &str| Ok((r.to_string(), Some(f.to_string())));
        assert_eq!(n("unsloth/Qwen3-4B-GGUF"), Ok(("unsloth/Qwen3-4B-GGUF".into(), None)));
        assert_eq!(n(" builtin:unsloth/Qwen3-4B-GGUF/Qwen3-4B-Q4_K_M.gguf "), file("unsloth/Qwen3-4B-GGUF", "Qwen3-4B-Q4_K_M.gguf"));
        assert_eq!(n("https://huggingface.co/unsloth/Qwen3-4B-GGUF/blob/main/Qwen3-4B-Q4_K_M.gguf"), file("unsloth/Qwen3-4B-GGUF", "Qwen3-4B-Q4_K_M.gguf"));
        assert_eq!(n("https://huggingface.co/unsloth/Qwen3-4B-GGUF/resolve/main/Q4/Qwen3-4B-Q4_K_M.gguf?download=true"), file("unsloth/Qwen3-4B-GGUF", "Q4/Qwen3-4B-Q4_K_M.gguf"));
        assert_eq!(n("hf.co/bartowski/Llama-3.2-3B-Instruct-GGUF"), Ok(("bartowski/Llama-3.2-3B-Instruct-GGUF".into(), None)));
        assert_eq!(n("https://huggingface.co/Qwen/Qwen3-4B"), Ok(("Qwen/Qwen3-4B".into(), None)));
        for bad in ["", "qwen3:8b", "llama3", "a/b/model.safetensors", "../x/y.gguf", "a/b/../../etc.gguf", "a b/c", "a/b/c\\d.gguf", "a-/b/c.gguf", "a/-b/c.gguf", "a/b/x-/c.gguf", "a/b/-c.gguf"] {
            assert!(Name::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(Name::parse("a/b/c.gguf").unwrap().key().as_deref(), Some("builtin:a/b/c.gguf"));
        assert_eq!(Name::parse("a/b").unwrap().key(), None);
    }

    #[test]
    fn only_files_candle_reads_are_offered() {
        for yes in ["Qwen3-4B-Q4_K_M.gguf", "Q8/model-Q8_0.gguf", "phi-3-mini-4k-instruct-q4.gguf", "Llama-3.2-1B-Instruct-f16.gguf"] {
            assert!(offered(yes), "{yes}");
        }
        for no in ["Qwen3-4B-IQ4_XS.gguf", "Qwen3-4B-UD-IQ1_M.gguf", "model-00001-of-00003.gguf", "mmproj-F16.gguf", "README.md", "model.TQ1_0.gguf", "imatrix_unsloth.gguf_file"] {
            assert!(!offered(no), "{no}");
        }
    }

    #[test]
    fn the_memory_wanted_matches_the_suggestions() {
        assert_eq!(Facts::ram(1_107_409_472), 8);
        assert_eq!(Facts::ram(2_497_281_120), 16);
        assert_eq!(Facts::ram(9_001_753_984), 32);
        assert_eq!(Facts::ram(20_000_000_000), 64);
    }

    /// A tiny Qwen3 (one layer, eight numbers wide) in a GGUF file, its tokenizer, and its
    /// template: a model that runs, written here, so no test downloads one.
    /// The sizes of [`tiny_model`].
    pub(crate) struct Tiny {
        pub vocab: usize,
        pub hidden: usize,
        pub heads: u32,
        pub kv: u32,
        pub dim: u32,
        pub ffn: usize,
    }

    pub(crate) const TINY: Tiny = Tiny { vocab: 40, hidden: 8, heads: 2, kv: 1, dim: 4, ffn: 16 };

    pub(crate) fn tiny_model(arch: &str, template: &str) -> (Vec<u8>, Vec<u8>) {
        tiny_model_with(arch, template, vec![])
    }

    /// The same with more entries in its header (its own tokenizer's, say).
    pub(crate) fn tiny_model_with(arch: &str, template: &str, extra: Vec<(String, Value)>) -> (Vec<u8>, Vec<u8>) {
        let Tiny { vocab, hidden, heads, kv, dim, ffn } = TINY;
        let d = Device::Cpu;
        let t = |rows: usize, cols: usize, seed: f32| {
            let v: Vec<f32> = (0..rows * cols).map(|i| ((i as f32 * 0.37 + seed).sin()) * 0.2).collect();
            QTensor::quantize(&Tensor::from_vec(v, (rows, cols), &d).unwrap(), candle_core::quantized::GgmlDType::F32).unwrap()
        };
        let ones = |n: usize| QTensor::quantize(&Tensor::ones(n, candle_core::DType::F32, &d).unwrap(), candle_core::quantized::GgmlDType::F32).unwrap();
        let q = (heads * dim) as usize;
        let k = (kv * dim) as usize;
        let tensors = vec![
            ("token_embd.weight".to_string(), t(vocab, hidden, 0.1)),
            ("output_norm.weight".into(), ones(hidden)),
            ("output.weight".into(), t(vocab, hidden, 0.7)),
            ("blk.0.attn_norm.weight".into(), ones(hidden)),
            ("blk.0.ffn_norm.weight".into(), ones(hidden)),
            ("blk.0.attn_q.weight".into(), t(q, hidden, 1.1)),
            ("blk.0.attn_k.weight".into(), t(k, hidden, 1.3)),
            ("blk.0.attn_v.weight".into(), t(k, hidden, 1.5)),
            ("blk.0.attn_output.weight".into(), t(hidden, q, 1.7)),
            ("blk.0.attn_q_norm.weight".into(), ones(dim as usize)),
            ("blk.0.attn_k_norm.weight".into(), ones(dim as usize)),
            ("blk.0.ffn_gate.weight".into(), t(ffn, hidden, 1.9)),
            ("blk.0.ffn_up.weight".into(), t(ffn, hidden, 2.1)),
            ("blk.0.ffn_down.weight".into(), t(hidden, ffn, 2.3)),
        ];
        let mut md: Vec<(String, Value)> = vec![
            ("general.architecture".into(), Value::String(arch.into())),
            ("general.base_model.0.repo_url".into(), Value::String("https://huggingface.co/org/base".into())),
            ("general.dtype".into(), Value::U32(0)),
            (format!("{arch}.attention.head_count"), Value::U32(heads)),
            (format!("{arch}.attention.head_count_kv"), Value::U32(kv)),
            (format!("{arch}.attention.key_length"), Value::U32(dim)),
            (format!("{arch}.block_count"), Value::U32(1)),
            (format!("{arch}.embedding_length"), Value::U32(hidden as u32)),
            (format!("{arch}.context_length"), Value::U32(512)),
            (format!("{arch}.attention.layer_norm_rms_epsilon"), Value::F32(1e-6)),
            (format!("{arch}.rope.freq_base"), Value::F32(10000.0)),
            ("tokenizer.ggml.eos_token_id".into(), Value::U32(1)),
            ("tokenizer.chat_template".into(), Value::String(template.into())),
        ];
        md.extend(extra);
        let mut gguf = io::Cursor::new(Vec::new());
        let md_ref: Vec<(&str, &Value)> = md.iter().map(|(k, v)| (k.as_str(), v)).collect();
        let t_ref: Vec<(&str, &QTensor)> = tensors.iter().map(|(k, v)| (k.as_str(), v)).collect();
        gguf_file::write(&mut gguf, &md_ref, &t_ref).unwrap();
        // A word-level tokenizer: the turn marks, then words, the rest unknown.
        let mut words = vec!["<unk>", "<|im_end|>", "<|im_start|>", "<|endoftext|>", "system", "user", "assistant"];
        words.extend(["the", "rocket", "is", "named", "tern", "what", "called", "?", ".", "sources", ":", "[1]"]);
        let vocab_json: serde_json::Map<String, serde_json::Value> = words.iter().enumerate().map(|(i, w)| (w.to_string(), (i as u64).into())).collect();
        let special = |id: usize, w: &str| serde_json::json!({ "id": id, "content": w, "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true });
        let tok = serde_json::json!({
            "version": "1.0",
            "truncation": null,
            "padding": null,
            "added_tokens": [special(1, "<|im_end|>"), special(2, "<|im_start|>"), special(3, "<|endoftext|>")],
            "normalizer": { "type": "Lowercase" },
            "pre_tokenizer": { "type": "Whitespace" },
            "post_processor": null,
            "decoder": { "type": "WordPiece", "prefix": "##", "cleanup": true },
            "model": { "type": "WordLevel", "vocab": vocab_json, "unk_token": "<unk>" }
        });
        (gguf.into_inner(), serde_json::to_vec(&tok).unwrap())
    }

    pub(crate) const CHATML: &str = "{% for m in messages %}<|im_start|>{{ m.role }}\n{{ m.content }}<|im_end|>\n{% endfor %}{% if add_generation_prompt %}<|im_start|>assistant\n{% if enable_thinking is defined and not enable_thinking %}<think>\n\n</think>\n\n{% endif %}{% endif %}";

    /// A Hub on this machine: the listing of each repository in `repos` (name, files), and
    /// each file's bytes, a range of them when asked for one. The paths asked come back on
    /// the channel.
    pub(crate) fn hub(repos: Vec<(&'static str, &'static str, Vec<(&'static str, Vec<u8>, bool)>)>) -> (String, std::sync::mpsc::Receiver<String>) {
        hub_gated(repos, &[])
    }

    /// The same Hub, where the files named in `gated` (`owner/repository/file`) are listed but
    /// refused with 401 when asked for, as a repository behind a login does. A repository's
    /// listing is found by its name in any case, as the Hub does.
    pub(crate) fn hub_gated(repos: Vec<(&'static str, &'static str, Vec<(&'static str, Vec<u8>, bool)>)>, gated: &'static [&'static str]) -> (String, std::sync::mpsc::Receiver<String>) {
        use sha2::Digest;
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                let (mut h, mut range) = (String::new(), None);
                while r.read_line(&mut h).is_ok_and(|n| n > 2) {
                    if let Some(v) = h.to_lowercase().strip_prefix("range: bytes=0-") {
                        range = v.trim().parse::<usize>().ok();
                    }
                    h.clear();
                }
                tx.send(path.clone()).ok();
                let mut body: Option<Vec<u8>> = None;
                let mut refused = false;
                for (repo, rev, files) in &repos {
                    if path.to_lowercase() == format!("/api/models/{repo}/revision/main?blobs=true").to_lowercase() {
                        let siblings: Vec<serde_json::Value> = files
                            .iter()
                            .map(|(n, b, lfs)| {
                                let sha: String = sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect();
                                if *lfs { serde_json::json!({ "rfilename": n, "size": b.len(), "lfs": { "sha256": sha, "size": b.len() } }) } else { serde_json::json!({ "rfilename": n, "size": b.len() }) }
                            })
                            .collect();
                        body = Some(serde_json::to_vec(&serde_json::json!({ "id": repo, "sha": rev, "siblings": siblings })).unwrap());
                    }
                    for (n, b, _) in files {
                        if path == format!("/{repo}/resolve/{rev}/{n}") && gated.contains(&format!("{repo}/{n}").as_str()) {
                            refused = true;
                        } else if path == format!("/{repo}/resolve/{rev}/{n}") {
                            body = Some(range.map_or(b.clone(), |end| b[..(end + 1).min(b.len())].to_vec()));
                        }
                    }
                }
                let (status, body) = match body {
                    _ if refused => ("401 Unauthorized", b"{}".to_vec()),
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", b"{}".to_vec()),
                };
                let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = c.write_all(&body);
            }
        });
        (url, rx)
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-hub-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A file named by the user is downloaded with the base model's tokenizer, checked, and
    /// written down; asked again it is not downloaded again; a newer version goes beside the
    /// older one, which stays.
    #[test]
    fn a_named_model_is_downloaded_once_and_a_newer_one_goes_beside_it() {
        let (gguf, tok) = tiny_model("qwen3", CHATML);
        let base = ("org/base", "bbbbbbbb11", vec![("tokenizer.json", tok.clone(), false)]);
        let (url, asked) = hub(vec![("org/tiny-GGUF", "aaaaaaaa11", vec![("tiny-Q8_0.gguf", gguf.clone(), true), ("README.md", b"hi".to_vec(), false)]), base.clone()]);
        let models = scratch("once");
        let dir = download_from(&url, &models, "org/tiny-GGUF", "tiny-Q8_0.gguf", false, &Progress::default()).unwrap();
        assert_eq!(dir.file_name().unwrap().to_string_lossy(), "hf--org--tiny-GGUF--tiny-Q8_0.gguf--aaaaaaaa");
        let r = whole(&dir).unwrap();
        assert_eq!((r.gguf.revision.as_str(), r.tokenizer.repo.as_str(), r.facts.architecture.as_str()), ("aaaaaaaa11", "org/base", "qwen3"));
        assert_eq!(r.facts.base.as_deref(), Some("org/base"));
        assert_eq!(std::fs::read(dir.join("tokenizer.json")).unwrap(), tok);
        let paths: Vec<String> = asked.try_iter().collect();
        assert!(paths.iter().any(|p| p == "/org/tiny-GGUF/resolve/aaaaaaaa11/tiny-Q8_0.gguf"), "{paths:?}");
        // Asked again: from the disk, nothing asked.
        download_from(&url, &models, "org/tiny-GGUF", "tiny-Q8_0.gguf", false, &Progress::default()).unwrap();
        assert!(asked.try_recv().is_err());
        // A newer version asked for, the same file: nothing new.
        assert_eq!(download_from(&url, &models, "org/tiny-GGUF", "tiny-Q8_0.gguf", true, &Progress::default()).unwrap(), dir);
        // A newer revision with other bytes: a folder of its own, the older one kept.
        let mut newer = gguf.clone();
        newer.extend_from_slice(&[0u8; 32]);
        let (url2, _) = hub(vec![("org/tiny-GGUF", "cccccccc22", vec![("tiny-Q8_0.gguf", newer, true)]), base]);
        let dir2 = download_from(&url2, &models, "org/tiny-GGUF", "tiny-Q8_0.gguf", true, &Progress::default()).unwrap();
        assert_ne!(dir, dir2);
        assert!(whole(&dir).is_some(), "the older version stays");
        assert_eq!(all_in(&models).len(), 2);
        // A record grown past `MOST_RECORD` (spaces after it) is not read: no download there.
        let mut grown = std::fs::read(dir.join(RECORD)).unwrap();
        grown.resize(MOST_RECORD as usize + 1, b' ');
        std::fs::write(dir.join(RECORD), &grown).unwrap();
        assert!(whole(&dir).is_none(), "a record larger than MOST_RECORD");
        grown.truncate(MOST_RECORD as usize);
        std::fs::write(dir.join(RECORD), &grown).unwrap();
        assert!(whole(&dir).is_some(), "one of MOST_RECORD bytes is read");
        std::fs::remove_dir_all(&models).unwrap();
    }

    #[test]
    fn an_architecture_candle_cannot_run_is_refused_before_the_download() {
        let (gguf, tok) = tiny_model("mamba", CHATML);
        let (url, asked) = hub(vec![("org/m-GGUF", "aaaaaaaa11", vec![("m-Q8_0.gguf", gguf, true), ("tokenizer.json", tok, false)])]);
        let models = scratch("arch");
        let err = download_from(&url, &models, "org/m-GGUF", "m-Q8_0.gguf", false, &Progress::default()).unwrap_err().to_string();
        assert!(err.contains("mamba") && err.contains("qwen3") && err.contains("llama"), "{err}");
        assert!(!asked.try_iter().any(|p| p.ends_with("tokenizer.json")), "nothing more was asked for");
        assert!(all_in(&models).is_empty());
        let _ = std::fs::remove_dir_all(&models);
    }

    /// A GGUF header of version 3 with `tensors` and `entries` as its counts, then `rest`.
    fn crafted(tensors: u64, entries: u64, rest: &[u8]) -> Vec<u8> {
        let mut b = b"GGUF".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(tensors.to_le_bytes());
        b.extend(entries.to_le_bytes());
        b.extend(rest);
        b
    }

    /// One entry named `k` of value type `kind`, then `value`.
    fn entry(kind: u32, value: &[u8]) -> Vec<u8> {
        let mut b = 1u64.to_le_bytes().to_vec();
        b.push(b'k');
        b.extend(kind.to_le_bytes());
        b.extend(value);
        b
    }

    /// An array of `n` values of type `inner`, its values not there.
    fn array(inner: u32, n: u64) -> Vec<u8> {
        let mut b = inner.to_le_bytes().to_vec();
        b.extend(n.to_le_bytes());
        b
    }

    /// A crafted header's counts and lengths are checked against the bytes it really has and
    /// the limits before candle reads it: nothing is allocated for what is not there.
    #[test]
    fn a_crafted_header_is_refused_before_it_is_parsed() {
        let check = |b: &[u8]| header_bounded(&mut io::Cursor::new(b), b.len() as u64);
        let (real, _) = tiny_model("qwen3", CHATML);
        assert_eq!(check(&real), Ok(()));
        assert!(read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).is_ok());
        // Cut short: more must be read, which `header` does up to its limit.
        assert_eq!(check(&real[..64]), Err(Unsafe::Short));
        let bad = |b: Vec<u8>, says: &str| match check(&b) {
            Err(Unsafe::Bad(why)) => assert!(why.contains(says), "{why}"),
            other => panic!("{says}: {other:?}"),
        };
        assert_eq!(check(b"GGML\x03\0\0\0"), Err(Unsafe::NotGguf));
        bad(crafted(u64::MAX, 1, &[]), "tensors");
        bad(crafted(0, 1 << 40, &[]), "entries");
        bad(crafted(0, 1, &entry(8, &(1u64 << 31).to_le_bytes())), "text of");
        bad(crafted(0, 1, &entry(9, &array(0, 1 << 30))), "values");
        bad(crafted(0, 1, &entry(9, &[array(9, 1), array(9, 1), array(0, 1)].concat())), "nested");
        bad(crafted(0, 1, &entry(99, &[])), "value type");
        // candle divides by the alignment: 0 or one not a power of two is refused.
        let aligned = |kind: u32, value: &[u8]| {
            let mut b = 17u64.to_le_bytes().to_vec();
            b.extend(b"general.alignment");
            b.extend(kind.to_le_bytes());
            b.extend(value);
            crafted(0, 1, &b)
        };
        bad(aligned(4, &0u32.to_le_bytes()), "alignment of 0");
        bad(aligned(4, &3u32.to_le_bytes()), "alignment of 3");
        bad(aligned(5, &(-32i32).to_le_bytes()), "alignment of -32");
        bad(aligned(0, &[0]), "alignment of 0");
        assert_eq!(check(&aligned(4, &32u32.to_le_bytes())), Ok(()));
        // candle drops NULs at a key's end, so `general.alignment\0` is the same key.
        let nul = {
            let mut b = 19u64.to_le_bytes().to_vec();
            b.extend(b"general.alignment\0\0");
            b.extend(4u32.to_le_bytes());
            b.extend(0u32.to_le_bytes());
            crafted(0, 1, &b)
        };
        bad(nul, "alignment of 0");
        let two = {
            let one = |v: u32| {
                let mut b = 17u64.to_le_bytes().to_vec();
                b.extend(b"general.alignment");
                b.extend(4u32.to_le_bytes());
                b.extend(v.to_le_bytes());
                b
            };
            crafted(0, 2, &[one(32), one(64)].concat())
        };
        bad(two, "two alignments");
        assert!(read_header(&mut io::Cursor::new(aligned(4, &32u32.to_le_bytes())), 1 << 10, 1 << 10).is_ok());
        // Counts and lengths that fit the limits but not the bytes: short, never parsed.
        assert_eq!(check(&crafted(0, 1, &entry(9, &array(0, 1 << 20)))), Err(Unsafe::Short));
        assert_eq!(check(&crafted(0, 1000, &[])), Err(Unsafe::Short));
        assert_eq!(check(&crafted(0, 1, &entry(8, &(1u64 << 20).to_le_bytes()))), Err(Unsafe::Short));
        // A header that only goes on past what `header` may read is refused, said for the file.
        let file = crafted(0, 1, &entry(9, &array(0, 1 << 20)));
        assert!(Unsafe::Short.said("m.gguf").contains("m.gguf"));
        let (url, asked) = hub(vec![("org/x-GGUF", "aaaaaaaa11", vec![("x-Q8_0.gguf", file, true)])]);
        let models = scratch("crafted");
        let err = download_from(&url, &models, "org/x-GGUF", "x-Q8_0.gguf", false, &Progress::default()).unwrap_err().to_string();
        assert!(err.contains("x-Q8_0.gguf"), "{err}");
        assert_eq!(asked.try_iter().filter(|p| p.contains("/resolve/")).count(), 1, "only the head was asked for");
        assert!(all_in(&models).is_empty());
        let _ = std::fs::remove_dir_all(&models);
    }

    /// The sizes candle builds a model from are checked first: a head count of 0 would divide
    /// by 0, a block count or context of four billion would ask for more memory than there is.
    #[test]
    fn a_header_whose_sizes_candle_cannot_build_is_refused() {
        use gguf_file::Value as V;
        let (real, _) = tiny_model("qwen3", CHATML);
        let c = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        assert_eq!(sane(&c), Ok(()));
        for (key, value, says) in [
            ("qwen3.attention.head_count", V::U32(0), "outside 1 to 128"),
            ("qwen3.attention.head_count_kv", V::U32(0), "outside 1 to 128"),
            ("qwen3.attention.head_count", V::U32(1024), "outside 1 to 128"),
            ("qwen3.attention.key_length", V::U32(4096), "outside 2 to 512"),
            ("qwen3.attention.key_length", V::U32(63), "not a multiple of 2"),
            ("qwen3.block_count", V::U32(u32::MAX), "outside"),
            ("qwen3.feed_forward_length", V::U32(1 << 17), "outside 1 to 65536"),
            ("qwen3.embedding_length", V::I32(-1), "outside"),
            ("gemma3.attention.sliding_window_type", V::U32(0), "outside"),
            ("qwen3.block_count", V::String("x".into()), "whole number"),
            ("qwen3.rope.freq_base", V::F32(f32::NAN), "NaN"),
            ("qwen3.attention.layer_norm_rms_epsilon", V::F32(0.0), "is 0"),
            ("qwen3.attention.head_count_kv", V::U32(3), "cannot share"),
        ] {
            let mut bad = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
            bad.metadata.insert(key.into(), value);
            let why = sane(&bad).unwrap_err();
            assert!(why.contains(says), "{key}: {why}");
        }
        // Every field in range, what candle allocates from them together past the budget:
        // Qwen3's cache on the CPU (4096 positions by 128 heads by 512, for each of 9 layers);
        // Gemma 3's table of 131,072 positions by 512 for each of 64 layers, 2^32, and the
        // prompt beside it: just over.
        let over: [&[(&str, V)]; 2] = [
            &[("qwen3.attention.head_count", V::U32(128)), ("qwen3.attention.head_count_kv", V::U32(128)), ("qwen3.attention.key_length", V::U32(512)), ("qwen3.embedding_length", V::U32(64)), ("qwen3.block_count", V::U32(9))],
            &[("general.architecture", V::String("gemma3".into())), ("qwen3.attention.key_length", V::U32(512)), ("qwen3.block_count", V::U32(64))],
        ];
        for fields in over {
            let mut wide = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
            for (k, v) in fields {
                wide.metadata.insert((*k).into(), v.clone());
            }
            assert!(sane(&wide).unwrap_err().contains("together"), "{fields:?}");
        }
        // The suggestions' sizes, Gemma 3 12B's and 27B's, and a Llama 70B's are inside, their
        // widest matrix (the feed-forward) counted for the prompt.
        for (arch, blocks, context, kv, width, widest) in [("qwen3", 40, 40_960, 8, 128, 17_408), ("gemma3", 48, 131_072, 8, 256, 15_360), ("gemma3", 62, 131_072, 16, 128, 21_504), ("llama", 80, 131_072, 8, 128, 28_672)] {
            let z = Sizes { blocks, context, heads: kv * 4, kv, width, embedding: kv * 4 * width, feed_forward: 0, rope: 0, experts: 0 };
            assert!(memory(arch, &z, widest, crate::chat::CONTEXT as i128).unwrap() < MOST_MEMORY, "{arch}");
        }
        // Estimated with the context the model is given on its device: a Gemma 3 4B (34 layers,
        // heads 256 wide, a feed-forward of 10,240) on the processor (2048 tokens) fits in an
        // 8 GB machine with its 2.5 GB file, where the GPU's context would bring it near the edge.
        let gemma4b = Sizes { blocks: 34, context: 131_072, heads: 8, kv: 4, width: 256, embedding: 2560, feed_forward: 10_240, rope: 0, experts: 0 };
        let (cpu, gpu) = (memory("gemma3", &gemma4b, 10_240, 2048).unwrap(), memory("gemma3", &gemma4b, 10_240, 8192).unwrap());
        assert_eq!(gpu - cpu, (8192 - 2048) * 10_240 * 4);
        assert!(fits_memory(2_500_000_000, cpu as u64, 8));
        // The ceiling itself: 2^32 values pass, one prompt's worth more does not.
        let z = Sizes { blocks: 64, context: 0, heads: 8, kv: 8, width: 512, embedding: 4096, feed_forward: 0, rope: 0, experts: 0 };
        assert_eq!(memory("gemma3", &z, 0, 8192), Some(MOST_MEMORY));
        let z = Sizes { context: 1, ..z };
        assert!(memory("gemma3", &z, 1, 8192).unwrap() > MOST_MEMORY);
        // A context of any length is taken, since the model is given only the app's.
        let mut long = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        long.metadata.insert("qwen3.context_length".into(), V::U32(u32::MAX));
        assert_eq!(sane(&long), Ok(()));
        assert!(estimate(&long, crate::chat::CONTEXT) < 1 << 26, "estimated with the app's context: {}", estimate(&long, crate::chat::CONTEXT));
        // The head's width as candle takes it: Qwen2's code shares the embedding among the
        // heads, whatever key length the header gives.
        let mut qwen2 = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        for (k, v) in [("general.architecture", V::String("qwen2".into())), ("qwen3.embedding_length", V::U32(65_536)), ("qwen3.attention.head_count", V::U32(1)), ("qwen3.attention.head_count_kv", V::U32(1)), ("qwen3.attention.key_length", V::U32(2)), ("qwen3.context_length", V::U32(1 << 20))] {
            qwen2.metadata.insert(k.into(), v);
        }
        assert!(estimate(&qwen2, crate::chat::CONTEXT) >= crate::chat::CONTEXT as u64 * 65_536, "{}", estimate(&qwen2, crate::chat::CONTEXT));
        qwen2.metadata.insert("qwen3.embedding_length".into(), V::U32(65_535));
        assert!(sane(&qwen2).unwrap_err().contains("not a multiple of 2"));
        // Written into a file, such a header is refused before candle reads it, and said.
        let mut c = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        c.metadata.insert("qwen3.attention.head_count".into(), V::U32(0));
        let meta: Vec<(&str, &V)> = c.metadata.iter().map(|(k, v)| (k.as_str(), v)).collect();
        let mut out = io::Cursor::new(Vec::new());
        gguf_file::write(&mut out, &meta, &[]).unwrap();
        let file = out.into_inner();
        match read_header(&mut io::Cursor::new(&file), file.len() as u64, file.len() as u64) {
            Err(Unsafe::Bad(why)) => assert!(why.contains("head_count is 0"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    /// Every tensor has a shape whose values a number holds, and fits in the file from its
    /// offset: `[2^32, 2^32]` would wrap to no values at all and load.
    #[test]
    fn a_tensor_past_the_file_or_any_number_is_refused() {
        let (real, _) = tiny_model("qwen3", CHATML);
        let c = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        assert_eq!(tensors_fit(&c, real.len() as u64), Ok(()));
        assert!(tensors_fit(&c, real.len() as u64 - 1).unwrap_err().contains("past the end"));
        let some = c.tensor_infos.keys().next().unwrap().clone();
        for (dims, says) in [(vec![1usize << 32, 1 << 32], "dimensions"), (vec![0, 8], "dimensions"), (vec![1 << 20, 1 << 10], "past the end")] {
            let mut bad = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
            bad.tensor_infos.get_mut(&some).unwrap().shape = candle_core::Shape::from(dims.clone());
            assert!(tensors_fit(&bad, real.len() as u64).unwrap_err().contains(says), "{dims:?}");
        }
        // Tensors that share bytes: two over one range, and a thousand over the same megabyte.
        let info = |offset: u64, n: usize| gguf_file::TensorInfo { ggml_dtype: candle_core::quantized::GgmlDType::F32, shape: candle_core::Shape::from(vec![n]), offset };
        let mut two = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        two.tensor_infos.clear();
        two.tensor_infos.insert("a".into(), info(0, 64));
        two.tensor_infos.insert("b".into(), info(256, 64));
        assert_eq!(tensors_fit(&two, two.tensor_data_offset + 512), Ok(()), "apart, they fit");
        two.tensor_infos.insert("b".into(), info(0, 64));
        assert!(tensors_fit(&two, two.tensor_data_offset + 512).unwrap_err().contains("share bytes"));
        two.tensor_infos.insert("b".into(), info(252, 64));
        assert!(tensors_fit(&two, two.tensor_data_offset + 512).unwrap_err().contains("share bytes"), "four bytes over");
        let mut many = two;
        many.tensor_infos.clear();
        for i in 0..1000 {
            many.tensor_infos.insert(format!("t{i}"), info(0, 1 << 18));
        }
        assert!(tensors_fit(&many, many.tensor_data_offset + (1 << 20)).unwrap_err().contains("share bytes"));
        // As the download reads it: only the head, the file's length from the listing.
        assert!(matches!(read_header(&mut io::Cursor::new(&real), real.len() as u64, 100), Err(Unsafe::Bad(_))));
    }

    /// Every tensor candle reads has the shape the header allows: a bias `[4096, 1, 1, 1]` would
    /// be added to every row of its matrix's output, billions of values from a small file.
    #[test]
    fn a_tensor_whose_shape_the_header_does_not_allow_is_refused() {
        use gguf_file::Value as V;
        let (real, _) = tiny_model("qwen3", CHATML);
        let base = || {
            let mut c = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
            c.metadata.insert("qwen3.feed_forward_length".into(), V::U32(16));
            c
        };
        assert_eq!(shapes(&base()), Ok(()));
        let info = |dims: Vec<usize>| gguf_file::TensorInfo { ggml_dtype: candle_core::quantized::GgmlDType::F32, shape: candle_core::Shape::from(dims), offset: 0 };
        for (name, dims, says) in [
            ("blk.0.attn_q.bias", vec![4096, 1, 1, 1], "one row"),
            ("blk.0.attn_q.bias", vec![9], "its matrix"),
            ("blk.0.attn_norm.weight", vec![8, 8], "one row"),
            ("blk.0.attn_q.weight", vec![8, 8, 8], "a matrix"),
            ("blk.0.ffn_up.weight", vec![33, 8], "wider"),
            ("token_embd.weight", vec![1 << 20, 8], "dimensions"),
        ] {
            let mut c = base();
            c.tensor_infos.insert(name.into(), info(dims.clone()));
            let why = shapes(&c).unwrap_err();
            assert!(why.contains(says), "{name} {dims:?}: {why}");
        }
        // A bias as long as its matrix's rows, and experts stacked, are what real models have.
        let mut c = base();
        c.tensor_infos.insert("blk.0.attn_q.bias".into(), info(vec![8]));
        c.metadata.insert("qwen3.expert_count".into(), V::U32(4));
        c.tensor_infos.insert("blk.0.ffn_up_exps.weight".into(), info(vec![4, 16, 8]));
        assert_eq!(shapes(&c), Ok(()));
    }

    /// A model is refused when it and what candle allocates beside it would not fit in the
    /// machine's memory, and the memory it is said to need counts both.
    #[test]
    fn a_model_past_the_machines_memory_is_refused() {
        assert!(fits_memory(4 << 30, 1 << 28, 8));
        assert!(!fits_memory(5 << 30, 1 << 30, 8), "5 GB of weights and 4 GB more do not fit in 8 GB");
        assert!(fits_memory(u64::MAX, u64::MAX, 0), "memory not known: it may");
        let said = too_big_in("m.gguf", 5 << 30, 1 << 30, 8);
        assert!(said.contains("m.gguf") && said.contains("9 GB") && said.contains("8 GB"), "{said}");
        // Rounded up: a refused model never reads as needing what the machine has.
        let said = too_big_in("m.gguf", (8 << 30) + 1, 0, 8);
        assert!(said.contains("9 GB") && said.contains("8 GB"), "{said}");
        let (real, _) = tiny_model("qwen3", CHATML);
        let c = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        let facts = Facts::of(&c, "t.gguf").unwrap();
        let cpu = crate::chat::context_on(true);
        assert_eq!(facts.memory, beside(&c, cpu), "with the processor's context");
        assert_eq!(facts.memory, estimate(&c, cpu), "all F32: nothing made wider");
        // An F16 matrix takes twice its bytes once candle makes it 32-bit.
        let mut half = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        let up = half.tensor_infos.get_mut("blk.0.ffn_up.weight").unwrap();
        up.ggml_dtype = candle_core::quantized::GgmlDType::F16;
        let (ffn, hidden) = (TINY.ffn, TINY.hidden);
        assert_eq!(up.shape.dims(), [ffn, hidden]);
        assert_eq!(beside(&half, cpu), estimate(&half, cpu) + (ffn * hidden / 2) as u64);
        // On a processor with a kernel for them its 4-bit matrices are laid out for it too.
        half.tensor_infos.get_mut("blk.0.ffn_up.weight").unwrap().ggml_dtype = candle_core::quantized::GgmlDType::Q4K;
        assert_eq!(repacked(&half), (ffn * hidden) as u64 * repacked_bits().0 / 32);
        // The output layer's Q6_K has no such layout on x86-64, its own or its words' rows.
        let kind = |c: &mut gguf_file::Content, name: &str, kind| c.tensor_infos.get_mut(name).unwrap().ggml_dtype = kind;
        kind(&mut half, "blk.0.ffn_up.weight", candle_core::quantized::GgmlDType::F32);
        let words = elements(&half.tensor_infos["token_embd.weight"]).unwrap() as u64;
        let q6k = if cfg!(target_arch = "x86_64") { 0 } else { repacked_bits().1 };
        half.tensor_infos.remove("output.weight");
        kind(&mut half, "token_embd.weight", candle_core::quantized::GgmlDType::Q6K);
        assert_eq!(repacked(&half), words * q6k / 32);
        let words_info = &half.tensor_infos["token_embd.weight"];
        let info = gguf_file::TensorInfo { ggml_dtype: words_info.ggml_dtype, shape: words_info.shape.clone(), offset: words_info.offset };
        half.tensor_infos.insert("output.weight".into(), info);
        assert_eq!(repacked(&half), words * q6k / 32, "once, not its words' too");

        // The memory a model wants: its weights twice, then what candle keeps beside, once.
        assert_eq!(Facts::ram_with(2_000_000_000, 0), 8);
        assert_eq!(Facts::ram_with(2_000_000_000, 5_000_000_000), 16, "2 × 2 + 5 + 4 = 13");
        assert_eq!(Facts::ram_with(2_000_000_000, 9_000_000_000), 32, "2 × 2 + 9 + 4 = 17");

        assert!(facts.memory > 4096 * 2, "Qwen3's cache on the CPU is counted");
    }

    /// The keys and values of a Llama, which the check that refuses a model has never counted,
    /// count where its matrices would be laid out: a machine with room for the one and not the
    /// other runs it the small way.
    #[test]
    fn a_turns_keys_and_values_count_for_the_quick_way_alone() {
        use gguf_file::Value as V;
        let (real, _) = tiny_model("llama", CHATML);
        let mut c = read_header(&mut io::Cursor::new(&real), real.len() as u64, real.len() as u64).unwrap();
        for (k, n) in [("block_count", 32), ("attention.head_count", 32), ("attention.head_count_kv", 32), ("embedding_length", 3072), ("context_length", 4096)] {
            c.metadata.insert(format!("llama.{k}"), V::U32(n));
        }
        let values = 2 * 32 * 3072 * 2048;
        assert_eq!(turn(&c, 2048), values, "1.6 GB");
        assert_eq!(Facts::of(&c, "t.gguf").unwrap().turn, values, "known from its download on, for the estimate");
        // 1 GB is left beside a file of 7 GB.
        assert!(fits_memory(7 << 30, beside(&c, 2048), 8) && !room(&c, 7 << 30, 2048, 8));
        assert!(room(&c, 7 << 30, 2048, 16));
        c.metadata.insert("general.architecture".into(), V::String("qwen3".into()));
        assert_eq!(turn(&c, 2048), 0, "in `beside` already");
    }

    /// A key longer than any real one is refused before it is read.
    #[test]
    fn a_key_past_4096_bytes_is_refused() {
        let mut b = 5000u64.to_le_bytes().to_vec();
        b.extend(vec![b'k'; 5000]);
        b.extend(4u32.to_le_bytes());
        b.extend(32u32.to_le_bytes());
        let file = crafted(0, 1, &b);
        match header_bounded(&mut io::Cursor::new(&file), file.len() as u64) {
            Err(Unsafe::Bad(why)) => assert!(why.contains("a key of 5000"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    /// A panic in work that is caught is not shown by the panic hook, and the work says `None`.
    #[test]
    fn a_caught_panic_is_none() {
        assert_eq!(caught(|| 1), Some(1));
        assert_eq!(caught(|| -> i32 { panic!("crafted") }), None);
        assert_eq!(caught(|| caught(|| -> i32 { panic!("inner") })), Some(None));
        // A panic in a worker thread, as candle's, comes back to the caller and is caught.
        let worker = caught(|| std::thread::spawn(|| -> i32 { panic!("worker") }).join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
        assert_eq!(worker, None);
    }

    /// The header entries of a tokenizer of the tiny model's own: SentencePiece, a mark for each
    /// turn, then the letters.
    pub(crate) fn own_tokenizer() -> Vec<(String, gguf_file::Value)> {
        use candle_core::quantized::gguf_file::Value as V;
        let mut tokens: Vec<String> = ["<unk>", "<|im_end|>", "<|im_start|>", "\u{2581}"].map(String::from).into();
        tokens.extend(('a'..='z').chain('0'..='9').map(|c| c.to_string()));
        let types: Vec<V> = (0..tokens.len()).map(|i| V::I32(if i == 0 { 2 } else if i < 3 { 3 } else { 1 })).collect();
        vec![
            // A letter to a token, so the prompt is long: the model is given room for it.
            ("qwen3.context_length".into(), V::U32(2048)),
            ("tokenizer.ggml.model".into(), V::String("llama".into())),
            ("tokenizer.ggml.add_space_prefix".into(), V::Bool(false)),
            ("tokenizer.ggml.scores".into(), V::Array(tokens.iter().map(|_| V::F32(0.0)).collect())),
            ("tokenizer.ggml.token_type".into(), V::Array(types)),
            ("tokenizer.ggml.unknown_token_id".into(), V::U32(0)),
            ("tokenizer.ggml.tokens".into(), V::Array(tokens.into_iter().map(V::String).collect())),
        ]
    }

    /// No `tokenizer.json` in the repository, none in the base model's (behind a login: not on
    /// this Hub): the tokenizer is the file's own, and only the weights are downloaded.
    #[test]
    fn a_file_without_a_tokenizer_json_is_taken_with_its_own_tokenizer() {
        let (gguf, _) = tiny_model_with("qwen3", CHATML, own_tokenizer());
        let (url, asked) = hub(vec![("org/own-GGUF", "aaaaaaaa11", vec![("own-Q8_0.gguf", gguf, true)])]);
        let models = scratch("own");
        let dir = download_from(&url, &models, "org/own-GGUF", "own-Q8_0.gguf", false, &Progress::default()).unwrap();
        let r = whole(&dir).expect("whole without a tokenizer file");
        assert!(r.tokenizer.name.is_empty() && r.tokenizer.len == 0);
        assert!(!asked.try_iter().any(|p| p.ends_with("tokenizer.json") && p.contains("resolve")), "no tokenizer.json was fetched");
        // A file whose header holds none either is refused, with both reasons.
        let (gguf, _) = tiny_model_with("qwen3", CHATML, vec![("tokenizer.ggml.model".into(), Value::String("llama".into()))]);
        let (url, _) = hub(vec![("org/bad-GGUF", "aaaaaaaa11", vec![("bad-Q8_0.gguf", gguf, true)])]);
        let err = download_from(&url, &models, "org/bad-GGUF", "bad-Q8_0.gguf", false, &Progress::default()).unwrap_err().to_string();
        assert!(err.contains("tokenizer.json") && err.contains("its own: ") && err.contains("detail: "), "{err}");
        let _ = std::fs::remove_dir_all(&models);
    }

    /// A base model behind a login lists its `tokenizer.json` and refuses it: the one-byte probe
    /// before the weights are downloaded meets the 401, and the file's own tokenizer is taken.
    #[test]
    fn a_base_that_lists_its_tokenizer_and_refuses_it_is_left_for_the_files_own() {
        let (gguf, tok) = tiny_model_with("qwen3", CHATML, own_tokenizer());
        let repos = || vec![("org/own-GGUF", "aaaaaaaa11", vec![("own-Q8_0.gguf", gguf.clone(), true)]), ("org/base", "bbbbbbbb11", vec![("tokenizer.json", tok.clone(), false)])];
        let models = scratch("gated");
        let (url, asked) = hub_gated(repos(), &["org/base/tokenizer.json"]);
        let dir = download_from(&url, &models, "org/own-GGUF", "own-Q8_0.gguf", false, &Progress::default()).unwrap();
        let paths: Vec<String> = asked.try_iter().collect();
        assert!(paths.iter().any(|p| p == "/org/base/resolve/bbbbbbbb11/tokenizer.json"), "the base was probed: {paths:?}");
        let r = whole(&dir).unwrap();
        assert!(r.tokenizer.name.is_empty(), "the file's own tokenizer, not the base's");
        std::fs::remove_dir_all(&models).unwrap();
        // The same base, not gated: its tokenizer is the one taken.
        let (url, _) = hub(repos());
        let dir = download_from(&url, &models, "org/own-GGUF", "own-Q8_0.gguf", false, &Progress::default()).unwrap();
        assert_eq!(whole(&dir).unwrap().tokenizer.repo, "org/base");
        let _ = std::fs::remove_dir_all(&models);
    }

    #[test]
    fn a_missing_file_tokenizer_or_repository_is_said() {
        let (gguf, _) = tiny_model("qwen3", CHATML);
        let (url, _) = hub(vec![("org/t-GGUF", "aaaaaaaa11", vec![("t-Q8_0.gguf", gguf, true), ("t-Q4_K_M.gguf", vec![1], true)])]);
        let models = scratch("missing");
        let err = download_from(&url, &models, "org/t-GGUF", "nope.gguf", false, &Progress::default()).unwrap_err().to_string();
        assert!(err.contains("nope.gguf") && err.contains("t-Q4_K_M.gguf"), "{err}");
        // Neither the repository nor its base model (not on this Hub) has a tokenizer.
        let err = download_from(&url, &models, "org/t-GGUF", "t-Q8_0.gguf", false, &Progress::default()).unwrap_err().to_string();
        assert!(err.contains("tokenizer.json") && err.contains("org/base"), "{err}");
        let err = gguf_files_from(&url, "org/none").unwrap_err();
        assert!(err.contains("org/none"), "{err}");
        let files = gguf_files_from(&url, "org/t-GGUF").unwrap();
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["t-Q4_K_M.gguf", "t-Q8_0.gguf"], "smallest first");
        let err = download_from(&url, &models, "org/t-GGUF", "m-00001-of-00002.gguf", false, &Progress::default()).unwrap_err().to_string();
        assert!(err.contains("m-00001-of-00002.gguf"), "{err}");
        let _ = std::fs::remove_dir_all(&models);
    }
}
