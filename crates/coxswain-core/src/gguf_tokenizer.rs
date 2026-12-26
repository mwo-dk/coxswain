//! A tokenizer made from a GGUF file's own `tokenizer.ggml.*` entries, for a model whose
//! repository, and the model it was made from, offer no `tokenizer.json` (Meta's Llama and
//! Google's Gemma bases are behind a login). Two kinds of file are read: `gpt2` (byte-level BPE,
//! with the pre-tokenizer of `tokenizer.ggml.pre`) and `llama` (SentencePiece, as Gemma and
//! Llama 2 use it).
//!
//! The entries come from strangers, so every count, length and id is checked before it is used
//! and an inconsistent file is refused, with the reason, not guessed at. A repository's own
//! `tokenizer.json` is preferred whenever there is one (`chat_hub::download_from`).

use std::collections::HashMap;

use candle_core::quantized::gguf_file::{self, Value};
use tokenizers::models::bpe::{Vocab, BPE};
use tokenizers::normalizers::{Prepend, Replace};
use tokenizers::pre_tokenizers::byte_level::ByteLevel;
use tokenizers::pre_tokenizers::split::{Split, SplitPattern};
use tokenizers::{AddedToken, DecoderWrapper, NormalizerWrapper, PreTokenizerWrapper, SplitDelimiterBehavior, Tokenizer};

/// The most tokens, merges and added tokens, and the longest token in bytes. Real vocabularies
/// stay far below these (Gemma 3's 262,144 tokens are the most), and the header's own limits
/// (`chat_hub::header_bounded`) hold the sizes of the arrays before they get here.
const MOST_TOKENS: usize = 1 << 20;
const MOST_MERGES: usize = 1 << 21;
/// Marked tokens (control and user defined: found in text as one token): their number, the
/// longest, and all their bytes together, since each is a pattern in an automaton. Gemma 3 has
/// about 6,400 short ones.
const MOST_ADDED: usize = 1 << 14;
const MOST_MARK: usize = 128;
const MOST_MARKS_BYTES: usize = 1 << 20;
const MOST_TOKEN: usize = 512;
/// Bytes hashed to find the merges a SentencePiece vocabulary implies; a crafted vocabulary of
/// long tokens would cost the square of their lengths.
const MOST_WORK: u64 = 1 << 27;

/// SentencePiece's mark for a space.
const SPACE: &str = "\u{2581}";

/// Token types, as `tokenizer.ggml.token_type` gives them.
const UNKNOWN: i128 = 2;
const CONTROL: i128 = 3;
const USER: i128 = 4;
const BYTE: i128 = 6;

/// GPT-2's split of text before the byte-level BPE, and the variants of the models that change
/// it (`tokenizer.ggml.pre` in llama.cpp's naming).
const GPT2: &str = r"'s|'t|'re|'ve|'m|'ll|'d| ?\p{L}+| ?\p{N}+| ?[^\s\p{L}\p{N}]+|\s+(?!\S)|\s+";
const LLAMA3: &str = r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+";
const QWEN2: &str = r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}| ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+";

/// What a `tokenizer.ggml.pre` says: the split of text before the merges, whether the BPE skips
/// its merges for a word that is a token already (as Llama 3's `tokenizer.json` says), and
/// whether the text is put in Unicode normal form C first (as Qwen's does).
struct Pre {
    regex: &'static str,
    ignore_merges: bool,
    nfc: bool,
}

/// The values read. `default` and no value are refused: converters write them for a tokenizer
/// they did not recognise, and a guessed split would give the wrong ids without a word.
fn pre(name: &str) -> Option<Pre> {
    let (regex, ignore_merges, nfc) = match name {
        "gpt-2" | "gpt2" => (GPT2, false, false),
        "llama-bpe" | "llama3" | "llama-v3" => (LLAMA3, true, false),
        "qwen2" => (QWEN2, false, true),
        _ => return None,
    };
    Some(Pre { regex, ignore_merges, nfc })
}

/// What `c`'s header says its tokenizer is, built: why not, in words. A panic in the builders
/// is caught and said the same.
pub(crate) fn build(c: &gguf_file::Content) -> Result<Tokenizer, String> {
    crate::chat_hub::caught(|| make(c)).unwrap_or_else(|| Err("the tokenizer cannot be built".into()))
}

fn make(c: &gguf_file::Content) -> Result<Tokenizer, String> {
    let m = &c.metadata;
    let text = |k: &str| m.get(k).and_then(|v| v.to_string().ok()).map(String::as_str);
    let Some(kind) = text("tokenizer.ggml.model") else {
        return Err("the file has no tokenizer".into());
    };
    let tokens = strings(m.get("tokenizer.ggml.tokens"))?;
    let n = tokens.len();
    if n == 0 || n > MOST_TOKENS {
        return Err(format!("a vocabulary of {n} tokens"));
    }
    if let Some(t) = tokens.iter().find(|t| t.len() > MOST_TOKEN) {
        return Err(format!("a token of {} bytes", t.len()));
    }
    let types = match m.get("tokenizer.ggml.token_type") {
        None => vec![1; n],
        Some(v) => {
            let v = array(v, "token types")?;
            if v.len() != n {
                return Err(format!("{n} tokens but {} token types", v.len()));
            }
            v.iter()
                .map(|t| crate::chat_hub::int(t).filter(|t| (1..=BYTE).contains(t)).ok_or_else(|| "a token type that is none".to_string()))
                .collect::<Result<_, _>>()?
        }
    };
    // Each id the header names is a token of the vocabulary, or none.
    let id = |k: &str| -> Result<Option<u32>, String> {
        let Some(v) = m.get(k) else { return Ok(None) };
        let i = crate::chat_hub::int(v).ok_or_else(|| format!("{k} is not a number"))?;
        usize::try_from(i).ok().filter(|&i| i < n).map(|i| Some(i as u32)).ok_or_else(|| format!("{k} is {i}, past the {n} tokens"))
    };
    let unknown = id("tokenizer.ggml.unknown_token_id")?;
    // The tokens the header names are marks too, whatever type it gives them.
    let mut named = vec![];
    for k in ["tokenizer.ggml.bos_token_id", "tokenizer.ggml.eos_token_id", "tokenizer.ggml.padding_token_id", "tokenizer.ggml.eot_token_id", "tokenizer.ggml.eom_token_id"] {
        named.extend(id(k)?);
    }
    named.extend(unknown);
    let mut vocab: HashMap<String, u32> = HashMap::with_capacity(n);
    for (i, t) in tokens.iter().enumerate() {
        if vocab.insert(t.clone(), i as u32).is_some() {
            return Err(format!("the token {:?} twice", cut(t)));
        }
    }
    let mut tok = match kind {
        "gpt2" => byte_level(m, text("tokenizer.ggml.pre"), &vocab)?,
        "llama" => sentence_piece(m, &tokens, &types, &vocab, unknown)?,
        other => return Err(format!("a tokenizer of the kind {:?}", cut(other))),
    };
    // The marks of a chat (`<|im_start|>`, `<start_of_turn>`) are found in text as one token.
    let mut marked = Vec::new();
    let mut bytes = 0usize;
    for (i, (t, kind)) in tokens.iter().zip(&types).enumerate() {
        let special = matches!(*kind, CONTROL | UNKNOWN) || named.contains(&(i as u32));
        if t.is_empty() || !(special || *kind == USER) {
            continue;
        }
        bytes += t.len();
        if t.len() > MOST_MARK || bytes > MOST_MARKS_BYTES || marked.len() >= MOST_ADDED {
            return Err("more marked tokens than a model has, or longer".to_string());
        }
        marked.push(AddedToken::from(t.as_str(), special).normalized(false));
    }
    // One call: the automaton that finds them in text is built once.
    tok.add_tokens(marked).map_err(|e| e.to_string())?;
    // Every token still has the id the file gave it: an added token never moves one.
    if tok.get_vocab_size(true) != n || tokens.iter().enumerate().any(|(i, t)| tok.token_to_id(t) != Some(i as u32)) {
        return Err("the tokens do not keep their numbers".into());
    }
    Ok(tok)
}

/// An array in the header.
fn array<'a>(v: &'a Value, what: &str) -> Result<&'a [Value], String> {
    v.to_vec().map(Vec::as_slice).map_err(|_| format!("{what} are not a list"))
}

fn strings(v: Option<&Value>) -> Result<Vec<String>, String> {
    let v = v.ok_or("the file has no tokens")?;
    array(v, "the tokens")?
        .iter()
        .map(|t| t.to_string().map(String::clone).map_err(|_| "a token that is no text".to_string()))
        .collect()
}

/// A byte-level BPE (GPT-2, Llama 3, Qwen): `merges` as "left right" lines, each side and the
/// result a token.
fn byte_level(m: &HashMap<String, Value>, pre_name: Option<&str>, vocab: &HashMap<String, u32>) -> Result<Tokenizer, String> {
    let pre = pre_name.and_then(pre).ok_or_else(|| format!("a pre-tokenizer {:?}, which is not read", pre_name.map(cut)))?;
    let lines = strings(Some(m.get("tokenizer.ggml.merges").ok_or("the file has no merges")?))?;
    if lines.len() > MOST_MERGES {
        return Err(format!("{} merges", lines.len()));
    }
    let mut merges = Vec::with_capacity(lines.len());
    for line in &lines {
        // A token has no space (a space is `Ġ` here), so the first one divides the pair.
        let (a, b) = line.split_once(' ').filter(|(a, b)| !a.is_empty() && !b.is_empty()).ok_or_else(|| format!("the merge {:?} is no pair", cut(line)))?;
        if !vocab.contains_key(a) || !vocab.contains_key(b) || !vocab.contains_key(&format!("{a}{b}")) {
            return Err(format!("the merge {:?} names a token that is not there", cut(line)));
        }
        merges.push((a.to_string(), b.to_string()));
    }
    let bpe = BPE::builder().vocab_and_merges(own(vocab), merges).ignore_merges(pre.ignore_merges).build().map_err(|e| e.to_string())?;
    let split = Split::new(SplitPattern::Regex(pre.regex.into()), SplitDelimiterBehavior::Isolated, false).map_err(|e| e.to_string())?;
    let mut t = Tokenizer::new(bpe);
    t.with_pre_tokenizer(Some(PreTokenizerWrapper::Sequence(tokenizers::pre_tokenizers::sequence::Sequence::new(vec![
        split.into(),
        ByteLevel::new(false, true, false).into(),
    ]))));
    if pre.nfc {
        t.with_normalizer(Some(tokenizers::normalizers::NFC)).map_err(|e| e.to_string())?;
    }
    t.with_decoder(Some(tokenizers::decoders::byte_level::ByteLevel::default()));
    Ok(t)
}

/// A SentencePiece model (Llama 2, Gemma): the merges are the splits of each token into two
/// tokens, the highest score first, as SentencePiece and llama.cpp join the pieces of a word.
fn sentence_piece(m: &HashMap<String, Value>, tokens: &[String], types: &[i128], vocab: &HashMap<String, u32>, unknown: Option<u32>) -> Result<Tokenizer, String> {
    // A character the vocabulary lacks becomes the unknown token, which the file must have.
    let unknown = unknown.or_else(|| types.iter().position(|t| *t == UNKNOWN).map(|i| i as u32));
    if unknown.is_none() {
        return Err("the file has no unknown token".into());
    }
    let scores = array(m.get("tokenizer.ggml.scores").ok_or("the file has no token scores")?, "the scores")?;
    if scores.len() != tokens.len() {
        return Err(format!("{} tokens but {} scores", tokens.len(), scores.len()));
    }
    let scores: Vec<f32> = scores
        .iter()
        .map(|s| match s {
            Value::F32(f) => Some(*f),
            Value::F64(f) => Some(*f as f32),
            _ => None,
        })
        .map(|s| s.filter(|f| f.is_finite()).ok_or_else(|| "a score that is no number".to_string()))
        .collect::<Result<_, _>>()?;
    let prefix = match m.get("tokenizer.ggml.add_space_prefix") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("add_space_prefix is no flag".into()),
    };
    let mut work = 0u64;
    // Candidates are kept as (score, token, where it is cut) until the list is final, and
    // counted as they are found: a crafted vocabulary is refused at the limit, not after it.
    let mut found: Vec<(f32, u32, usize)> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let cuts: Vec<usize> = t.char_indices().map(|(at, _)| at).skip(1).collect();
        work = work.saturating_add((cuts.len() as u64 + 1).saturating_mul(t.len() as u64));
        if work > MOST_WORK {
            return Err("a vocabulary that takes too long to read".into());
        }
        for at in cuts {
            let (a, b) = t.split_at(at);
            if vocab.contains_key(a) && vocab.contains_key(b) {
                if found.len() >= MOST_MERGES {
                    return Err(format!("more than {MOST_MERGES} merges"));
                }
                found.push((scores[i], i as u32, at));
            }
        }
    }
    // Highest score first; of equal scores, the token first in the file.
    found.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let merges: Vec<(String, String)> = found
        .into_iter()
        .map(|(_, i, at)| {
            let (a, b) = tokens[i as usize].split_at(at);
            (a.to_string(), b.to_string())
        })
        .collect();
    let mut bpe = BPE::builder().vocab_and_merges(own(vocab), merges).byte_fallback(true);
    if let Some(u) = unknown {
        bpe = bpe.unk_token(tokens[u as usize].clone());
    }
    let bpe = bpe.build().map_err(|e| e.to_string())?;
    let mut t = Tokenizer::new(bpe);
    let space = Replace::new(" ", SPACE).map_err(|e| e.to_string())?;
    let mut normalizers: Vec<NormalizerWrapper> = Vec::new();
    if prefix {
        normalizers.push(Prepend::new(SPACE.into()).into());
    }
    normalizers.push(space.into());
    t.with_normalizer(Some(tokenizers::normalizers::Sequence::new(normalizers))).map_err(|e| e.to_string())?;
    let back = Replace::new(SPACE, " ").map_err(|e| e.to_string())?;
    let mut decoders: Vec<DecoderWrapper> = vec![back.into(), tokenizers::decoders::byte_fallback::ByteFallback::new().into(), tokenizers::decoders::fuse::Fuse::new().into()];
    if prefix {
        decoders.push(tokenizers::decoders::strip::Strip::new(' ', 1, 0).into());
    }
    t.with_decoder(Some(tokenizers::decoders::sequence::Sequence::new(decoders)));
    Ok(t)
}

/// The vocabulary in the map the builder takes.
fn own(vocab: &HashMap<String, u32>) -> Vocab {
    vocab.iter().map(|(k, v)| (k.clone(), *v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header with `entries`, read back as candle reads a file's.
    fn content(entries: Vec<(&str, Value)>) -> gguf_file::Content {
        let md: Vec<(&str, &Value)> = entries.iter().map(|(k, v)| (*k, v)).collect();
        let mut out = std::io::Cursor::new(Vec::new());
        gguf_file::write(&mut out, &md, &[]).unwrap();
        out.set_position(0);
        gguf_file::Content::read(&mut out).unwrap()
    }

    fn texts(v: &[&str]) -> Value {
        Value::Array(v.iter().map(|s| Value::String((*s).into())).collect())
    }

    fn numbers(v: &[i32]) -> Value {
        Value::Array(v.iter().map(|n| Value::I32(*n)).collect())
    }

    /// GPT-2's letters for the 256 bytes: the ones that print as themselves, the rest moved up.
    fn byte_letters() -> Vec<char> {
        let mut shown: Vec<u32> = (33..=126).chain(161..=172).chain(174..=255).collect();
        let mut letters = shown.clone();
        let mut more = 0;
        for b in 0..256 {
            if !shown.contains(&b) {
                shown.push(b);
                letters.push(256 + more);
                more += 1;
            }
        }
        let mut by_byte = vec!['\0'; 256];
        for (b, l) in shown.iter().zip(&letters) {
            by_byte[*b as usize] = char::from_u32(*l).unwrap();
        }
        by_byte
    }

    const MERGES: [&str; 5] = ["h e", "he l", "l o", "hel lo", "\u{120}  w"];

    /// The tokens of a tiny byte-level BPE, the merges (the last with a space as the letter
    /// `Ġ`), and a mark of a chat.
    fn bpe_tokens() -> (Vec<String>, Vec<String>) {
        let mut tokens: Vec<String> = byte_letters().iter().map(|c| c.to_string()).collect();
        tokens.extend(["he", "hel", "lo", "hello", "\u{120}w"].map(String::from));
        tokens.push("<|im_start|>".into());
        let merges = MERGES.iter().map(|m| m.replace("  ", " ")).collect();
        (tokens, merges)
    }

    fn bpe_entries<'a>(tokens: &[String], merges: &[String], pre: &'a str) -> Vec<(&'a str, Value)> {
        let t: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let m: Vec<&str> = merges.iter().map(String::as_str).collect();
        let mut types = vec![1; tokens.len()];
        *types.last_mut().unwrap() = 3;
        vec![
            ("tokenizer.ggml.model", Value::String("gpt2".into())),
            ("tokenizer.ggml.pre", Value::String(pre.into())),
            ("tokenizer.ggml.tokens", texts(&t)),
            ("tokenizer.ggml.token_type", numbers(&types)),
            ("tokenizer.ggml.merges", texts(&m)),
            ("tokenizer.ggml.eos_token_id", Value::U32(tokens.len() as u32 - 1)),
        ]
    }

    /// The same tokenizer as a repository's `tokenizer.json` says it, written by hand.
    fn reference(tokens: &[String], merges: &[String], regex: &str) -> Tokenizer {
        let vocab: serde_json::Map<String, serde_json::Value> = tokens.iter().enumerate().map(|(i, t)| (t.clone(), i.into())).collect();
        let json = serde_json::json!({
            "version": "1.0", "truncation": null, "padding": null,
            "added_tokens": [{ "id": tokens.len() - 1, "content": "<|im_start|>", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true }],
            "normalizer": null,
            "pre_tokenizer": { "type": "Sequence", "pretokenizers": [
                { "type": "Split", "pattern": { "Regex": regex }, "behavior": "Isolated", "invert": false },
                { "type": "ByteLevel", "add_prefix_space": false, "trim_offsets": true, "use_regex": false }
            ] },
            "post_processor": null,
            "decoder": { "type": "ByteLevel", "add_prefix_space": true, "trim_offsets": true, "use_regex": true },
            "model": { "type": "BPE", "vocab": vocab, "merges": merges, "unk_token": null, "fuse_unk": false, "byte_fallback": false }
        });
        Tokenizer::from_bytes(serde_json::to_vec(&json).unwrap()).unwrap()
    }

    const SAMPLES: [&str; 5] = ["hello world", "Hello, hello!  <|im_start|>user\nhello 1234", "  ünï cödé 日本 hello\n\n", "it's they'll HELLO", ""];

    #[test]
    fn a_byte_level_bpe_gives_the_ids_of_the_tokenizer_json_made_from_it() {
        let (tokens, merges) = bpe_tokens();
        for (pre, regex) in [("gpt2", GPT2), ("gpt-2", GPT2), ("llama-bpe", LLAMA3), ("llama-v3", LLAMA3), ("qwen2", QWEN2)] {
            let own = build(&content(bpe_entries(&tokens, &merges, pre))).unwrap();
            let json = reference(&tokens, &merges, regex);
            for text in SAMPLES {
                let (a, b) = (own.encode(text, false).unwrap(), json.encode(text, false).unwrap());
                // Llama 3's file skips merges for a word that is a token; none here differs.
                assert_eq!(a.get_ids(), b.get_ids(), "{pre}: {text:?}");
                assert_eq!(own.decode(a.get_ids(), false).unwrap(), text, "{pre}: {text:?}");
            }
            // The words merge, the mark of a chat is one token.
            let hello = own.encode("hello", false).unwrap();
            assert_eq!(hello.get_ids().len(), 1);
            assert_eq!(own.encode("<|im_start|>", false).unwrap().get_ids(), &[tokens.len() as u32 - 1]);
        }
    }

    /// A SentencePiece vocabulary: the unknown, the marks, the space mark, letters, words, bytes.
    fn sp_entries() -> Vec<(&'static str, Value)> {
        let tokens = ["<unk>", "<s>", "</s>", "\u{2581}", "h", "e", "l", "o", "he", "ll", "hell", "hello", "\u{2581}hello", "<0x0A>", "<0xC3>", "<0xBC>"];
        let scores = [0.0, 0.0, 0.0, -10.0, -9.0, -9.0, -9.0, -9.0, -4.0, -5.0, -3.0, -2.0, -1.0, 0.0, 0.0, 0.0];
        let types = [2, 3, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 6, 6, 6];
        vec![
            ("tokenizer.ggml.model", Value::String("llama".into())),
            ("tokenizer.ggml.tokens", texts(&tokens)),
            ("tokenizer.ggml.scores", Value::Array(scores.iter().map(|s| Value::F32(*s)).collect())),
            ("tokenizer.ggml.token_type", numbers(&types)),
            ("tokenizer.ggml.unknown_token_id", Value::U32(0)),
            ("tokenizer.ggml.bos_token_id", Value::U32(1)),
            ("tokenizer.ggml.eos_token_id", Value::U32(2)),
        ]
    }

    #[test]
    fn a_sentence_piece_vocabulary_joins_by_score_and_falls_back_to_bytes() {
        let t = build(&content(sp_entries())).unwrap();
        let ids = |s: &str| t.encode(s, false).unwrap().get_ids().to_vec();
        // The space mark leads the text, and the pieces join best score first.
        assert_eq!(ids("hello"), [12]);
        assert_eq!(ids("hello hello"), [12, 12]);
        assert_eq!(ids("hell"), [3, 10]);
        // A letter the vocabulary lacks is its bytes; a mark in the text is one token.
        assert_eq!(ids("\u{fc}"), [3, 14, 15]);
        assert_eq!(ids("\n"), [3, 13]);
        assert_eq!(ids("<s>hello"), [1, 12]);
        assert_eq!(t.decode(&[12, 12], false).unwrap(), "hello hello");
        assert_eq!(t.decode(&[3, 14, 15], false).unwrap(), "\u{fc}");
        // Without a space prefix (Gemma) the text starts as it is.
        let mut gemma = sp_entries();
        gemma.push(("tokenizer.ggml.add_space_prefix", Value::Bool(false)));
        let g = build(&content(gemma)).unwrap();
        assert_eq!(g.encode("hell", false).unwrap().get_ids(), &[10]);
    }

    /// The BPE entries with `edit` applied: the file is refused, saying `why`.
    fn refused(entries: Vec<(&str, Value)>, why: &str) {
        match build(&content(entries)) {
            Ok(_) => panic!("built, but should say {why:?}"),
            Err(said) => assert!(said.contains(why), "{said:?} does not say {why:?}"),
        }
    }

    fn set(entries: &mut Vec<(&str, Value)>, key: &'static str, v: Value) {
        entries.retain(|(k, _)| *k != key);
        entries.push((key, v));
    }

    #[test]
    fn crafted_tokenizer_entries_are_refused() {
        let (tokens, merges) = bpe_tokens();
        let n = tokens.len() as u32;
        let base = || bpe_entries(&tokens, &merges, "gpt2");
        // Ids past the vocabulary, or no numbers.
        for key in ["tokenizer.ggml.bos_token_id", "tokenizer.ggml.eos_token_id", "tokenizer.ggml.padding_token_id", "tokenizer.ggml.unknown_token_id"] {
            let mut e = base();
            set(&mut e, key, Value::U32(n));
            refused(e, "past the");
            let mut e = base();
            set(&mut e, key, Value::I32(-1));
            refused(e, "past the");
            let mut e = base();
            set(&mut e, key, Value::String("1".into()));
            refused(e, "not a number");
        }
        // Lengths that do not match.
        let mut e = base();
        set(&mut e, "tokenizer.ggml.token_type", numbers(&[1, 1]));
        refused(e, "token types");
        let mut e = base();
        set(&mut e, "tokenizer.ggml.token_type", numbers(&vec![9; tokens.len()]));
        refused(e, "token type");
        // Merges that name nothing, are no pair, or make a token that is not there.
        for (merge, why) in [("h zzz", "not there"), ("he lo", "not there"), ("hello", "no pair"), (" h", "no pair")] {
            let mut e = base();
            set(&mut e, "tokenizer.ggml.merges", texts(&[merge]));
            refused(e, why);
        }
        // A token twice, one too long, an unread pre-tokenizer or kind, no tokens at all.
        let mut dup = tokens.clone();
        dup[1] = dup[0].clone();
        refused(bpe_entries(&dup, &merges, "gpt2"), "twice");
        let mut long = tokens.clone();
        long[0] = "x".repeat(MOST_TOKEN + 1);
        refused(bpe_entries(&long, &merges, "gpt2"), "a token of");
        for pre in ["deepseek-llm", "default", "", "qwen3"] {
            refused(bpe_entries(&tokens, &merges, pre), "not read");
        }
        let mut e = base();
        e.retain(|(k, _)| *k != "tokenizer.ggml.pre");
        refused(e, "not read");
        let mut e = base();
        e.retain(|(k, _)| *k != "tokenizer.ggml.merges");
        refused(e, "no merges");
        // A mark too long to be one, and a mark by the header's own ids when no type says so.
        let mut long = tokens.clone();
        *long.last_mut().unwrap() = "<".repeat(MOST_MARK + 1);
        refused(bpe_entries(&long, &[], "gpt2"), "marked tokens");
        let mut e = base();
        e.retain(|(k, _)| *k != "tokenizer.ggml.token_type");
        let t = build(&content(e)).unwrap();
        assert_eq!(t.encode("<|im_start|>", false).unwrap().get_ids(), &[n - 1], "named by the eos id");
        assert!(t.encode("<|im_start|>x", false).unwrap().get_ids().len() == 2);
        let mut e = base();
        set(&mut e, "tokenizer.ggml.model", Value::String("rwkv".into()));
        refused(e, "kind");
        let mut e = base();
        set(&mut e, "tokenizer.ggml.tokens", Value::Array(vec![]));
        refused(e, "0 tokens");
        let mut e = base();
        set(&mut e, "tokenizer.ggml.tokens", Value::String("x".into()));
        refused(e, "not a list");
        let mut e = base();
        set(&mut e, "tokenizer.ggml.tokens", Value::Array(vec![Value::U32(1)]));
        refused(e, "no text");
        let mut e = base();
        e.retain(|(k, _)| *k != "tokenizer.ggml.model");
        refused(e, "no tokenizer");
    }

    #[test]
    fn crafted_sentence_piece_entries_are_refused() {
        let mut e = sp_entries();
        e.retain(|(k, _)| *k != "tokenizer.ggml.unknown_token_id");
        set(&mut e, "tokenizer.ggml.token_type", numbers(&[1; 16]));
        refused(e, "no unknown token");
        let mut e = sp_entries();
        e.retain(|(k, _)| *k != "tokenizer.ggml.scores");
        refused(e, "no token scores");
        let mut e = sp_entries();
        set(&mut e, "tokenizer.ggml.scores", Value::Array(vec![Value::F32(0.0)]));
        refused(e, "scores");
        let mut e = sp_entries();
        let mut scores = vec![Value::F32(0.0); 16];
        scores[3] = Value::F32(f32::NAN);
        set(&mut e, "tokenizer.ggml.scores", Value::Array(scores));
        refused(e, "no number");
        let mut e = sp_entries();
        set(&mut e, "tokenizer.ggml.add_space_prefix", Value::U32(1));
        refused(e, "no flag");
    }

    #[test]
    fn a_vocabulary_past_the_limits_is_refused_without_the_work() {
        // Too many tokens: refused by their number alone.
        let many: Vec<String> = (0..=MOST_TOKENS).map(|i| i.to_string()).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let e = vec![("tokenizer.ggml.model", Value::String("gpt2".into())), ("tokenizer.ggml.tokens", texts(&many))];
        refused(e, "a vocabulary of");
        // Long tokens whose splits would take the square of their lengths.
        let long: Vec<String> = (0..4096).map(|i| format!("{i:04}{}", "a".repeat(MOST_TOKEN - 4))).collect();
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        let e = vec![
            ("tokenizer.ggml.model", Value::String("llama".into())),
            ("tokenizer.ggml.tokens", texts(&long)),
            ("tokenizer.ggml.unknown_token_id", Value::U32(0)),
            ("tokenizer.ggml.scores", Value::Array(vec![Value::F32(0.0); long.len()])),
        ];
        refused(e, "too long");
        // More merges than any model has: refused as they are found.
        let mut many = vec![String::new()];
        for _ in 0..9 {
            many = many.iter().flat_map(|w| ["a", "b", "c", "d"].map(|c| format!("{w}{c}"))).collect::<Vec<_>>().into_iter().chain(many).collect();
        }
        many.retain(|w| !w.is_empty());
        many.sort();
        many.dedup();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let e = vec![
            ("tokenizer.ggml.model", Value::String("llama".into())),
            ("tokenizer.ggml.tokens", texts(&many)),
            ("tokenizer.ggml.unknown_token_id", Value::U32(0)),
            ("tokenizer.ggml.scores", Value::Array(vec![Value::F32(0.0); many.len()])),
        ];
        refused(e, "merges");
        // More added tokens than any model has.
        let marks: Vec<String> = (0..=MOST_ADDED).map(|i| format!("<m{i}>")).collect();
        let marks: Vec<&str> = marks.iter().map(String::as_str).collect();
        let e = vec![
            ("tokenizer.ggml.model", Value::String("gpt2".into())),
            ("tokenizer.ggml.tokens", texts(&marks)),
            ("tokenizer.ggml.pre", Value::String("gpt2".into())),
            ("tokenizer.ggml.token_type", numbers(&vec![3; marks.len()])),
            ("tokenizer.ggml.merges", texts(&[])),
        ];
        refused(e, "marked tokens");
    }
}

/// The start of a text from the file, for a message: a header's text may be megabytes long.
fn cut(s: &str) -> &str {
    let mut end = s.len().min(80);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
