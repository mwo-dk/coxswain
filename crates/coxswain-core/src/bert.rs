//! The built-in model of search by meaning run on the CPU: the forward pass of a BERT (its
//! `Config` and weights as candle reads them), text by text.
//!
//! candle's own `BertModel` is not used here. From 0.11.1 it hands each large step to a pool of
//! candle's: a thread for every core, at the priority of whoever starts it, while the files'
//! passages are to be read on two low threads (`gentle::low_pool`, #2074). So only the matrix
//! products are candle's, which stay on the caller's own pool; the rest are loops over plain
//! numbers.

use candle_core::{Device, Result, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{Config, HiddenAct};

pub(crate) struct Bert {
    words: Tensor,
    positions: Vec<f32>,
    /// What is added to every word: all are of the first kind (`token_type_ids` 0).
    kind: Vec<f32>,
    norm: Norm,
    layers: Vec<Layer>,
    heads: usize,
    width: usize,
    act: HiddenAct,
}

struct Layer {
    query: Dense,
    key: Dense,
    value: Dense,
    attended: Dense,
    attended_norm: Norm,
    up: Dense,
    down: Dense,
    norm: Norm,
}

impl Bert {
    pub fn load(vb: VarBuilder, c: &Config) -> Result<Bert> {
        // Some files name the whole model first.
        let vb = if vb.contains_tensor("embeddings.word_embeddings.weight") { vb } else { vb.pp("bert") };
        let (h, wide, eps) = (c.hidden_size, c.intermediate_size, c.layer_norm_eps as f32);
        let e = vb.pp("embeddings");
        let layer = |i: usize| {
            let l = vb.pp(format!("encoder.layer.{i}"));
            Ok(Layer {
                query: Dense::load(l.pp("attention.self.query"), h, h)?,
                key: Dense::load(l.pp("attention.self.key"), h, h)?,
                value: Dense::load(l.pp("attention.self.value"), h, h)?,
                attended: Dense::load(l.pp("attention.output.dense"), h, h)?,
                attended_norm: Norm::load(l.pp("attention.output.LayerNorm"), h, eps)?,
                up: Dense::load(l.pp("intermediate.dense"), h, wide)?,
                down: Dense::load(l.pp("output.dense"), wide, h)?,
                norm: Norm::load(l.pp("output.LayerNorm"), h, eps)?,
            })
        };
        Ok(Bert {
            words: e.get((c.vocab_size, h), "word_embeddings.weight")?,
            positions: e.get((c.max_position_embeddings, h), "position_embeddings.weight")?.flatten_all()?.to_vec1()?,
            kind: e.get((c.type_vocab_size, h), "token_type_embeddings.weight")?.get(0)?.to_vec1()?,
            norm: Norm::load(e.pp("LayerNorm"), h, eps)?,
            layers: (0..c.num_hidden_layers).map(layer).collect::<Result<_>>()?,
            heads: c.num_attention_heads,
            width: h,
            act: c.hidden_act,
        })
    }

    /// The last layer's numbers for each of `ids`, one after the other.
    pub fn forward(&self, ids: &[u32]) -> Result<Vec<f32>> {
        let (n, h) = (ids.len(), self.width);
        if n * h > self.positions.len() {
            candle_core::bail!("{n} words are more than the model reads");
        }
        let mut x: Vec<f32> = self.words.index_select(&Tensor::new(ids, &Device::Cpu)?, 0)?.flatten_all()?.to_vec1()?;
        add(&mut x, &self.positions);
        x.chunks_exact_mut(h).for_each(|word| add(word, &self.kind));
        self.norm.on(&mut x);
        for l in &self.layers {
            let at = Tensor::from_slice(&x, (n, h), &Device::Cpu)?;
            let mut seen = l.attended.on(&self.attention(l, &at)?)?;
            add(&mut seen, &x);
            l.attended_norm.on(&mut seen);
            let mut wide = l.up.on(&Tensor::from_slice(&seen, (n, h), &Device::Cpu)?)?;
            match self.act {
                HiddenAct::Gelu => wide.iter_mut().for_each(|v| *v *= (candle_core::cpu::erf::erf_f32(*v * std::f32::consts::FRAC_1_SQRT_2) + 1.0) * 0.5),
                HiddenAct::GeluApproximate => wide.iter_mut().for_each(|v| *v *= 0.5 * (1.0 + ((2.0 / std::f32::consts::PI).sqrt() * *v * (1.0 + 0.044715 * *v * *v)).tanh())),
                HiddenAct::Relu => wide.iter_mut().for_each(|v| *v = v.max(0.0)),
            }
            let of = wide.len() / n.max(1);
            x = l.down.on(&Tensor::from_vec(wide, (n, of), &Device::Cpu)?)?;
            add(&mut x, &seen);
            l.norm.on(&mut x);
        }
        Ok(x)
    }

    /// Each word of `x` (words by width) as a mix of all, by how much it looks at each.
    fn attention(&self, l: &Layer, x: &Tensor) -> Result<Tensor> {
        let (n, h) = x.dims2()?;
        let each = h / self.heads;
        // Heads first, then words.
        let split = |d: &Dense| Tensor::from_vec(d.on(x)?, (n, self.heads, each), &Device::Cpu)?.transpose(0, 1)?.contiguous();
        let (q, k, v) = (split(&l.query)?, split(&l.key)?, split(&l.value)?);
        let mut looks: Vec<f32> = q.matmul(&k.t()?)?.flatten_all()?.to_vec1()?;
        let scale = 1.0 / (each as f32).sqrt();
        for row in looks.chunks_exact_mut(n) {
            let most = row.iter().fold(f32::NEG_INFINITY, |m, v| m.max(*v * scale));
            row.iter_mut().for_each(|v| *v = (*v * scale - most).exp());
            let sum: f32 = row.iter().sum();
            row.iter_mut().for_each(|v| *v /= sum);
        }
        Tensor::from_vec(looks, (self.heads, n, n), &Device::Cpu)?.matmul(&v)?.transpose(0, 1)?.contiguous()?.reshape((n, h))
    }
}

/// `x` and as many of `more`, one by one.
fn add(x: &mut [f32], more: &[f32]) {
    x.iter_mut().zip(more).for_each(|(x, m)| *x += m);
}

struct Dense {
    weight: Tensor,
    bias: Vec<f32>,
}

impl Dense {
    fn load(vb: VarBuilder, from: usize, to: usize) -> Result<Dense> {
        // Turned and laid out once: gemm packs it for each product all the same, but from a turned
        // view by its slower way for numbers that lie apart.
        Ok(Dense { weight: vb.get((to, from), "weight")?.t()?.contiguous()?, bias: vb.get(to, "bias")?.to_vec1()? })
    }

    fn on(&self, x: &Tensor) -> Result<Vec<f32>> {
        let mut out: Vec<f32> = x.matmul(&self.weight)?.flatten_all()?.to_vec1()?;
        out.chunks_exact_mut(self.bias.len()).for_each(|word| add(word, &self.bias));
        Ok(out)
    }
}

/// A layer norm: each word's numbers brought to mean 0 and spread 1, then weighed.
struct Norm {
    weight: Vec<f32>,
    bias: Vec<f32>,
    eps: f32,
}

impl Norm {
    fn load(vb: VarBuilder, width: usize, eps: f32) -> Result<Norm> {
        Ok(Norm { weight: vb.get(width, "weight")?.to_vec1()?, bias: vb.get(width, "bias")?.to_vec1()?, eps })
    }

    fn on(&self, x: &mut [f32]) {
        let width = self.weight.len();
        for word in x.chunks_exact_mut(width) {
            let mean = word.iter().sum::<f32>() / width as f32;
            word.iter_mut().for_each(|v| *v -= mean);
            let spread = (word.iter().map(|v| *v * *v).sum::<f32>() / width as f32 + self.eps).sqrt();
            for ((v, w), b) in word.iter_mut().zip(&self.weight).zip(&self.bias) {
                *v = *v / spread * w + b;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use candle_core::DType;
    use candle_transformers::models::bert::BertModel;

    /// The numbers are those of candle's own model, whichever curve the model uses and whether or
    /// not its file names the whole model first. (Small, so candle's pool is not started.)
    #[test]
    fn it_gives_what_candles_own_model_gives() {
        let (config, _, weights) = crate::hub_models::tests::tiny_bert(40, 8, 32);
        let config: Config = serde_json::from_slice(&config).unwrap();
        let named = candle_core::safetensors::load_buffer(&weights, &Device::Cpu).unwrap();
        let prefixed: std::collections::HashMap<_, _> = named.iter().map(|(k, v)| (format!("bert.{k}"), v.clone())).collect();
        let ids = [3u32, 17, 5, 39, 1, 0, 22];
        for act in [HiddenAct::Gelu, HiddenAct::GeluApproximate, HiddenAct::Relu] {
            let config = Config { hidden_act: act, ..config.clone() };
            let vb = |w| VarBuilder::from_tensors(w, DType::F32, &Device::Cpu);
            let ours = Bert::load(vb(named.clone()), &config).unwrap().forward(&ids).unwrap();
            assert_eq!(Bert::load(vb(prefixed.clone()), &config).unwrap().forward(&ids).unwrap(), ours);
            let input = Tensor::new(&ids, &Device::Cpu).unwrap().unsqueeze(0).unwrap();
            let theirs = BertModel::load(vb(named.clone()), &config).unwrap().forward(&input, &input.zeros_like().unwrap(), None).unwrap();
            let theirs = theirs.flatten_all().unwrap().to_vec1::<f32>().unwrap();
            assert_eq!(ours.len(), theirs.len());
            for (a, b) in ours.iter().zip(&theirs) {
                assert!((a - b).abs() < 1e-5, "{act:?}: {a} and {b}");
            }
        }
        let model = Bert::load(VarBuilder::from_tensors(named, DType::F32, &Device::Cpu), &config).unwrap();
        assert!(model.forward(&[1; 33]).is_err(), "more words than it has places for");
    }
}
