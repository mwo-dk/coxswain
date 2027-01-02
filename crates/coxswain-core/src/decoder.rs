//! The built-in chat models run on a processor: one forward pass for every architecture of
//! `chat_hub::ARCHITECTURES`, the same numbers as candle's own models give (the tests hold it
//! to them) in about the memory the file takes.
//!
//! candle's models are not used here (a Mac's GPU has them still). From 0.11.1 candle lays a
//! matrix out a second time for its quick kernels and keeps both; its models read the first
//! into memory and hold it where nothing outside can let it go, and the word table as 32-bit
//! numbers, so a chat took about twice the memory (#2074). Here the matrices stay in the
//! model's file, mapped: once laid out, the file's pages are the system's to take back. And
//! `pack` false keeps candle from laying them out at all, where there is no room for it.
//!
//! A file cut short while it is mapped ends the process (SIGBUS): only the search helper loads
//! a model (`helper`), and nothing of ours writes into one in place: a download goes to a file
//! of its own and is renamed, and `helper::Client::unload` comes before a delete.

use std::sync::Arc;

use candle_core::quantized::{GgmlDType, GgmlType, QMatMul, QStorage, QTensor, QuantizedType, gguf_file, k_quants as k};
use candle_core::{CpuStorage, D, Device, Module, Result, Tensor, bail};
use candle_nn::attention::cpu_flash::causal::causal_decode_f32_interleaved;

pub(crate) struct Decoder {
    /// A row for each word, looked up as the file has it.
    words: Arc<QTensor>,
    /// What a word's row is multiplied by: 1 but for Gemma.
    scale: f64,
    layers: Vec<Layer>,
    norm: Norm,
    head: QMatMul,
    /// The file, until a prompt has been read, which is when candle lays the matrices out.
    fresh: Option<Arc<Bytes>>,
}

/// Tokens of a turn there is room for from the start: what a model is given on a processor.
const TURN: usize = 2048;

struct Layer {
    attn_norm: Norm,
    asks: Asks,
    q_norm: Option<Norm>,
    k_norm: Option<Norm>,
    attn_out: QMatMul,
    /// Gemma's and GLM's, on what the attention and the feed-forward give.
    attn_after: Option<Norm>,
    ffn_norm: Norm,
    ffn: Ffn,
    ffn_after: Option<Norm>,
    heads: usize,
    kv: usize,
    /// A head's width.
    width: usize,
    rope: Rope,
    /// Gemma's sliding layers: how far back a token sees.
    window: Option<usize>,
    /// For each token so far and each of `kv` heads, its key and its value.
    cache: Vec<f32>,
}

/// The matrices for the queries, keys and values: one each, with what is added to it, or
/// Phi-3's one for all.
enum Asks {
    Each([(QMatMul, Option<Tensor>); 3]),
    Together(QMatMul),
}

enum Ffn {
    Gated(Gated),
    /// Mixtral's: the best `used` of the experts for each token, by `gate`.
    Experts { gate: QMatMul, experts: Vec<Gated>, used: usize },
}

struct Gated {
    /// None: Phi-3's and GLM's `up` holds it, before its own half.
    gate: Option<QMatMul>,
    up: QMatMul,
    down: QMatMul,
}

impl Decoder {
    /// The model `c` is the header of. `pack`: candle may lay its matrices out for its quick kernels (`chat_hub::repacked` bytes more).
    pub fn load(arch: &str, c: &gguf_file::Content, file: &std::fs::File, pack: bool) -> Result<Decoder> {
        // SAFETY: see the module's text: nobody of ours changes a model's file in place.
        let bytes = Arc::new(match unsafe { memmap2::Mmap::map(file) } {
            Ok(map) => Bytes::Mapped(map),
            // A file system that cannot map it: read, as candle does.
            Err(_) => {
                let (mut all, mut file) = (Vec::new(), file);
                std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(0))?;
                std::io::Read::read_to_end(&mut file, &mut all)?;
                Bytes::Read(all)
            }
        });
        let g = Gguf { c, bytes, pack };
        // Gemma's header may name an earlier one of its line.
        let prefix = match arch {
            "gemma3" => ["gemma3", "gemma2", "gemma", "gemma-embedding"].into_iter().find(|p| c.metadata.contains_key(&format!("{p}.attention.head_count"))).unwrap_or(arch),
            _ => arch,
        };
        let value = |name: &str| c.metadata.get(&format!("{prefix}.{name}"));
        let size = |name: &str| match value(name) {
            Some(v) => v.to_u32().map(|n| n as usize),
            None => bail!("cannot find {prefix}.{name} in metadata"),
        };
        let factor = |name: &str| value(name).and_then(|v| v.to_f32().ok()).map(f64::from);
        let (heads, kv, hidden) = (size("attention.head_count")?, size("attention.head_count_kv")?, size("embedding_length")?);
        let Some(eps) = factor("attention.layer_norm_rms_epsilon") else { bail!("cannot find {prefix}.attention.layer_norm_rms_epsilon in metadata") };
        let gemma = arch == "gemma3";
        let width = if matches!(arch, "qwen3" | "gemma3" | "glm4") { size("attention.key_length")? } else { hidden.checked_div(heads).unwrap_or(0) };
        // Not reached with a header `chat_hub::read_header` let through.
        if [heads, kv, hidden, width].contains(&0) {
            bail!("{prefix}: {heads} heads, {kv} key-value heads, {hidden} wide, a head {width}")
        }
        if !heads.is_multiple_of(kv) {
            bail!("{prefix}: {heads} heads cannot share {kv} key-value heads")
        }
        // What of a head is turned, and whether its pairs lie side by side.
        let (turned, pairs) = match arch {
            "llama" => (size("rope.dimension_count")?, true),
            "phi3" => (size("rope.dimension_count")?, false),
            "glm4" => (width / 2, true),
            _ => (width, false),
        };
        if turned > width || (turned < width && arch != "glm4") {
            bail!("{prefix}.rope.dimension_count is {turned}, a head {width} wide")
        }
        let base = match (arch, factor("rope.freq_base")) {
            ("phi3", _) => 10_000.0,
            (_, Some(base)) => base,
            ("qwen3" | "glm4", None) => bail!("cannot find {prefix}.rope.freq_base in metadata"),
            ("gemma3", None) => 1_000_000.0,
            (_, None) => 10_000.0,
        };
        let (window, every) = if gemma { (size("attention.sliding_window")?, size("attention.sliding_window_type").unwrap_or(6)) } else { (0, 1) };
        let near = factor("rope.local_freq_base").unwrap_or(10_000.0);
        let experts = if arch == "llama" { size("expert_count").unwrap_or(0) } else { 0 };
        let norm = |name: String| g.norm(&name, eps);
        let gated = |p: &str, after: &str| {
            Ok(Gated {
                gate: if matches!(arch, "phi3" | "glm4") { None } else { Some(g.matrix(&format!("{p}.ffn_gate{after}.weight"))?) },
                up: g.matrix(&format!("{p}.ffn_up{after}.weight"))?,
                down: g.matrix(&format!("{p}.ffn_down{after}.weight"))?,
            })
        };
        let layer = |i: usize| -> Result<Layer> {
            let p = format!("blk.{i}");
            let each = |which: &str| {
                let bias = format!("{p}.attn_{which}.bias");
                let bias = match arch {
                    "qwen2" => Some(g.plain(&bias)?),
                    "glm4" if c.tensor_infos.contains_key(&bias) => Some(g.plain(&bias)?),
                    _ => None,
                };
                Ok::<_, candle_core::Error>((g.matrix(&format!("{p}.attn_{which}.weight"))?, bias))
            };
            let when = |yes: bool, name: &str| if yes { norm(format!("{p}.{name}.weight")).map(Some) } else { Ok(None) };
            let slides = gemma && !(i + 1).is_multiple_of(every);
            let after = matches!(arch, "gemma3" | "glm4");
            let own = matches!(arch, "gemma3" | "qwen3");
            Ok(Layer {
                attn_norm: norm(format!("{p}.attn_norm.weight"))?,
                asks: if arch == "phi3" { Asks::Together(g.matrix(&format!("{p}.attn_qkv.weight"))?) } else { Asks::Each([each("q")?, each("k")?, each("v")?]) },
                q_norm: when(own, "attn_q_norm")?,
                k_norm: when(own, "attn_k_norm")?,
                attn_out: g.matrix(&format!("{p}.attn_output.weight"))?,
                attn_after: when(after, "post_attention_norm")?,
                ffn_norm: norm(format!("{p}.ffn_norm.weight"))?,
                ffn: if experts > 1 {
                    Ffn::Experts {
                        gate: g.matrix(&format!("{p}.ffn_gate_inp.weight"))?,
                        experts: (0..experts).map(|e| gated(&p, &format!(".{e}"))).collect::<Result<_>>()?,
                        used: size("expert_used_count").unwrap_or(0),
                    }
                } else {
                    Ffn::Gated(gated(&p, "")?)
                },
                ffn_after: when(after, "post_ffw_norm")?,
                heads,
                kv,
                width,
                rope: Rope::new(turned, if slides { near } else { base }, pairs),
                window: slides.then_some(window),
                cache: vec![],
            })
        };
        let words = Arc::new(g.tensor("token_embd.weight")?);
        Ok(Decoder {
            scale: if gemma { (hidden as f64).sqrt() } else { 1.0 },
            layers: (0..size("block_count")?).map(layer).collect::<Result<_>>()?,
            norm: g.norm("output_norm.weight", eps)?,
            // A model whose words' rows are its output's too has no matrix for that.
            head: if arch == "phi3" || c.tensor_infos.contains_key("output.weight") { g.matrix("output.weight")? } else { QMatMul::from_arc(words.clone())? },
            words,
            fresh: pack.then(|| g.bytes.clone()),
        })
    }

    /// The next token's logits after `ids`, the first of them token number `pos` of the turn;
    /// at 0 what it was told before is forgotten.
    pub fn forward(&mut self, ids: &Tensor, pos: usize) -> Result<Tensor> {
        let ids = ids.flatten_all()?;
        let n = ids.dim(0)?;
        let mut x = self.words.embedding(&ids)?;
        if self.scale != 1.0 {
            x = (x * self.scale)?;
        }
        let fresh = self.fresh.take_if(|_| n > 1);
        for l in &mut self.layers {
            x = l.forward(x, n, pos)?;
            // What is laid out is not read from the file again.
            if let Some(file) = &fresh {
                file.let_go();
            }
        }
        self.head.forward(&self.norm.forward(&x.narrow(0, n - 1, 1)?.contiguous()?)?)?.flatten_all()
    }
}

impl Layer {
    fn forward(&mut self, x: Tensor, n: usize, pos: usize) -> Result<Tensor> {
        let after = |norm: &Option<Norm>, y: Tensor| norm.as_ref().map_or(Ok(y.clone()), |norm| norm.forward(&y));
        let y = self.attend(&self.attn_norm.forward(&x)?, n, pos)?;
        let x = (after(&self.attn_after, y)? + x)?;
        let y = self.ffn.forward(&self.ffn_norm.forward(&x)?)?;
        after(&self.ffn_after, y)? + x
    }

    fn attend(&mut self, x: &Tensor, n: usize, pos: usize) -> Result<Tensor> {
        let (heads, kv, d) = (self.heads, self.kv, self.width);
        let (mut q, mut k, v) = match &self.asks {
            Asks::Each(each) => {
                let [q, k, v] = each;
                let of = |(m, bias): &(QMatMul, Option<Tensor>)| match (m.forward(x)?, bias) {
                    (y, Some(b)) => y.broadcast_add(b),
                    (y, None) => Ok(y),
                };
                (of(q)?, of(k)?, of(v)?)
            }
            Asks::Together(m) => {
                let y = m.forward(x)?;
                let part = |from, len| y.narrow(D::Minus1, from, len)?.contiguous();
                (part(0, heads * d)?, part(heads * d, kv * d)?, part((heads + kv) * d, kv * d)?)
            }
        };
        if let Some(norm) = &self.q_norm {
            q = norm.forward(&q.reshape((n * heads, d))?)?;
        }
        if let Some(norm) = &self.k_norm {
            k = norm.forward(&k.reshape((n * kv, d))?)?;
        }
        // The kernels below read as far as these sizes say, whatever the file's matrices are.
        let (mut q, mut k, v) = (numbers(&q, n * heads * d)?, numbers(&k, n * kv * d)?, numbers(&v, n * kv * d)?);
        self.rope.turn(&mut q, heads, d, pos);
        self.rope.turn(&mut k, kv, d, pos);
        if pos == 0 {
            self.cache.clear();
        }
        let token = 2 * kv * d;
        if self.cache.len() != pos * token {
            bail!("token {pos} after {} numbers of earlier ones", self.cache.len())
        }
        // Room for a whole turn at once, which takes memory only as it fills; moved as it grew it
        // would take more. What a file claims past what there is is an error, never an abort.
        if self.cache.capacity() == 0 {
            self.cache.try_reserve_exact(TURN.max(n) * token).map_err(candle_core::Error::wrap)?;
        }
        self.cache.try_reserve(n * token).map_err(candle_core::Error::wrap)?;
        for (k, v) in k.chunks_exact(d).zip(v.chunks_exact(d)) {
            self.cache.extend_from_slice(k);
            self.cache.extend_from_slice(v);
        }
        let (all, kept, scale) = (pos + n, &self.cache[..], 1.0 / (d as f32).sqrt());
        // Gemma's window: candle's model keeps to it while it reads a prompt, in one call, and
        // not for a token it writes. Here it always holds, as Gemma was made, so a prompt can be
        // read in pieces.
        let y = if n == 1 {
            let from = self.window.map_or(0, |w| all.saturating_sub(w + 1));
            causal_decode_f32_interleaved(&q, &kept[from * token..], heads, kv, d, all - from, scale)?.reshape((1, heads * d))?
        } else {
            // The heads that share keys and values are read as one with more rows. The keys are
            // the first half of each head's row in the cache, the values the other.
            let share = heads / kv;
            let half = |at: usize| {
                let mut out = Vec::with_capacity(all * kv * d);
                for head in 0..kv {
                    for kv in kept.chunks_exact(token) {
                        out.extend_from_slice(&kv[head * 2 * d + at..][..d]);
                    }
                }
                Tensor::from_vec(out, (kv, all, d), &Device::Cpu)
            };
            let q = Tensor::from_vec(q, (n, kv, share, d), &Device::Cpu)?.permute((1, 2, 0, 3))?.reshape((kv, share * n, d))?;
            let unseen = |i: usize, j: usize| j > i || self.window.is_some_and(|w| j + w < i);
            let sees: Vec<f32> = (pos..all).flat_map(|i| (0..all).map(move |j| if unseen(i, j) { f32::NEG_INFINITY } else { 0.0 })).collect();
            let scores = (q.matmul(&half(0)?.transpose(1, 2)?)? * f64::from(scale))?.reshape((kv, share, n, all))?;
            let shares = candle_nn::ops::softmax_last_dim(&scores.broadcast_add(&Tensor::from_vec(sees, (n, all), &Device::Cpu)?)?)?;
            shares.reshape((kv, share * n, all))?.matmul(&half(d)?)?.reshape((kv, share, n, d))?.permute((2, 0, 1, 3))?.reshape((n, heads * d))?
        };
        self.attn_out.forward(&y)
    }
}

/// `t`'s numbers, which must be `len`.
fn numbers(t: &Tensor, len: usize) -> Result<Vec<f32>> {
    if t.elem_count() != len {
        bail!("{} numbers where the header's sizes make {len}", t.elem_count())
    }
    t.flatten_all()?.to_vec1()
}

impl Gated {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let up = self.up.forward(x)?;
        let (gate, up) = match &self.gate {
            Some(gate) => (gate.forward(x)?, up),
            None => {
                let half = up.dim(D::Minus1)? / 2;
                (up.narrow(D::Minus1, 0, half)?.contiguous()?, up.narrow(D::Minus1, half, half)?.contiguous()?)
            }
        };
        self.down.forward(&(candle_nn::ops::silu(&gate)? * up)?)
    }
}

impl Ffn {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let (gate, experts, used) = match self {
            Ffn::Gated(g) => return g.forward(x),
            Ffn::Experts { gate, experts, used } => (gate, experts, *used),
        };
        let shares = candle_nn::ops::softmax_last_dim(&gate.forward(x)?)?.to_vec2::<f32>()?;
        // For each expert, the tokens it is one of the best for, and its share of each.
        let mut of: Vec<(Vec<u32>, Vec<f32>)> = vec![Default::default(); experts.len()];
        for (row, share) in shares.iter().enumerate() {
            let mut best: Vec<usize> = (0..share.len()).collect();
            best.sort_by(|&a, &b| share[b].total_cmp(&share[a]));
            best.truncate(used);
            let sum: f32 = best.iter().map(|&e| share[e]).sum();
            for e in best {
                of[e].0.push(row as u32);
                of[e].1.push(share[e] / sum);
            }
        }
        let mut y = x.zeros_like()?;
        for (expert, (rows, share)) in experts.iter().zip(of).filter(|(_, (rows, _))| !rows.is_empty()) {
            let n = rows.len();
            let rows = Tensor::from_vec(rows, n, &Device::Cpu)?;
            let part = expert.forward(&x.index_select(&rows, 0)?)?.broadcast_mul(&Tensor::from_vec(share, (n, 1), &Device::Cpu)?)?;
            y = y.index_add(&rows, &part, 0)?;
        }
        Ok(y)
    }
}

struct Norm {
    weight: Tensor,
    eps: f32,
}

impl Norm {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        candle_nn::ops::rms_norm(x, &self.weight, self.eps)
    }
}

/// Rotary positions: pairs of a head's numbers turned by an angle that grows with the token's
/// place, each pair at a speed of its own.
struct Rope {
    speeds: Vec<f32>,
    /// A pair lies side by side; else half the turned width apart.
    pairs: bool,
}

impl Rope {
    fn new(turned: usize, base: f64, pairs: bool) -> Rope {
        Rope { speeds: (0..turned).step_by(2).map(|i| 1f32 / base.powf(i as f64 / turned as f64) as f32).collect(), pairs }
    }

    /// Turn `x`, tokens from `pos` on, each of `heads` heads `width` wide.
    fn turn(&self, x: &mut [f32], heads: usize, width: usize, pos: usize) {
        let half = self.speeds.len();
        for (i, token) in x.chunks_exact_mut(heads * width).enumerate() {
            let turns: Vec<(f32, f32)> = self.speeds.iter().map(|s| (s * (pos + i) as f32).sin_cos()).collect();
            for head in token.chunks_exact_mut(width) {
                for (j, (sin, cos)) in turns.iter().enumerate() {
                    let (a, b) = if self.pairs { (2 * j, 2 * j + 1) } else { (j, j + half) };
                    (head[a], head[b]) = (head[a] * cos - head[b] * sin, head[a] * sin + head[b] * cos);
                }
            }
        }
    }
}

/// A model's file.
enum Bytes {
    Mapped(memmap2::Mmap),
    Read(Vec<u8>),
}

impl Bytes {
    fn all(&self) -> &[u8] {
        match self {
            Bytes::Mapped(map) => map,
            Bytes::Read(all) => all,
        }
    }

    /// The pages read so far are no longer this process's: they stay in the system's cache while
    /// there is room, and come back when they are read again. Not on Windows, which takes them
    /// back by itself when it needs to.
    fn let_go(&self) {
        #[cfg(unix)]
        if let Bytes::Mapped(map) = self {
            // SAFETY: the map is shared and only read, so its pages come back as they were.
            let _ = unsafe { map.unchecked_advise(memmap2::UncheckedAdvice::DontNeed) };
        }
    }
}

struct Gguf<'a> {
    c: &'a gguf_file::Content,
    bytes: Arc<Bytes>,
    pack: bool,
}

impl Gguf<'_> {
    fn tensor(&self, name: &str) -> Result<QTensor> {
        let Some(info) = self.c.tensor_infos.get(name) else { bail!("cannot find tensor {name}") };
        let (elems, block) = (info.shape.elem_count(), info.ggml_dtype.block_size());
        if !elems.is_multiple_of(block) {
            bail!("tensor {name}: {elems} values, not whole blocks of {block}")
        }
        let from = self.c.tensor_data_offset.saturating_add(info.offset) as usize;
        let len = elems / block * info.ggml_dtype.type_size();
        let all = self.bytes.all();
        let Some(part) = from.checked_add(len).and_then(|to| all.get(from..to)) else { bail!("tensor {name} goes past the end of the file") };
        // 4 is the most any of candle's blocks asks for. Files keep to 32; what does not is
        // copied to where it does.
        let (bytes, from) = match part.as_ptr().align_offset(4) {
            0 => (self.bytes.clone(), from),
            _ => (Arc::new(Bytes::Read(part.to_vec())), 0),
        };
        QTensor::new(QStorage::Cpu(Box::new(Part { bytes, from, len, dtype: info.ggml_dtype, pack: self.pack })), info.shape.clone())
    }

    fn matrix(&self, name: &str) -> Result<QMatMul> {
        QMatMul::from_qtensor(self.tensor(name)?)
    }

    fn plain(&self, name: &str) -> Result<Tensor> {
        self.tensor(name)?.dequantize(&Device::Cpu)
    }

    fn norm(&self, name: &str, eps: f64) -> Result<Norm> {
        Ok(Norm { weight: self.plain(name)?, eps: eps as f32 })
    }
}

/// A tensor's blocks where they lie in the model's file.
struct Part {
    bytes: Arc<Bytes>,
    from: usize,
    len: usize,
    dtype: GgmlDType,
    pack: bool,
}

impl Part {
    fn blocks<T: GgmlType>(&self) -> &[T] {
        let bytes = &self.bytes.all()[self.from..self.from + self.len];
        assert!(bytes.as_ptr().cast::<T>().is_aligned());
        // SAFETY: candle's blocks are plain numbers (`repr(C)`, any bits are one), made this way
        // from a file's bytes by candle too, and they lie as their kind asks.
        unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast(), bytes.len() / size_of::<T>()) }
    }
}

/// `$do` with `$xs` the blocks of `$part`, whichever kind they are.
macro_rules! by_kind {
    ($part:expr, $xs:ident => $do:expr) => {
        by_kind!($part, $xs => $do; F32 f32, F16 half::f16, BF16 half::bf16, Q4_0 k::BlockQ4_0, Q4_1 k::BlockQ4_1, Q5_0 k::BlockQ5_0, Q5_1 k::BlockQ5_1,
            Q8_0 k::BlockQ8_0, Q8_1 k::BlockQ8_1, Q2K k::BlockQ2K, Q3K k::BlockQ3K, Q4K k::BlockQ4K, Q5K k::BlockQ5K, Q6K k::BlockQ6K, Q8K k::BlockQ8K)
    };
    ($part:expr, $xs:ident => $do:expr; $($kind:ident $block:ty),*) => {
        match $part.dtype {
            $(GgmlDType::$kind => { let $xs = $part.blocks::<$block>(); $do })*
        }
    };
}

fn floats<T: GgmlType>(blocks: &[T], out: &mut [f32]) {
    T::to_float(blocks, out);
}

impl QuantizedType for Part {
    /// What candle chooses its quick kernels by. Without room for their copy of the matrix it is
    /// told a kind of the same block size that it has none for; the numbers are read by the true
    /// kind all the same, since every use of them is in here.
    fn dtype(&self) -> GgmlDType {
        match self.dtype.block_size() {
            _ if self.pack => self.dtype,
            1 => self.dtype,
            32 => GgmlDType::Q4_1,
            _ => GgmlDType::Q2K,
        }
    }

    fn matmul_t(&self, mkn: (usize, usize, usize), lhs: &[f32], dst: &mut [f32]) -> Result<()> {
        by_kind!(self, xs => k::matmul(mkn, lhs, xs, dst))
    }

    fn matmul_t_f16(&self, mkn: (usize, usize, usize), lhs: &[half::f16], dst: &mut [half::f16]) -> Result<()> {
        by_kind!(self, xs => k::matmul_f16(mkn, lhs, xs, dst))
    }

    fn embedding(&self, ids: &[u32], rows: usize, hidden: usize) -> Result<CpuStorage> {
        let mut out = vec![0f32; ids.len() * hidden];
        by_kind!(self, xs => {
            if rows == 0 || hidden == 0 || !xs.len().is_multiple_of(rows) {
                bail!("{} blocks in {rows} rows", xs.len())
            }
            let row = xs.len() / rows;
            for (&id, out) in ids.iter().zip(out.chunks_exact_mut(hidden)) {
                let Some(from) = xs.get(id as usize * row..(id as usize + 1) * row) else { bail!("word {id} of {rows}") };
                floats(from, out);
            }
        });
        Ok(CpuStorage::F32(out))
    }

    fn dequantize(&self, elem_count: usize) -> Result<CpuStorage> {
        let mut out = vec![0f32; elem_count];
        by_kind!(self, xs => floats(xs, &mut out));
        Ok(CpuStorage::F32(out))
    }

    fn storage_size_in_bytes(&self) -> usize {
        self.len
    }

    fn as_ptr(&self) -> *const u8 {
        self.bytes.all()[self.from..].as_ptr()
    }

    fn block_size(&self) -> usize {
        self.dtype.block_size()
    }

    fn from_float(&mut self, _: &[f32]) {
        unreachable!("a model's file is only read")
    }

    fn from_float_imatrix(&mut self, _: &[f32], _: &[f32], _: usize) {
        unreachable!("a model's file is only read")
    }

    fn size(&self) -> usize {
        self.len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Weights;
    use gguf_file::Value;

    const HIDDEN: usize = 256;
    const WORDS: usize = 64;
    /// Gemma's sliding window, shorter than the prompt.
    const WINDOW: u32 = 8;

    /// A model of `arch` with two layers and invented weights, its matrices of `kind`, written
    /// to a file. `experts`: Mixtral's (a Llama).
    fn model(arch: &str, kind: GgmlDType, experts: u32, to: &std::path::Path) {
        let (heads, kv, width, ffn) = (4, 2, HIDDEN / 4, 256);
        let mut seed = 0f32;
        let mut numbers = |rows: usize, cols: usize| {
            seed += 1.3;
            let v: Vec<f32> = (0..rows * cols).map(|i| ((i as f32 * 0.37 + seed).sin() + (i as f32 * 0.011 * seed).cos()) * 0.05).collect();
            Tensor::from_vec(v, (rows, cols), &Device::Cpu).unwrap()
        };
        let mut all: Vec<(String, QTensor)> = vec![];
        let mut matrix = |name: String, rows: usize, cols: usize| all.push((name, QTensor::quantize(&numbers(rows, cols), kind).unwrap()));
        matrix("token_embd.weight".into(), WORDS, HIDDEN);
        // Gemma's has none of its own, and uses its words'.
        if arch != "gemma3" {
            matrix("output.weight".into(), WORDS, HIDDEN);
        }
        let fused = matches!(arch, "phi3" | "glm4");
        for i in 0..2 {
            let p = format!("blk.{i}");
            if arch == "phi3" {
                matrix(format!("{p}.attn_qkv.weight"), (heads + 2 * kv) * width, HIDDEN);
            } else {
                for (which, n) in [("q", heads), ("k", kv), ("v", kv)] {
                    matrix(format!("{p}.attn_{which}.weight"), n * width, HIDDEN);
                }
            }
            matrix(format!("{p}.attn_output.weight"), HIDDEN, heads * width);
            let each: Vec<String> = if experts > 0 { (0..experts).map(|e| format!(".{e}")).collect() } else { vec![String::new()] };
            for e in each {
                if !fused {
                    matrix(format!("{p}.ffn_gate{e}.weight"), ffn, HIDDEN);
                }
                matrix(format!("{p}.ffn_up{e}.weight"), if fused { 2 * ffn } else { ffn }, HIDDEN);
                matrix(format!("{p}.ffn_down{e}.weight"), HIDDEN, ffn);
            }
            if experts > 0 {
                matrix(format!("{p}.ffn_gate_inp.weight"), experts as usize, HIDDEN);
            }
        }
        let mut row = |name: String, n: usize, at: f32| {
            let v: Vec<f32> = (0..n).map(|i| at + (i as f32 * 0.7).sin() * 0.1).collect();
            all.push((name, QTensor::quantize(&Tensor::from_vec(v, n, &Device::Cpu).unwrap(), GgmlDType::F32).unwrap()));
        };
        row("output_norm.weight".into(), HIDDEN, 1.0);
        for i in 0..2 {
            let p = format!("blk.{i}");
            for (name, n) in [("attn_norm", HIDDEN), ("ffn_norm", HIDDEN), ("attn_q_norm", width), ("attn_k_norm", width), ("post_attention_norm", HIDDEN), ("post_ffw_norm", HIDDEN)] {
                row(format!("{p}.{name}.weight"), n, 1.0);
            }
            if matches!(arch, "qwen2" | "glm4") {
                for (which, n) in [("q", heads), ("k", kv), ("v", kv)] {
                    row(format!("{p}.attn_{which}.bias"), n * width, 0.0);
                }
            }
        }
        let mut md = vec![("general.architecture".to_string(), Value::String(arch.into())), ("general.dtype".into(), Value::U32(0))];
        for (name, v) in [
            ("attention.head_count", heads as u32),
            ("attention.head_count_kv", kv as u32),
            ("attention.key_length", width as u32),
            ("attention.value_length", width as u32),
            ("attention.sliding_window", WINDOW),
            ("attention.sliding_window_type", 2),
            ("block_count", 2),
            ("embedding_length", HIDDEN as u32),
            ("feed_forward_length", ffn as u32),
            ("context_length", 128),
            ("rope.dimension_count", width as u32),
            ("expert_count", experts),
            ("expert_used_count", 2),
        ] {
            md.push((format!("{arch}.{name}"), Value::U32(v)));
        }
        md.push((format!("{arch}.rope.freq_base"), Value::F32(50_000.0)));
        md.push((format!("{arch}.attention.layer_norm_rms_epsilon"), Value::F32(1e-6)));
        let md: Vec<(&str, &Value)> = md.iter().map(|(k, v)| (k.as_str(), v)).collect();
        let all: Vec<(&str, &QTensor)> = all.iter().map(|(k, v)| (k.as_str(), v)).collect();
        gguf_file::write(&mut std::fs::File::create(to).unwrap(), &md, &all).unwrap();
    }

    fn ids(from: usize, to: usize) -> Tensor {
        Tensor::from_vec((from..to).map(|i| (i * 7 % WORDS) as u32).collect::<Vec<_>>(), (1, to - from), &Device::Cpu).unwrap()
    }

    /// How far `a` is from `b`, in the size of `b`'s numbers.
    fn apart(a: &Tensor, b: &Tensor) -> f32 {
        let (a, b): (Vec<f32>, Vec<f32>) = (a.to_vec1().unwrap(), b.to_vec1().unwrap());
        assert_eq!(a.len(), b.len());
        let size = b.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(size > 1e-3 && a.iter().all(|x| x.is_finite()), "nothing to compare");
        a.iter().zip(&b).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max) / size
    }

    /// What candle's own model gives, for each architecture (its matrices plain, so that no
    /// rounding hides a difference), and with the kinds of matrix candle has quick kernels for,
    /// with and without room for their layout: for a prompt read at once or in pieces (one of
    /// them a single token), and for the tokens written after it.
    #[test]
    fn it_gives_what_candles_own_models_give() {
        let dir = std::env::temp_dir().join(format!("coxswain-decoder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.gguf");
        let prompt = 21;
        let plain = crate::chat_hub::ARCHITECTURES.iter().map(|a| (*a, 0)).chain([("llama", 3)]).map(|(a, experts)| (a, experts, GgmlDType::F32));
        for (arch, experts, kind) in plain.chain([GgmlDType::Q4K, GgmlDType::Q6K, GgmlDType::Q8_0].map(|k| ("qwen3", 0, k))) {
            // Rounded matrices: one step of the rounding of what goes in is seen in the numbers.
            let near = if kind == GgmlDType::F32 { 1e-4 } else { 0.2 };
            model(arch, kind, experts, &file);
            let open = || {
                let mut f = std::fs::File::open(&file).unwrap();
                (gguf_file::Content::read(&mut f).unwrap(), f)
            };
            let (c, mut f) = open();
            let mut theirs = Weights::candles(arch, c, &mut f, &Device::Cpu).unwrap();
            let first = theirs.forward(&ids(0, prompt), 0).unwrap();
            let then: Vec<Tensor> = (prompt..prompt + 3).map(|i| theirs.forward(&ids(i, i + 1), i).unwrap()).collect();
            for pack in [true, false] {
                let (c, f) = open();
                let mut ours = Decoder::load(arch, &c, &f, pack).unwrap();
                for pieces in [vec![0, prompt], vec![0, 8, 16, prompt], vec![0, 1, prompt - 1, prompt]] {
                    let what = format!("{arch}, {experts} experts, {kind:?}, pack {pack}, {pieces:?}");
                    let mut last = None;
                    for p in pieces.windows(2) {
                        last = Some(ours.forward(&ids(p[0], p[1]), p[0]).unwrap());
                    }
                    let far = apart(&last.unwrap(), &first);
                    assert!(far < near, "{what}: {far}");
                    // Past its window Gemma's written tokens see less here (`attend`).
                    for (i, theirs) in (prompt..).zip(&then).filter(|_| arch != "gemma3") {
                        let far = apart(&ours.forward(&ids(i, i + 1), i).unwrap(), theirs);
                        assert!(far < near, "{what}, token {i}: {far}");
                    }
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Sizes that leave nothing to share or to split are an error, never a division by zero.
    #[test]
    fn sizes_that_do_not_divide_are_refused() {
        let dir = std::env::temp_dir().join(format!("coxswain-decoder-sizes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.gguf");
        model("llama", GgmlDType::Q4K, 0, &file);
        for (name, n, says) in [("attention.head_count", 0, "0 heads"), ("attention.head_count_kv", 0, "0 key-value"), ("embedding_length", 3, "a head 0"), ("attention.head_count_kv", 3, "cannot share")] {
            let mut f = std::fs::File::open(&file).unwrap();
            let mut c = gguf_file::Content::read(&mut f).unwrap();
            c.metadata.insert(format!("llama.{name}"), Value::U32(n));
            let why = Decoder::load("llama", &c, &f, true).err().unwrap().to_string();
            assert!(why.contains(says), "{name} {n}: {why}");
        }
        let mut f = std::fs::File::open(&file).unwrap();
        let mut c = gguf_file::Content::read(&mut f).unwrap();
        c.tensor_infos.get_mut("blk.0.attn_q.weight").unwrap().shape = (3, 100).into();
        let why = Decoder::load("llama", &c, &f, true).err().unwrap().to_string();
        assert!(why.contains("whole blocks"), "{why}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A matrix of every kind candle can make (not Q8_1 and Q8K) read where it lies in the file: its rows and its products are
    /// candle's own. Without room candle does not lay it out again, which shows in the products:
    /// they stay those of its plain kernels, to the last bit.
    #[test]
    fn a_matrix_in_the_file_is_the_matrix_read() {
        use GgmlDType::*;
        let (rows, cols) = (16, 256);
        let v: Vec<f32> = (0..rows * cols).map(|i| (i as f32 * 0.37).sin() * 0.3).collect();
        let w = Tensor::from_vec(v, (rows, cols), &Device::Cpu).unwrap();
        let x = Tensor::from_vec((0..4 * cols).map(|i| (i as f32 * 0.71).cos()).collect::<Vec<f32>>(), (4, cols), &Device::Cpu).unwrap();
        for kind in [F32, F16, BF16, Q4_0, Q4_1, Q5_0, Q5_1, Q8_0, Q2K, Q3K, Q4K, Q5K, Q6K] {
            let q = QTensor::quantize(&w, kind).unwrap();
            // 3 bytes before it: on no boundary, as a file of its own alignment may have it.
            for before in [64, 61] {
                let mut bytes = vec![0u8; before];
                bytes.extend_from_slice(&q.data().unwrap());
                let info = gguf_file::TensorInfo { ggml_dtype: kind, shape: (rows, cols).into(), offset: before as u64 };
                let c = gguf_file::Content { magic: gguf_file::VersionedMagic::GgufV3, metadata: Default::default(), tensor_infos: [("m".to_string(), info)].into(), tensor_data_offset: 0 };
                let g = Gguf { c: &c, bytes: Arc::new(Bytes::Read(bytes)), pack: false };
                let m = g.tensor("m").unwrap();
                let ids = Tensor::new(&[3u32, 0, 15], &Device::Cpu).unwrap();
                let numbers = |t: Tensor| t.flatten_all().unwrap().to_vec1::<f32>().unwrap();
                assert_eq!(numbers(m.embedding(&ids).unwrap()), numbers(q.embedding(&ids).unwrap()), "{kind:?}");
                assert_eq!(numbers(m.dequantize(&Device::Cpu).unwrap()), numbers(q.dequantize(&Device::Cpu).unwrap()), "{kind:?}");
                assert!(m.embedding(&Tensor::new(&[16u32], &Device::Cpu).unwrap()).is_err(), "no such row");
                if before == 64 {
                    // A row at a time candle has no layout of its own for.
                    let ours = numbers(QMatMul::from_qtensor(m).unwrap().forward(&x).unwrap());
                    for r in 0..rows {
                        let row = w.narrow(0, r, 1).unwrap().force_contiguous().unwrap();
                        let row = QTensor::quantize(&row, kind).unwrap();
                        let theirs = numbers(QMatMul::from_qtensor(row).unwrap().forward(&x).unwrap());
                        let ours: Vec<f32> = (0..4).map(|i| ours[i * rows + r]).collect();
                        if kind.block_size() > 1 {
                            assert_eq!(ours, theirs, "{kind:?}, row {r}");
                        } else {
                            assert!(ours.iter().zip(&theirs).all(|(a, b)| (a - b).abs() < 1e-3), "{kind:?}, row {r}: {ours:?} {theirs:?}");
                        }
                    }
                }
            }
        }
    }
}
