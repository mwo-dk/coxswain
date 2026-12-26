//! The guided setup of search by meaning and Ask, for both apps: which model servers answer on
//! this machine and what each of their models can do (make vectors, answer), what the machine
//! has to run them on, what suits it best, and whether a server really uses the graphics card.
//! Nothing is downloaded here unless `pull` is called, and nothing leaves the machine but the
//! requests to the servers asked about.

use crate::meaning::{ollama_caps, ollama_show, said, shown};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// A kind of model server; they are equals here, each with its own way of saying what it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ollama,
    Lemonade,
    LmStudio,
    LlamaCpp,
    /// Strata and Basalt (NVIDIA Blackwell) answer llama.cpp's `/props` on 8080, and say who
    /// they are there or in the model list.
    Strata,
    Basalt,
    Jan,
    LocalAi,
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Ollama => "Ollama",
            Kind::Lemonade => "Lemonade",
            Kind::LmStudio => "LM Studio",
            Kind::LlamaCpp => "llama.cpp",
            Kind::Strata => "Strata",
            Kind::Basalt => "Basalt",
            Kind::Jan => "Jan",
            Kind::LocalAi => "LocalAI",
            Kind::Other => "OpenAI API",
        }
    }
}

/// A model on a server, and what it can do.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub name: String,
    /// It makes vectors (an embedding model).
    pub embed: bool,
    /// It answers (a chat model).
    pub chat: bool,
    /// Billions of weights, as the server says (Ollama); else `size` reads them from the name.
    #[serde(default)]
    pub params: Option<f64>,
    /// The most tokens it takes at once, when the server says: Ollama's `/api/show`,
    /// Lemonade's and LM Studio's model lists, llama.cpp's `meta`.
    #[serde(default)]
    pub context: Option<usize>,
}

/// A model's context size as an OpenAI-style server's list gives it, under the names Lemonade,
/// LM Studio and llama.cpp use.
fn ctx_of(m: &serde_json::Value) -> Option<usize> {
    ["max_context_window", "context_length", "max_context_length"]
        .iter()
        .find_map(|k| m[k].as_u64())
        .or_else(|| m["meta"]["n_ctx_train"].as_u64())
        .map(|n| n as usize)
}

/// An Ollama model's context size, from `/api/show`'s `model_info`.
fn ollama_context(show: &serde_json::Value) -> Option<usize> {
    show["model_info"]
        .as_object()?
        .iter()
        .find(|(k, _)| k.ends_with(".context_length"))
        .and_then(|(_, n)| n.as_u64())
        .map(|n| n as usize)
}

/// A server that answered.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Found {
    pub kind: Kind,
    /// The address as Settings takes it: Ollama's own, or the OpenAI API's base.
    pub url: String,
    /// `meaning_engine` for it: "ollama" or "openai".
    pub engine: String,
    pub models: Vec<Model>,
}

/// Where the servers listen unless told otherwise. Lemonade moved from 8000 to 13305; llama.cpp's
/// server and LocalAI share 8080.
const PLACES: [(Kind, &str); 7] = [
    (Kind::Ollama, "http://localhost:11434"),
    (Kind::Lemonade, "http://localhost:13305/api/v1"),
    (Kind::Lemonade, "http://localhost:8000/api/v1"),
    (Kind::LmStudio, "http://localhost:1234/v1"),
    (Kind::Jan, "http://localhost:1337/v1"),
    (Kind::LlamaCpp, "http://localhost:8080/v1"),
    (Kind::Other, "http://localhost:8000/v1"),
];

fn agent(timeout: Duration) -> ureq::Agent {
    crate::meaning::agent(|b| b.timeout_global(Some(timeout)).http_status_as_error(false))
}

fn get(agent: &ureq::Agent, url: &str, key: Option<&str>) -> Option<serde_json::Value> {
    let mut req = agent.get(url);
    if let Some(key) = key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let mut res = req.call().ok()?;
    if res.status().as_u16() >= 400 {
        return None;
    }
    serde_json::from_str(&res.body_mut().read_to_string().ok()?).ok()
}

/// The servers on this machine, asked all at once and quickly.
pub fn probe() -> Vec<Found> {
    probe_at(&PLACES.map(|(k, u)| (k, u.to_string())), None)
}

/// The servers at `places`, asked at once; one address is listed once, by the first kind that
/// answers there.
pub fn probe_at(places: &[(Kind, String)], key: Option<&str>) -> Vec<Found> {
    let found: Vec<Option<Found>> = std::thread::scope(|s| {
        let asked: Vec<_> = places
            .iter()
            .map(|(kind, url)| s.spawn(move || ask_server(*kind, url, key)))
            .collect();
        asked.into_iter().map(|h| h.join().ok().flatten()).collect()
    });
    let mut out: Vec<Found> = vec![];
    for f in found.into_iter().flatten() {
        let host = |u: &str| u.split('/').take(3).collect::<Vec<_>>().join("/");
        if !out.iter().any(|o| host(&o.url) == host(&f.url)) {
            out.push(f);
        }
    }
    out
}

/// A server someone named (one on another machine): what answers there, of any kind. The key
/// saved in `cfg` goes along only when `url` is `cfg`'s own server (#1792).
pub fn probe_url(url: &str, cfg: &crate::config::SearchConfig) -> Option<Found> {
    probe_url_with(url, key_for(url, cfg).as_deref())
}

/// The key `cfg` saves for its server, when `url` is that server: the same scheme, host and
/// port. Any other address, a mistyped one or one on plain http for an https server, gets none.
pub fn key_for(url: &str, cfg: &crate::config::SearchConfig) -> Option<String> {
    let origin = |u: &str| url::Url::parse(u.trim()).ok().map(|u| u.origin()).filter(|o| o.is_tuple());
    let same = origin(url).is_some_and(|o| Some(o) == origin(&cfg.meaning_url));
    same.then(|| crate::meaning::key_of(cfg)).flatten()
}

fn probe_url_with(url: &str, key: Option<&str>) -> Option<Found> {
    let url = url.trim().trim_end_matches('/');
    let base = url.trim_end_matches("/v1").trim_end_matches("/api");
    let places = [
        (Kind::Ollama, base.to_string()),
        (Kind::Lemonade, format!("{base}/api/v1")),
        (Kind::LmStudio, format!("{base}/v1")),
        (Kind::Other, url.to_string()),
    ];
    probe_at(&places, key).into_iter().next()
}

/// The chat-only server `ask_url` names, with what answers there; None when none is set or it
/// does not answer. Its key is `ask_key_env`'s, never the vectors'.
pub fn ask_found(cfg: &crate::config::SearchConfig) -> Option<Found> {
    if cfg.ask_url.is_empty() {
        return None;
    }
    probe_url(&cfg.ask_url, &crate::meaning::chat_view(cfg))
}

/// How long a server that answered is given to list or try its models.
const SLOW_ANSWER: Duration = Duration::from_secs(30);

/// What answers at `url` as a server of `kind`, with its models and what they can do.
fn ask_server(kind: Kind, url: &str, key: Option<&str>) -> Option<Found> {
    let quick = agent(Duration::from_millis(800));
    let slow = agent(SLOW_ANSWER);
    let url = url.trim_end_matches('/');
    let openai = |kind, models| {
        Some(Found {
            kind,
            url: url.to_string(),
            engine: "openai".into(),
            models,
        })
    };
    match kind {
        Kind::Ollama => {
            let tags = get(&quick, &format!("{url}/api/tags"), key)?;
            tags["models"].as_array()?;
            let here = runs_here(&tags);
            // Each model on a thread of its own, with one `/api/show` at most: it has what the
            // list lacks (an older Ollama's capabilities, a chat model's context).
            let models = std::thread::scope(|s| {
                let each: Vec<_> = here
                    .into_iter()
                    .filter_map(|m| {
                        let name = m["name"].as_str()?.to_string();
                        let slow = &slow;
                        Some(s.spawn(move || {
                            let listed = ollama_caps(m);
                            let not_chat = listed
                                .as_ref()
                                .is_some_and(|c| !c.iter().any(|x| x == "completion"));
                            let show = if not_chat {
                                None
                            } else {
                                ollama_show(slow, url, &name).ok()
                            };
                            let can = listed.or_else(|| show.as_ref().and_then(ollama_caps));
                            let model = match can {
                                Some(c) => Model {
                                    embed: c.iter().any(|x| x == "embedding"),
                                    chat: c.iter().any(|x| x == "completion"),
                                    name,
                                    params: None,
                                    context: None,
                                },
                                None => guess(name),
                            };
                            Model {
                                params: billions(
                                    m["details"]["parameter_size"].as_str().unwrap_or(""),
                                ),
                                context: show
                                    .as_ref()
                                    .filter(|_| model.chat)
                                    .and_then(ollama_context),
                                ..model
                            }
                        }))
                    })
                    .collect();
                Some(each.into_iter().filter_map(|h| h.join().ok()).collect())
            })?;
            Some(Found {
                kind,
                url: url.to_string(),
                engine: "ollama".into(),
                models,
            })
        }
        Kind::Lemonade => {
            let v = get(&quick, &format!("{url}/models"), key)?;
            // Only Lemonade's list has `recipe`; another server on the port is not Lemonade.
            let data = v["data"].as_array()?;
            if !data.iter().any(|m| m.get("recipe").is_some()) && !data.is_empty() {
                return None;
            }
            let models = data
                .iter()
                .filter(|m| m["downloaded"].as_bool() != Some(false))
                .filter_map(|m| {
                    let labels: Vec<&str> = m["labels"]
                        .as_array()
                        .map(|l| l.iter().filter_map(|x| x.as_str()).collect())
                        .unwrap_or_default();
                    let embed = labels.contains(&"embeddings");
                    Some(Model {
                        name: m["id"].as_str()?.to_string(),
                        embed,
                        chat: !embed && !labels.contains(&"reranking"),
                        params: None,
                        context: ctx_of(m),
                    })
                });
            openai(kind, models.collect())
        }
        Kind::LmStudio => {
            // LM Studio's own API says what each model is: `llm`, `vlm` or `embeddings`.
            let base = url.trim_end_matches("/v1");
            let v = get(&quick, &format!("{base}/api/v0/models"), key)?;
            let models = v["data"].as_array()?.iter().filter_map(|m| {
                let t = m["type"].as_str().unwrap_or("");
                Some(Model {
                    name: m["id"].as_str()?.to_string(),
                    embed: t == "embeddings",
                    chat: t == "llm" || t == "vlm",
                    params: None,
                    context: ctx_of(m),
                })
            });
            openai(kind, models.collect())
        }
        Kind::LlamaCpp | Kind::Strata | Kind::Basalt | Kind::Jan | Kind::LocalAi | Kind::Other => {
            let v = get(&quick, &format!("{url}/models"), key)?;
            let names: Vec<(String, Option<usize>)> = v["data"]
                .as_array()?
                .iter()
                .filter_map(|m| Some((m["id"].as_str()?.to_string(), ctx_of(m))))
                .collect();
            // llama.cpp's server has `/props`; on 8080 without it, it is LocalAI. Strata and
            // Basalt answer it too, and name themselves in it or in the model list.
            let base = url.trim_end_matches("/v1");
            let kind = if kind == Kind::LlamaCpp {
                match get(&quick, &format!("{base}/props"), key) {
                    None => Kind::LocalAi,
                    Some(props) => named_in(&props, &v).unwrap_or(kind),
                }
            } else {
                kind
            };
            // These do not say what a model can do: a word to each, both ways, at once.
            let models = std::thread::scope(|s| {
                let tried: Vec<_> = names.iter().map(|(n, context)| { let slow = &slow; s.spawn(move || Model { name: n.clone(), embed: tries(slow, url, key, "/embeddings", serde_json::json!({ "model": n, "input": "test" })), chat: tries(slow, url, key, "/chat/completions", serde_json::json!({ "model": n, "messages": [{ "role": "user", "content": "Hi" }], "max_tokens": 1 })), params: None, context: *context }) }).collect();
                tried.into_iter().filter_map(|h| h.join().ok()).collect()
            });
            openai(kind, models)
        }
    }
}

/// Strata or Basalt, when the server names itself in a field made for it: `/props`' `model_alias`
/// or `server_name`, or the `owned_by` of a model in the list. Paths and templates in
/// `/props` are not looked at: a llama.cpp serving `~/strata/x.gguf` is llama.cpp.
fn named_in(props: &serde_json::Value, models: &serde_json::Value) -> Option<Kind> {
    let mut fields = vec![props["model_alias"].as_str(), props["server_name"].as_str()];
    for m in models["data"].as_array().into_iter().flatten() {
        fields.push(m["owned_by"].as_str());
    }
    fields.into_iter().flatten().find_map(|f| {
        let f = f.to_lowercase();
        [("basalt", Kind::Basalt), ("strata", Kind::Strata)]
            .into_iter()
            .find_map(|(w, k)| f.contains(w).then_some(k))
    })
}

/// Whether the server takes `body` at `path` for the model.
fn tries(
    agent: &ureq::Agent,
    url: &str,
    key: Option<&str>,
    path: &str,
    body: serde_json::Value,
) -> bool {
    let mut req = agent
        .post(&format!("{url}{path}"))
        .header("Content-Type", "application/json");
    if let Some(key) = key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    req.send(body.to_string())
        .is_ok_and(|r| r.status().as_u16() < 400)
}

/// What a model can do by its name, when the server does not say.
fn guess(name: String) -> Model {
    let n = name.to_lowercase();
    let embed = ["embed", "bge", "e5", "minilm", "gte", "arctic-embed"]
        .iter()
        .any(|w| n.contains(w));
    Model {
        embed,
        chat: !embed,
        name,
        params: None,
        context: None,
    }
}

/// Billions of weights in "8.2B", "567M" (Ollama's `parameter_size`) or a name's "14b".
fn billions(s: &str) -> Option<f64> {
    let s = s.trim().to_lowercase();
    let (n, scale) = s
        .strip_suffix('b')
        .map(|n| (n, 1.0))
        .or_else(|| s.strip_suffix('m').map(|n| (n, 1e-3)))?;
    n.parse::<f64>()
        .ok()
        .filter(|n| *n > 0.0)
        .map(|n| n * scale)
}

/// A chat model's size from its name: its billions of weights, and of those each word goes
/// through when it is a mixture of experts ("qwen3:30b-a3b", "Qwen3-30B-A3B-MLX-4bit").
fn size(name: &str) -> (Option<f64>, Option<f64>) {
    let n = name.to_lowercase();
    let words: Vec<&str> = n
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .collect();
    let total = words
        .iter()
        .find(|w| w.ends_with('b') && w.starts_with(|c: char| c.is_ascii_digit()))
        .and_then(|w| billions(w));
    let active = words.iter().find_map(|w| {
        w.strip_prefix('a')
            .filter(|w| w.starts_with(|c: char| c.is_ascii_digit()))
            .and_then(billions)
    });
    (total, active)
}

// ---------------------------------------------------------------- the machine

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
}

/// What the machine has to run models on.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Machine {
    /// The graphics card (or Apple's GPU), its name, and its memory in GB when known: its own,
    /// or with `shared` what it may take from the system's memory.
    pub gpu: Option<(Vendor, String, Option<u64>)>,
    /// The GPU has (next to) no memory of its own and borrows the system's: the Radeon in a
    /// Ryzen, NVIDIA's Jetson and GB10, Apple silicon, the graphics in an Intel processor.
    pub shared: bool,
    /// An AMD Ryzen AI NPU.
    pub npu: bool,
    /// Memory in GB.
    pub ram: u64,
}

impl Machine {
    /// Whether the advice runs the chat and vector models on the GPU: any GPU found, the
    /// graphics in an Intel processor only when they are of the Arc or Xe class with room for
    /// the models (`igpu_chat`): Ollama's Vulkan beat the built-in models on the processor on
    /// a Core Ultra, once told to use them. Older ones (HD, UHD) keep the built-in models.
    pub fn gpu_for_models(&self) -> bool {
        self.gpu.is_some() && (!self.igpu() || self.igpu_chat())
    }

    /// Whether larger models (the code models, the fit of a downloaded file) count on the GPU:
    /// every one but the graphics in an Intel processor, whose speed was measured only for the
    /// chat model of `igpu_chat`.
    pub fn gpu_for_big_models(&self) -> bool {
        self.gpu_for_models() && !self.igpu()
    }

    /// Whether the GPU is the graphics in an Intel processor, which share the system's memory.
    pub fn igpu(&self) -> bool {
        self.shared && matches!(self.gpu, Some((Vendor::Intel, ..)))
    }

    /// Whether the graphics in an Intel processor are of the Arc or Xe class (named so: by the
    /// PCI device id on Linux and FreeBSD, `intel_igpu_name`, by DXGI's name on Windows) and have
    /// the room `ENOUGH_VRAM_GB` asks, where it is known.
    fn igpu_chat(&self) -> bool {
        matches!(&self.gpu, Some((Vendor::Intel, name, gb))
            if self.shared
                && (name.contains("Arc") || name.contains("Xe"))
                && gb.is_none_or(|g| g >= ENOUGH_VRAM_GB))
    }
}

/// The largest chat model advised on the graphics in an Intel processor, in GB of memory for it:
/// qwen3:8b wrote 10 tokens a second and read 340 there on a Core Ultra (Arc graphics, Mesa
/// Vulkan, Ollama 0.40 with `OLLAMA_IGPU_ENABLE=1`), against 4 and 6 for the built-in 4B model on
/// the same processor; a larger one is not measured.
const IGPU_CHAT_GB: u64 = 15;

/// The machine as it is; `found` lets Lemonade, which knows AMD's hardware best, say more.
pub fn machine(found: &[Found]) -> Machine {
    let mut m = Machine {
        ram: ram_gb(),
        ..Machine::default()
    };
    if let Ok(out) = crate::tools::command("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
        && let Some((gpu, shared)) = nvidia_in_smi(&String::from_utf8_lossy(&out.stdout), m.ram)
    {
        (m.gpu, m.shared) = (Some(gpu), shared);
    }
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        let brand = crate::tools::command("sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        m.gpu = Some((Vendor::Apple, apple_gpu(&brand), (m.ram > 0).then(|| shared_gb(m.ram))));
        m.shared = true;
    }
    #[cfg(target_os = "linux")]
    if m.gpu.is_none() {
        let devices = drm_devices();
        if let Some((gpu, shared)) =
            amd_on_linux(&devices).or_else(|| intel_on_linux(&devices, m.ram))
        {
            (m.gpu, m.shared) = (Some(gpu), shared);
        }
        m.npu = std::path::Path::new("/dev/accel/accel0").exists();
    }
    #[cfg(target_os = "freebsd")]
    if m.gpu.is_none()
        && let Ok(out) = crate::tools::command("pciconf").arg("-l").output()
        && let Some((gpu, shared)) = card_in_pciconf(&String::from_utf8_lossy(&out.stdout), m.ram)
    {
        (m.gpu, m.shared) = (Some(gpu), shared);
    }
    // Lemonade's own report of AMD's GPU and NPU, on any system.
    if let Some(l) = found.iter().find(|f| f.kind == Kind::Lemonade)
        && let Some(d) = get(
            &agent(Duration::from_secs(3)),
            &format!("{}/system-info", l.url),
            None,
        )
        .map(|v| v["devices"].clone())
    {
        m.npu |= d["amd_npu"]["available"].as_bool() == Some(true);
        if m.gpu.is_none()
            && let Some(g) = d["amd_gpu"]
                .as_array()
                .and_then(|g| g.iter().find(|g| g["available"].as_bool() == Some(true)))
        {
            (m.gpu, m.shared) = amd_in_lemonade(g);
        }
    }
    // DXGI's list of adapters on Windows, for AMD and Intel without Lemonade.
    #[cfg(windows)]
    if m.gpu.is_none()
        && let Some((gpu, shared)) = gpu_in_dxgi(&dxgi_adapters())
    {
        (m.gpu, m.shared) = (Some(gpu), shared);
    }
    m
}

/// The name shown for a Mac's GPU, from the processor's (`machdep.cpu.brand_string`, such as
/// `Apple M3 Pro`).
fn apple_gpu(brand: &str) -> String {
    match brand.trim() {
        b if b.starts_with("Apple ") => format!("{b} GPU"),
        _ => "Apple silicon".into(),
    }
}

/// The name shown for an Intel graphics card of its own.
const INTEL_CARD: &str = "Intel Arc";

/// The name shown for the graphics in an Intel processor where the system gives none.
const INTEL_IGPU: &str = "Intel Graphics";

/// The name shown for the graphics in an Intel processor of the Xe class or newer (`xe_class`).
const INTEL_XE: &str = "Intel Xe Graphics";

/// The graphics of the processors from Rocket Lake and Tiger Lake on (Xe-LP: Iris Xe, Alder and
/// Raptor Lake's UHD 7xx; Xe-LPG: Meteor Lake's and Arrow Lake's Arc; Xe2: Lunar Lake; Xe3:
/// Panther Lake), by the high byte of the PCI device id: 0x9a, 0x4c, 0x46, 0xa7, 0x7d, 0x64, 0xb0.
/// Older generations (Haswell to Ice Lake) have a poor Vulkan driver and keep the built-in models.
fn xe_class(device: &str) -> bool {
    let id = device.trim().trim_start_matches("0x");
    id.len() == 4
        && id.get(..2).is_some_and(|h| {
            ["9a", "4c", "46", "a7", "7d", "64", "b0"].iter().any(|x| x.eq_ignore_ascii_case(h))
        })
}

/// The name for the graphics in an Intel processor of PCI device `device` (as the kernel or
/// `pciconf` writes it, `0x7d55`), if known.
fn intel_igpu_name(device: Option<&str>) -> &'static str {
    if device.is_some_and(xe_class) {
        INTEL_XE
    } else {
        INTEL_IGPU
    }
}

/// The graphics in an Intel processor: they borrow the system's memory, `shared_gb` of it (Mesa's
/// Vulkan driver offers three quarters, so two thirds stays on the safe side).
fn intel_igpu(name: &str, ram: u64) -> ((Vendor, String, Option<u64>), bool) {
    (
        (Vendor::Intel, name.into(), (ram > 0).then(|| shared_gb(ram))),
        true,
    )
}

/// What a GPU that borrows the system's memory may use of `ram` GB, where the system does not
/// say: two thirds, as for a Mac's.
fn shared_gb(ram: u64) -> u64 {
    ram * 2 / 3
}

/// The NVIDIA GPUs in `nvidia-smi`'s `name, memory.total` lines (MiB), and whether they share
/// the system's memory: Jetson and GB10 have none of their own and say `[N/A]` or
/// `[Not Supported]` there (one GPU, the first line). Ollama spreads a model over several cards,
/// so their memory is added up, and the name carries the count (`GeForce RTX 3060 ×2`) when they
/// are the same model.
fn nvidia_in_smi(text: &str, ram: u64) -> Option<((Vendor, String, Option<u64>), bool)> {
    let gpus: Vec<(&str, &str)> = text
        .lines()
        .filter_map(|l| l.split_once(','))
        .map(|(n, m)| (n.trim(), m.trim()))
        .collect();
    let &(name, first) = gpus.first()?;
    if first.contains("N/A") || first.contains("Not Supported") {
        let gb = (ram > 0).then(|| shared_gb(ram));
        return Some(((Vendor::Nvidia, name.into(), gb), true));
    }
    // A card that reports no number (fallen off the bus) adds nothing.
    let sizes: Vec<u64> = gpus.iter().filter_map(|(_, m)| m.parse().ok()).collect();
    let mb = (!sizes.is_empty()).then(|| sizes.iter().sum::<u64>());
    let same = gpus.iter().all(|(n, _)| *n == name);
    let name = if gpus.len() > 1 && same { format!("{name} ×{}", gpus.len()) } else { name.into() };
    Some(((Vendor::Nvidia, name, mb.map(|mb| mb.div_ceil(1024))), false))
}

/// An AMD GPU in Lemonade's `/system-info`: an integrated one (`"integrated": true`) may use
/// the larger of its carve-out (`vram_gb`) and what it borrows (`virtual_mem_gb`), as Lemonade
/// itself counts it.
fn amd_in_lemonade(g: &serde_json::Value) -> (Option<(Vendor, String, Option<u64>)>, bool) {
    let shared = g["integrated"].as_bool() == Some(true);
    let vram = g["vram_gb"].as_f64();
    let gb = match g["virtual_mem_gb"].as_f64() {
        Some(v) if shared => Some(vram.unwrap_or(0.0).max(v)),
        _ => vram,
    };
    let name = g["name"].as_str().unwrap_or("AMD Radeon").to_string();
    (
        Some((Vendor::Amd, name, gb.map(|v| v.round() as u64))),
        shared,
    )
}

/// The graphics devices the kernel knows, each with its PCI vendor (`0x1002`, `0x8086`, …).
#[cfg(target_os = "linux")]
fn drm_devices() -> Vec<(std::path::PathBuf, String)> {
    let Ok(dir) = std::fs::read_dir("/sys/class/drm") else {
        return vec![];
    };
    dir.flatten()
        .map(|e| e.path().join("device"))
        .filter_map(|d| {
            let v = std::fs::read_to_string(d.join("vendor")).ok()?;
            Some((d, v.trim().to_string()))
        })
        .collect()
}

/// An AMD graphics card, else the Radeon in a Ryzen, from the kernel's view of them, and
/// whether it shares the system's memory (`amd_device_on_linux`). A desktop Ryzen's small
/// Radeon beside a card is passed over for the card, which is where models run.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn amd_on_linux(
    devices: &[(std::path::PathBuf, String)],
) -> Option<((Vendor, String, Option<u64>), bool)> {
    let amd: Vec<_> = devices
        .iter()
        .filter(|(_, v)| v == "0x1002")
        .map(|(d, _)| amd_device_on_linux(d))
        .collect();
    let card = amd.iter().position(|(_, shared)| !shared);
    amd.into_iter().nth(card.unwrap_or(0))
}

/// The PCI device ids of the Radeons in a Ryzen, which borrow the system's memory: Strix Halo
/// (Ryzen AI Max, 0x1586; its BIOS may carve out 16-96 GB), Strix Point (0x150e), Krackan
/// Point (0x1114, 0x1902), Phoenix and Hawk Point (0x15bf, 0x15c8, 0x1900, 0x1901), Rembrandt
/// (0x1681), Van Gogh (0x163f, 0x1435), Mendocino (0x1506), Raphael and Granite Ridge (0x164e,
/// 0x13c0), Cezanne (0x1638), Barcelo (0x15e7), Lucienne (0x164c), Renoir (0x1636), Picasso
/// (0x15d8) and Raven Ridge (0x15dd). A card never has one of them. Where the kernel names a
/// device, one not in this list is a card (a missed Ryzen then counts only its carve-out, which
/// errs towards a smaller model, not one that does not fit).
const RYZEN_RADEON: [&str; 20] = [
    "0x1586", "0x150e", "0x1114", "0x1902", "0x15bf", "0x15c8", "0x1900", "0x1901", "0x1681",
    "0x163f", "0x1435", "0x1506", "0x164e", "0x13c0", "0x1638", "0x15e7", "0x164c", "0x1636",
    "0x15d8", "0x15dd",
];

/// One AMD GPU from the kernel's view of it, and whether it shares the system's memory. A
/// Ryzen's Radeon has only a carve-out as VRAM (of any size the BIOS sets) and borrows the
/// rest through GTT, which is what it may use. A card's GTT is system memory too, far slower
/// than its VRAM, so a card counts its VRAM alone. A card is told from an APU by files amdgpu
/// makes for a card only: `board_info` (Linux 6.7 and later) and `pcie_bw` (older kernels too;
/// its PCIe counters do not work on an APU, so amdgpu hides it there). Without power
/// management (`amdgpu.dpm=0`, some virtual machines) a card has neither, so VRAM above 8 GB
/// also marks a card. A device in `RYZEN_RADEON` is a Radeon in a Ryzen whatever its files and
/// VRAM say (a Ryzen AI Max allows 16-96 GB carved out): it counts its carve-out or its GTT,
/// whichever is larger (a large carve-out leaves less memory for GTT). Any other named device
/// is a card.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn amd_device_on_linux(dev: &std::path::Path) -> ((Vendor, String, Option<u64>), bool) {
    let read = |f: &str| std::fs::read_to_string(dev.join(f)).ok();
    let bytes = |f: &str| read(f).and_then(|b| b.trim().parse::<u64>().ok());
    let (vram, gtt) = (bytes("mem_info_vram_total"), bytes("mem_info_gtt_total"));
    let apu = read("device").is_some_and(|d| RYZEN_RADEON.contains(&d.trim()));
    // Where the kernel names the device, the list tells (no file tells a card on a kernel before
    // 6.7 without `pcie_bw`, or a Ryzen with more than 8 GB carved out); else the files do.
    let card = !apu
        && (read("device").is_some()
            || dev.join("board_info").exists()
            || dev.join("pcie_bw").exists()
            || (vram.is_some_and(|v| v > 8 << 30)));
    let shared = apu || (!card && gtt > vram);
    let gb = if shared { gtt.max(vram) } else { vram }.map(|b| b.div_ceil(1 << 30));
    let name = std::fs::read_to_string(dev.join("product_name"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "AMD Radeon".into());
    ((Vendor::Amd, name, gb), shared)
}

/// An Intel graphics card of its own, else the graphics in the processor (at 00:02.0, driven by
/// i915 or xe, which share the system's memory: `intel_igpu`), from the kernel's view of them.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn intel_on_linux(
    devices: &[(std::path::PathBuf, String)],
    ram: u64,
) -> Option<((Vendor, String, Option<u64>), bool)> {
    let igpu: Vec<bool> = devices
        .iter()
        .filter(|(_, v)| v == "0x8086")
        .filter_map(|(d, _)| std::fs::canonicalize(d).ok())
        .map(|p| p.to_string_lossy().ends_with(":00:02.0"))
        .collect();
    if igpu.contains(&false) {
        return Some(((Vendor::Intel, INTEL_CARD.into(), None), false));
    }
    let device = devices
        .iter()
        .find(|(d, _)| std::fs::canonicalize(d).is_ok_and(|p| p.to_string_lossy().ends_with(":00:02.0")))
        .and_then(|(d, _)| std::fs::read_to_string(d.join("device")).ok());
    igpu.contains(&true).then(|| intel_igpu(intel_igpu_name(device.as_deref()), ram))
}

/// An AMD graphics card, else the Radeon in a Ryzen (`RYZEN_RADEON`: it borrows the system's
/// memory, `shared_gb` of it), else an Intel card of its own, else the graphics in an Intel
/// processor (at pci0:0:2:0: `intel_igpu`), in what FreeBSD's `pciconf -l` lists, and whether
/// it shares the system's memory. A card's memory is not listed there, so it has no size.
#[cfg_attr(not(target_os = "freebsd"), allow(dead_code))]
fn card_in_pciconf(list: &str, ram: u64) -> Option<((Vendor, String, Option<u64>), bool)> {
    let display = |l: &&str| l.contains("class=0x03");
    let lines: Vec<&str> = list.lines().filter(display).collect();
    let amd: Vec<&&str> = lines.iter().filter(|l| l.contains("vendor=0x1002")).collect();
    let apu = |l: &&&str| RYZEN_RADEON.iter().any(|d| l.contains(&format!("device={d} ")));
    if amd.iter().any(|l| !apu(l)) {
        return Some(((Vendor::Amd, "AMD Radeon".into(), None), false));
    }
    let intel_card = lines.iter().any(|l| l.contains("vendor=0x8086") && !l.contains("@pci0:0:2:0:"));
    if !amd.is_empty() && !intel_card {
        return Some(((Vendor::Amd, "AMD Radeon".into(), (ram > 0).then(|| shared_gb(ram))), true));
    }
    let intel: Vec<&&str> = lines.iter().filter(|l| l.contains("vendor=0x8086")).collect();
    if intel_card {
        return Some(((Vendor::Intel, INTEL_CARD.into(), None), false));
    }
    let device = intel.first().and_then(|l| {
        l.split_whitespace().find_map(|w| w.strip_prefix("device=")).map(String::from)
    });
    (!intel.is_empty()).then(|| intel_igpu(intel_igpu_name(device.as_deref()), ram))
}

/// One graphics adapter as Windows' DXGI describes it: PCI vendor and device id, name, its own
/// memory and the system's memory it may share, in bytes.
#[cfg_attr(not(windows), allow(dead_code))]
struct Adapter {
    vendor: u32,
    device: u32,
    name: String,
    own: u64,
    shared: u64,
    /// D3D12's `UMA` flag: the adapter has no memory of its own and uses the system's. `None`
    /// where D3D12 does not run on it.
    uma: Option<bool>,
}

/// The adapters DXGI lists, without software ones (Microsoft's Basic Render Driver).
#[cfg(windows)]
fn dxgi_adapters() -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };
    // SAFETY: plain COM calls; every result is checked and the interfaces release themselves.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return vec![];
    };
    let mut out = vec![];
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
            break;
        };
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let len = d.Description.iter().position(|&c| c == 0).unwrap_or(128);
        out.push(Adapter {
            // Only where the answer can change the result (a card of a processor's make with little
            // memory of its own); asking NVIDIA's would wake a sleeping card.
            uma: (matches!(d.VendorId, 0x1002 | 0x8086) && (d.DedicatedVideoMemory as u64) <= 2 << 30)
                .then(|| adapter_is_uma(&adapter))
                .flatten(),
            vendor: d.VendorId,
            device: d.DeviceId,
            name: String::from_utf16_lossy(&d.Description[..len]).trim().to_string(),
            own: d.DedicatedVideoMemory as u64,
            shared: d.SharedSystemMemory as u64,
        });
    }
    out
}

/// Whether D3D12 calls the adapter one with unified memory (`D3D12_FEATURE_DATA_ARCHITECTURE`).
#[cfg(windows)]
fn adapter_is_uma(adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter1) -> Option<bool> {
    use windows::Win32::Graphics::{Direct3D::D3D_FEATURE_LEVEL_11_0, Direct3D12::*};
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: plain COM calls; the result and the out value are checked, and the struct is the
    // one the feature asks for, with its size.
    unsafe {
        D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, &mut device).ok()?;
        let mut arch = D3D12_FEATURE_DATA_ARCHITECTURE::default();
        device
            .as_ref()?
            .CheckFeatureSupport(
                D3D12_FEATURE_ARCHITECTURE,
                (&raw mut arch).cast(),
                size_of::<D3D12_FEATURE_DATA_ARCHITECTURE>() as u32,
            )
            .ok()?;
        Some(arch.UMA.as_bool())
    }
}

/// An AMD or Intel graphics card, else the GPU in the processor, of what DXGI lists (NVIDIA's is
/// `nvidia-smi`'s), and whether it shares the system's memory: the Radeons of `RYZEN_RADEON`,
/// and any D3D12 calls a unified-memory adapter (where D3D12 does not run on it: any with 2 GB
/// of its own or less, the carve-out a processor's graphics get by default).
/// A shared one counts what Windows lets it borrow (`SharedSystemMemory`, half the memory) or
/// its carve-out, whichever is larger.
#[cfg_attr(not(windows), allow(dead_code))]
fn gpu_in_dxgi(adapters: &[Adapter]) -> Option<((Vendor, String, Option<u64>), bool)> {
    let gpus: Vec<_> = adapters
        .iter()
        .filter_map(|a| {
            let vendor = match a.vendor {
                0x1002 => Vendor::Amd,
                0x8086 => Vendor::Intel,
                _ => return None,
            };
            let carve_out = vendor == Vendor::Amd
                && RYZEN_RADEON.contains(&format!("{:#06x}", a.device).as_str());
            let shared = carve_out || a.uma.unwrap_or(a.own <= 2 << 30);
            let bytes = if shared { a.own.max(a.shared) } else { a.own };
            // Whole GB, rounded down: what Windows lets it borrow is not quite half the memory.
            let gb = (bytes >= 1 << 30).then(|| bytes >> 30);
            Some(((vendor, a.name.clone(), gb), shared))
        })
        .collect();
    let card = gpus.iter().position(|(_, shared)| !shared);
    gpus.into_iter().nth(card.unwrap_or(0))
}

pub fn ram_gb() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        info.lines()
            .find_map(|l| l.strip_prefix("MemTotal:"))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .map_or(0, |kb| kb.div_ceil(1 << 20))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut s: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        s.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut s) } != 0 {
            s.ullTotalPhys.div_ceil(1 << 30)
        } else {
            0
        }
    }
    // The other Unix systems (the BSDs, macOS, illumos): pages times their size.
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // SAFETY: sysconf only reads.
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        if pages > 0 && size > 0 {
            (pages as u64 * size as u64).div_ceil(1 << 30)
        } else {
            0
        }
    }
}

// ---------------------------------------------------------------- advice

/// What suits the machine: a server, the model for the vectors (empty: the built-in one), the
/// chat model for Ask, and why, in one line.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Advice {
    pub server: Option<Kind>,
    pub embed: String,
    pub chat: String,
    pub why: String,
    /// A graphics card the built-in models cannot use, and no model server: what a local
    /// Ollama would do, and how to get it (`faster_with_ollama`).
    pub faster: Option<Faster>,
}

/// What a local Ollama would do on the graphics card (`text`), how to get it (`how`: the
/// install or download line, with the space before it, so `text` + `how` is the whole hint in
/// every language), and the bare command to copy, where there is one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Faster {
    pub text: String,
    pub how: String,
    pub copy: Option<String>,
}

/// The chat model whose size fits `gb` of memory for the model.
fn chat_for(gb: u64) -> &'static str {
    match gb {
        0..=7 => "qwen3:4b",
        8..=15 => "qwen3:8b",
        _ => "qwen3:14b",
    }
}

/// What suits `m`, with the servers `found` on it. A Mac with no server is told the built-in
/// model, which runs on its GPU: nothing to install, nothing leaves the machine.
pub fn advise(m: &Machine, found: &[Found]) -> Advice {
    Advice {
        faster: faster_with_ollama(m, found, std::env::consts::OS),
        ..advise_server(m, found)
    }
}

/// The least a card's own memory should hold for the models: bge-m3 and qwen3:4b.
const ENOUGH_VRAM_GB: u64 = 4;

/// When the built-in models run on the processor while the machine has a graphics card with
/// room for the models (or its memory is not known) and no model server answers: that a local
/// Ollama would run them on the card, and how to install it on `os` (FreeBSD, Linux, Windows),
/// with the command to copy where there is one. Nothing on macOS, where the built-in models
/// use Metal (and Ollama on an Intel Mac uses the processor), nor where Ollama is not known.
/// Only said, never installed.
pub fn faster_with_ollama(m: &Machine, found: &[Found], os: &str) -> Option<Faster> {
    let (vendor, name, vram) = m.gpu.as_ref()?;
    // A Ryzen's Radeon is Lemonade's (`advise_server`), as it was while it read 1 GB; on
    // FreeBSD, which has no Lemonade, it is Ollama's on Vulkan like any card.
    if !found.is_empty()
        || !m.gpu_for_models()
        || *vendor == Vendor::Apple
        || (*vendor == Vendor::Amd && m.shared && os != "freebsd")
        || vram.is_some_and(|v| v < ENOUGH_VRAM_GB)
    {
        return None;
    }
    let backend = match (os, vendor) {
        ("freebsd", _) | (_, Vendor::Intel) => "Vulkan",
        (_, Vendor::Nvidia) => "CUDA",
        _ => "ROCm / Vulkan",
    };
    let cmd = match os {
        "freebsd" => Some("pkg install ollama"),
        "linux" => Some("curl -fsSL https://ollama.com/install.sh | sh"),
        "windows" => None,
        _ => return None,
    };
    let how = match cmd {
        Some(cmd) => crate::t!("setup.ollama_install", "cmd" => cmd),
        None => crate::t!("setup.ollama_download", "url" => "https://ollama.com/download/windows"),
    };
    // Ollama leaves the graphics in a processor unused unless told to use them.
    let how = if m.igpu() {
        format!("{how} {}", crate::t!("setup.igpu_enable"))
    } else {
        how
    };
    // Every language ends `setup.faster_ollama` with `{how}`: without it, the text ends on its
    // own full stop, and the rest of the whole hint is the how.
    let full = crate::t!("setup.faster_ollama", "gpu" => name, "backend" => backend, "how" => how.as_str());
    let text = crate::t!("setup.faster_ollama", "gpu" => name, "backend" => backend, "how" => "");
    let text = text.trim_end();
    Some(Faster {
        how: full
            .strip_prefix(text)
            .map_or_else(|| format!(" {how}"), String::from),
        text: text.to_string(),
        copy: cmd.map(String::from),
    })
}

/// Ollama with bge-m3 and the chat model that fits `vram`, and why (`why`, given that model).
fn ollama_on_card(vram: Option<u64>, why: impl FnOnce(&str) -> String) -> Advice {
    let chat = chat_for(vram.unwrap_or(0));
    Advice {
        server: Some(Kind::Ollama),
        embed: "bge-m3".into(),
        chat: chat.into(),
        why: why(chat),
        ..Default::default()
    }
}

/// Ollama on the card `name` through Vulkan.
fn vulkan(name: &str, vram: Option<u64>) -> Advice {
    ollama_on_card(
        vram,
        |chat| crate::t!("setup.why_vulkan", "gpu" => name, "chat" => chat),
    )
}

fn advise_server(m: &Machine, found: &[Found]) -> Advice {
    let ram = m.ram.to_string();
    match &m.gpu {
        Some((Vendor::Apple, _, _)) if found.is_empty() => Advice {
            server: None,
            embed: String::new(),
            chat: chat_for(m.ram / 2).into(),
            why: crate::t!("setup.why_apple_builtin", "ram" => ram),
            ..Default::default()
        },
        // Ollama's Vulkan: Intel's cards, and every card on FreeBSD, whose port has no CUDA or ROCm.
        Some((Vendor::Nvidia | Vendor::Amd, name, vram)) if cfg!(target_os = "freebsd") => {
            vulkan(name, *vram)
        }
        // The graphics in an Intel processor of the Arc or Xe class with room: Ollama's Vulkan,
        // with a chat model of no more than `IGPU_CHAT_GB`, and told to use them
        // (`setup.why_igpu`).
        Some((Vendor::Intel, name, vram)) if m.igpu() && m.gpu_for_models() => ollama_on_card(
            vram.map(|v| v.min(IGPU_CHAT_GB)),
            |chat| crate::t!("setup.why_igpu", "gpu" => name, "chat" => chat),
        ),
        // Older ones, or too little memory for them: the processor's own speed, so no server.
        Some((Vendor::Intel, name, _)) if m.shared => Advice {
            server: None,
            embed: String::new(),
            chat: "qwen3:4b".into(),
            why: crate::t!("setup.why_igpu_slow", "gpu" => name, "ram" => ram),
            ..Default::default()
        },
        Some((Vendor::Intel, name, vram)) => vulkan(name, *vram),
        Some((Vendor::Nvidia, name, vram)) => {
            let gb = vram.map(|v| v.to_string()).unwrap_or_else(|| "?".into());
            ollama_on_card(
                *vram,
                |chat| crate::t!("setup.why_nvidia", "gpu" => name, "vram" => gb, "chat" => chat),
            )
        }
        Some((Vendor::Amd, name, _)) => {
            // An APU shares the system's memory; Lemonade gives models up to about half of it.
            let chat = if m.ram >= 32 || m.npu {
                "Qwen3-8B-GGUF"
            } else {
                "Qwen3-4B-GGUF"
            };
            let what = if m.npu {
                format!("{name} + NPU")
            } else {
                name.clone()
            };
            Advice {
                server: Some(Kind::Lemonade),
                embed: "nomic-embed-text-v1-GGUF".into(),
                chat: chat.into(),
                why: crate::t!("setup.why_amd", "gpu" => what, "chat" => chat),
                ..Default::default()
            }
        }
        Some((Vendor::Apple, _, _)) => {
            let chat = chat_for(m.ram / 2);
            Advice {
                server: Some(Kind::Ollama),
                embed: "bge-m3".into(),
                chat: chat.into(),
                why: crate::t!("setup.why_apple", "ram" => ram, "chat" => chat),
                ..Default::default()
            }
        }
        None => Advice {
            server: None,
            embed: String::new(),
            chat: "qwen3:4b".into(),
            why: crate::t!("setup.why_cpu", "ram" => ram),
            ..Default::default()
        },
    }
}

/// Where the built-in model runs, in words: where it runs now (`now`, while it makes the
/// vectors), else where it will: a Mac's GPU when it can, the CPU elsewhere.
pub fn builtin_runs(
    cfg: &crate::config::SearchConfig,
    now: Option<&crate::meaning::Runs>,
) -> String {
    match now {
        Some(runs) => runs.text(),
        None if cfg!(target_os = "macos") && cfg.meaning_device != "cpu" => {
            crate::t!("meaning.on_metal_if")
        }
        None => crate::t!("meaning.on_cpu"),
    }
}

/// The server of `found` to recommend: the one that suits the machine, else the one with the
/// most models that can do both jobs.
pub fn best<'a>(found: &'a [Found], advice: &Advice) -> Option<&'a Found> {
    let both = |f: &Found| {
        f.models.iter().filter(|m| m.embed).count().min(1)
            + f.models.iter().filter(|m| m.chat).count().min(1)
    };
    found
        .iter()
        .find(|f| Some(f.kind) == advice.server)
        .or_else(|| found.iter().max_by_key(|f| both(f)))
}

// ---------------------------------------------------------------- the speed check

/// Whether the server runs its models on the processor while the machine has a graphics card
/// or an NPU, and how to change that; None when all is well or it cannot be told. `model` is
/// the chat model, loaded by the test question.
pub fn speed_problem(f: &Found, m: &Machine, model: &str) -> Option<String> {
    let gpu = match &m.gpu {
        Some((_, name, _)) if m.gpu_for_models() => name.clone(),
        _ if m.npu => "NPU".into(),
        _ => return None,
    };
    let quick = agent(Duration::from_secs(3));
    match f.kind {
        Kind::Ollama => {
            let ps = get(&quick, &format!("{}/api/ps", f.url), None)?;
            let on_cpu = ps["models"]
                .as_array()?
                .iter()
                .find(|x| x["size_vram"].as_u64() == Some(0))?;
            let model = on_cpu["name"].as_str().unwrap_or(model);
            let package = match m.gpu {
                Some((Vendor::Nvidia, ..)) => "ollama-cuda",
                Some((Vendor::Intel, ..)) => "ollama-vulkan",
                _ => "ollama-rocm",
            };
            let text =
                if cfg!(target_os = "linux") && std::path::Path::new("/etc/arch-release").exists() {
                    crate::t!("setup.cpu_ollama_arch", "model" => model, "gpu" => gpu, "package" => package)
                } else {
                    crate::t!("setup.cpu_ollama", "model" => model, "gpu" => gpu, "url" => "https://docs.ollama.com/gpu")
                };
            Some(if m.igpu() {
                format!("{text} {}", crate::t!("setup.igpu_enable"))
            } else {
                text
            })
        }
        Kind::Lemonade => {
            let health = get(&quick, &format!("{}/health", f.url), None)?;
            let loaded = health["all_models_loaded"].as_array()?;
            let on_cpu = loaded.iter().find(|x| {
                x["device"]
                    .as_str()
                    .is_some_and(|d| d.eq_ignore_ascii_case("cpu"))
            })?;
            Some(
                crate::t!("setup.cpu_lemonade", "model" => on_cpu["model_name"].as_str().unwrap_or(model), "gpu" => gpu),
            )
        }
        Kind::LmStudio => Some(crate::t!("setup.cpu_lmstudio", "gpu" => gpu)),
        _ => None,
    }
}

// ---------------------------------------------------------------- the better choice

/// Whether `f` runs its models on a graphics card or an NPU: `Some(true)` when a model it has
/// loaded is there, `Some(false)` when one is on the processor or the machine has neither,
/// None when it has nothing loaded to tell by.
pub fn on_gpu(f: &Found, m: &Machine) -> Option<bool> {
    if m.gpu.is_none() && !m.npu {
        return Some(false);
    }
    let quick = agent(Duration::from_secs(2));
    let (loaded, on): (serde_json::Value, fn(&serde_json::Value) -> bool) = match f.kind {
        Kind::Ollama => (
            get(&quick, &format!("{}/api/ps", f.url), None)?["models"].clone(),
            |x: &serde_json::Value| x["size_vram"].as_u64().is_some_and(|v| v > 0),
        ),
        Kind::Lemonade => (
            get(&quick, &format!("{}/health", f.url), None)?["all_models_loaded"].clone(),
            |x: &serde_json::Value| {
                x["device"]
                    .as_str()
                    .is_some_and(|d| !d.eq_ignore_ascii_case("cpu"))
            },
        ),
        _ => return None,
    };
    let loaded = loaded.as_array()?;
    (!loaded.is_empty()).then(|| loaded.iter().any(on))
}

/// The servers on this machine, the machine, and where each server runs its models (`on_gpu`).
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub found: Vec<Found>,
    pub machine: Machine,
    pub gpu: Vec<Option<bool>>,
}

impl Look {
    /// The servers whose models run on a graphics card, or can (a graphics card and nothing
    /// loaded to tell by), with whether that is known; the known ones first.
    pub fn gpu_servers(&self) -> Vec<(&Found, bool)> {
        // A server on older graphics in an Intel processor is not counted (`gpu_for_models`).
        let card = self.machine.gpu_for_models() || self.machine.npu;
        let mut v: Vec<(&Found, bool)> = self
            .found
            .iter()
            .zip(&self.gpu)
            .filter(|(_, g)| card && **g != Some(false))
            .map(|(f, g)| (f, *g == Some(true)))
            .collect();
        v.sort_by_key(|(_, sure)| !sure);
        v
    }

    /// The graphics card's name, or the NPU.
    fn card(&self) -> String {
        self.machine
            .gpu
            .as_ref()
            .filter(|_| self.machine.gpu_for_models() || !self.machine.npu)
            .map_or_else(|| "NPU".into(), |(_, name, _)| name.clone())
    }
}

/// How long a look is kept: servers come and go, but asking takes a second or more.
const FRESH: Duration = Duration::from_secs(120);

/// What answers on this machine and where it runs its models, asked at most every `FRESH`.
/// `wait` false never waits: it asks in the background and gives what was kept, None the
/// first time. Nothing is asked but the servers on this machine.
pub fn look(wait: bool) -> Option<std::sync::Arc<Look>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    static KEPT: Mutex<Option<(Instant, Arc<Look>)>> = Mutex::new(None);
    static ASKING: AtomicBool = AtomicBool::new(false);
    let fresh = || {
        let mut found = probe();
        // The chat-only server of `ask_url` is looked at too, wherever it is.
        if let Some(f) = ask_found(&crate::config::Config::load_search())
            && !found.iter().any(|o| same_server(&o.url, &f.url))
        {
            found.push(f);
        }
        let machine = machine(&found);
        let gpu = found.iter().map(|f| on_gpu(f, &machine)).collect();
        // The processor's speed for the built-in models, measured once.
        let _ = crate::chat::estimate(&crate::chat::MODELS[0], true, true);
        let l = Arc::new(Look {
            found,
            machine,
            gpu,
        });
        *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), l.clone()));
        l
    };
    let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let again = LOOK_AGAIN.swap(false, Ordering::SeqCst);
    if let Some((at, l)) = &kept
        && at.elapsed() < FRESH
        && !again
    {
        return Some(l.clone());
    }
    if wait {
        return Some(fresh());
    }
    if !ASKING.swap(true, Ordering::SeqCst) {
        let _ = std::thread::Builder::new()
            .name("coxswain-look".into())
            .spawn(move || {
                fresh();
                ASKING.store(false, Ordering::SeqCst);
            });
    }
    kept.map(|(_, l)| l)
}

/// Whether two addresses are the same server: the same host and port, `localhost` and
/// `127.0.0.1` alike.
fn same_server(a: &str, b: &str) -> bool {
    use crate::settings::{host, is_local};
    let port = |u: &str| {
        host(u)
            .rsplit_once(':')
            .map(|(_, p)| p.to_string())
            .unwrap_or_default()
    };
    host(a) == host(b) || (is_local(a) && is_local(b) && port(a) == port(b))
}

/// The servers of `look` on a graphics card that Ask can use as `cfg` stands: Ollama here with
/// the built-in model for the vectors, else the server that makes them.
pub fn ask_servers<'a>(
    cfg: &crate::config::SearchConfig,
    look: &'a Look,
) -> Vec<(&'a Found, bool)> {
    let url = crate::settings::ask_server_url(cfg);
    look.gpu_servers()
        .into_iter()
        .filter(|(f, _)| {
            same_server(&f.url, &url)
                && (!cfg.ask_url.is_empty() || cfg.meaning_engine != "builtin" || f.kind == Kind::Ollama)
        })
        .collect()
}

/// The servers of `look` on a graphics card that can make the vectors: any, unless Ask uses a
/// server's model, which has to stay on the same server.
fn meaning_servers<'a>(
    cfg: &crate::config::SearchConfig,
    look: &'a Look,
) -> Vec<(&'a Found, bool)> {
    // A chat-only server of its own (`ask_url`) leaves the vectors free to move.
    let server_ask = !cfg.ask_model.is_empty() && crate::chat::of(&cfg.ask_model).is_none() && cfg.ask_url.is_empty();
    let url = crate::settings::server_url(cfg);
    look.gpu_servers()
        .into_iter()
        .filter(|(f, _)| !server_ask || same_server(&f.url, &url))
        .collect()
}

/// The models of an Ollama `/api/tags` reply that run on that server. A cloud model (by its name,
/// or one made from one, listed with `remote_host`) has Ollama send every prompt on to
/// ollama.com, so the setup guide neither lists nor chooses one: the user names it by hand.
fn runs_here(tags: &serde_json::Value) -> Vec<&serde_json::Value> {
    let away = crate::settings::ollama_remotes(tags);
    tags["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["name"].as_str().is_some_and(|n| !crate::settings::ollama_cloud(n) && !away.iter().any(|(a, _)| a == n)))
        .collect()
}

/// A model of `f` that answers (`chat`) or makes vectors: the one named like `hint` (the size
/// that suits the graphics card), else a Qwen or one of the known embedding models, else the first.
fn pick(f: &Found, chat: bool, hint: &str) -> Option<String> {
    let can: Vec<&str> = f
        .models
        .iter()
        .filter(|m| if chat { m.chat } else { m.embed })
        .map(|m| m.name.as_str())
        .collect();
    let hint = hint.to_lowercase();
    let known: &[&str] = if chat {
        &["qwen"]
    } else {
        &["bge-m3", "nomic"]
    };
    let like = |w: &str| {
        can.iter()
            .find(|n| n.to_lowercase().starts_with(w))
            .or_else(|| can.iter().find(|n| n.to_lowercase().contains(w)))
    };
    (!hint.is_empty())
        .then(|| like(&hint))
        .flatten()
        .or_else(|| known.iter().find_map(|w| like(w)))
        .or(can.first())
        .map(|n| n.to_string())
}

/// What beats a built-in model that was chosen.
pub enum Better<'a> {
    /// A server's model on the graphics card; `sure` when a model it has loaded is there.
    Server {
        found: &'a Found,
        model: String,
        sure: bool,
    },
    /// A smaller built-in model that answers within `chat::QUICK` here, if there is one.
    Smaller(Option<&'static crate::chat::Model>),
    /// On a Mac's GPU: a server's model there too, larger than the built-in one, and `quicker`
    /// when it is a mixture of experts whose words go through fewer weights than the built-in one's.
    Metal {
        found: &'a Found,
        model: String,
        quicker: bool,
    },
}

/// What beats the built-in chat model `m` on this machine, or None when it is a good choice.
/// A server's model on a graphics card, of `servers` (those Ask can use, the known ones
/// first); on a Mac's GPU (`metal`) only one larger than `m`. Else, off Metal, when `m` takes
/// `chat::QUICK` or longer to its first word (`first`, the probe's estimate), a smaller one
/// that does not.
pub fn better_ask<'a>(
    m: &crate::chat::Model,
    metal: bool,
    first: impl Fn(&crate::chat::Model) -> Option<f64>,
    servers: &[(&'a Found, bool)],
    hint: &str,
) -> Option<Better<'a>> {
    if metal {
        return servers.iter().find_map(|(f, _)| {
            larger(f, m, hint).map(|(model, quicker)| Better::Metal {
                found: f,
                model,
                quicker,
            })
        });
    }
    if let Some((found, model, sure)) = servers
        .iter()
        .find_map(|(f, sure)| pick(f, true, hint).map(|m| (*f, m, *sure)))
    {
        return Some(Better::Server { found, model, sure });
    }
    if first(m).is_none_or(|s| s < crate::chat::QUICK) {
        return None;
    }
    Some(Better::Smaller(crate::chat::MODELS.iter().rev().find(
        |x| x.ram < m.ram && first(x).is_some_and(|s| s < crate::chat::QUICK),
    )))
}

/// The chat model of `f` larger than the built-in `m`, and whether it is quicker too: a mixture
/// of experts that is, else the smallest larger one. Its size as the server says, else as its
/// name says, else, for the model the hardware advice names (`hint`), the advice's.
fn larger(f: &Found, m: &crate::chat::Model, hint: &str) -> Option<(String, bool)> {
    let mine = size(&m.id).0?;
    let hint = hint.to_lowercase();
    f.models
        .iter()
        .filter(|x| x.chat)
        .filter_map(|x| {
            let (named, active) = size(&x.name);
            let total = x.params.or(named).or_else(|| {
                (!hint.is_empty() && x.name.to_lowercase().starts_with(&hint))
                    .then(|| size(&hint).0)
                    .flatten()
            })?;
            (total > mine).then(|| (x.name.clone(), active.is_some_and(|a| a < mine), total))
        })
        .min_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)))
        .map(|(name, quicker, _)| (name, quicker))
}

/// Embedding models that find by meaning better than the built-in multilingual-e5-small.
const STRONGER: [&str; 3] = ["bge-m3", "qwen3-embedding", "snowflake-arctic-embed2"];

/// The server's embedding model on a graphics card that beats the built-in model, of
/// `servers`: the server, the model, and whether that it is on the card is known. Off Metal
/// any beats it on the processor; on a Mac's GPU (`metal`) only a stronger one (`STRONGER`).
pub fn better_meaning<'a>(
    metal: bool,
    servers: &[(&'a Found, bool)],
) -> Option<(&'a Found, String, bool)> {
    if metal {
        return servers.iter().find_map(|(f, sure)| {
            f.models
                .iter()
                .find(|m| m.embed && STRONGER.iter().any(|w| m.name.to_lowercase().contains(w)))
                .map(|m| (*f, m.name.clone(), *sure))
        });
    }
    servers
        .iter()
        .find_map(|(f, sure)| pick(f, false, "").map(|m| (*f, m, *sure)))
}

/// A choice of model that is poor on this machine: what to say, and the better one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Poor {
    /// About Ask's chat model; else about the model for the vectors.
    pub ask: bool,
    /// What is slow here, and what is quicker.
    pub text: String,
    /// One short line, for Find's Ask row.
    pub short: String,
    /// The button that takes the better one ("Use qwen3:8b"), and the options it saves; none
    /// when the better one is to be downloaded or set up first (the text says which).
    pub button: Option<String>,
    pub changes: serde_json::Map<String, serde_json::Value>,
    /// Not poor, only better at hand: a tip, shown plain, not as a warning (a Mac's GPU).
    #[serde(default)]
    pub tip: bool,
    /// A tip's id, among the notices dismissed: it changes when the advice does, so a tip the
    /// user silenced comes back only as a different one (`poor`).
    #[serde(default)]
    pub id: Option<String>,
    /// The user silenced this tip (Don't show again): Settings still lists it, with a way back.
    #[serde(default)]
    pub silenced: bool,
    /// A line to copy and run (an install command).
    #[serde(default)]
    pub copy: Option<String>,
}

/// Whether `s` runs a built-in model: meaning with the built-in engine, or a built-in Ask model.
pub fn uses_builtin(s: &crate::config::SearchConfig) -> bool {
    (s.meaning && s.meaning_engine == "builtin") || crate::chat::of(&s.ask_model).is_some()
}

/// The choices of `cfg` that are poor here: a built-in model on the processor while a server
/// on the graphics card answers, or a built-in chat model too large for the processor; on a
/// Mac's GPU, a tip when a server there has a larger or stronger model. Empty until the
/// servers have been asked (`look`): `wait` false never waits for that.
pub fn poor(cfg: &crate::config::SearchConfig, wait: bool) -> Vec<Poor> {
    let builtin_meaning = cfg.meaning && cfg.meaning_engine == "builtin";
    if cfg.ask_model.is_empty() && !builtin_meaning {
        return vec![];
    }
    let mut out = look(wait).map(|l| poor_in(cfg, &l)).unwrap_or_default();
    if out.iter().any(|p| p.id.is_some()) {
        mark_silenced(&mut out, &cfg.ask_model, &crate::state::AppState::load().notices_dismissed);
    }
    out
}

/// Says of each tip whether it is among the `dismissed` ones. A tip dismissed before tips had ids
/// of their own (`old_id`) keeps that id for as long as it is there: it stays silenced, and Show
/// again takes away what silences it.
fn mark_silenced(tips: &mut [Poor], ask_model: &str, dismissed: &[String]) {
    for p in tips {
        let Some(id) = &mut p.id else { continue };
        let old = old_id(p.ask, ask_model);
        if !id.starts_with(OLLAMA_TIP) && id != MLX_TIP && dismissed.contains(&old) {
            *id = old;
        }
        p.silenced = crate::notices::silenced(dismissed, id);
    }
}

/// The id of the notice of a poor choice before 3.1.0, a tip's too. Nothing new is dismissed
/// under it.
pub fn old_id(ask: bool, ask_model: &str) -> String {
    if ask { format!("poor-ask:{ask_model}") } else { "poor-meaning".into() }
}

/// The start of the id of the tip that Ollama would use the graphics card, whose name follows.
pub const OLLAMA_TIP: &str = "tip:ollama:";

/// The id of the tip that a server with MLX takes larger models on a Mac.
pub const MLX_TIP: &str = "tip:mlx";

/// The least memory, in GB, from which a Mac is told of a server with MLX: below it the
/// built-in models are the largest that leave room for anything else.
const MLX_TIP_GB: u64 = 32;

/// A Mac's memory in GB when it has the GPU for the built-in models (`metal`), at least
/// `MLX_TIP_GB` of memory, and no server answers.
fn mlx_tip(m: &Machine, found: &[Found], metal: bool) -> Option<u64> {
    (metal && found.is_empty() && m.ram >= MLX_TIP_GB && matches!(m.gpu, Some((Vendor::Apple, ..))))
        .then_some(m.ram)
}

/// `poor` for what `look` found.
pub fn poor_in(cfg: &crate::config::SearchConfig, look: &Look) -> Vec<Poor> {
    poor_at(cfg, look, crate::chat::metal(cfg.meaning_device == "cpu"))
}

/// `poor_in`, on a Mac's GPU or not (`metal`).
fn poor_at(cfg: &crate::config::SearchConfig, look: &Look, metal: bool) -> Vec<Poor> {
    use crate::t;
    let cpu_only = cfg.meaning_device == "cpu";
    let first = |m: &crate::chat::Model| crate::chat::estimate(m, cpu_only, false).map(|e| e.first);
    let seconds = |s: f64| format!("{:.0}", s.max(1.0));
    let mut out = vec![];
    if let Some(m) = crate::chat::of(&cfg.ask_model) {
        let hint = advise(&look.machine, &look.found).chat;
        let slow = match first(&m) {
            Some(s) => t!("ask.poor_cpu", "model" => m.name, "seconds" => seconds(s)),
            None => t!("ask.poor_cpu_unknown", "model" => m.name),
        };
        let short = t!("find.ask_slow", "model" => m.name);
        let mut changes = serde_json::Map::new();
        match better_ask(&m, metal, first, &ask_servers(cfg, look), &hint) {
            None => {}
            Some(Better::Server { found, model, sure }) => {
                let key = if sure {
                    "ask.poor_server_sure"
                } else {
                    "ask.poor_server_maybe"
                };
                let better = t!(key, "model" => model.as_str(), "server" => found.kind.name(), "gpu" => look.card());
                changes.insert("ask_model".into(), model.clone().into());
                out.push(Poor {
                    ask: true,
                    text: format!("{slow} {better}"),
                    short,
                    button: Some(t!("settings.use_model", "model" => model)),
                    changes,
                    tip: false,
                    ..Default::default()
                });
            }
            Some(Better::Metal {
                found,
                model,
                quicker,
            }) => {
                let key = if quicker {
                    "ask.tip_metal_quicker"
                } else {
                    "ask.tip_metal"
                };
                let text = t!(key, "model" => model.as_str(), "server" => found.kind.name(), "builtin" => m.name);
                changes.insert("ask_model".into(), model.clone().into());
                out.push(Poor {
                    ask: true,
                    short: text.clone(),
                    text,
                    button: Some(t!("settings.use_model", "model" => model)),
                    changes,
                    tip: true,
                    id: Some(format!("tip:metal:{model}")),
                    ..Default::default()
                });
            }
            Some(Better::Smaller(smaller)) => {
                let better = match smaller {
                    Some(x) => {
                        t!("ask.poor_smaller", "model" => x.name, "seconds" => first(x).map(seconds).unwrap_or_default())
                    }
                    None => t!("ask.poor_none"),
                };
                let button = smaller.filter(|x| x.installed()).map(|x| {
                    changes.insert("ask_model".into(), x.key().into());
                    t!("settings.use_model", "model" => x.name)
                });
                out.push(Poor {
                    ask: true,
                    text: format!("{slow} {better}"),
                    short,
                    button,
                    changes,
                    tip: false,
                    ..Default::default()
                });
            }
        }
    }
    // A model for code that runs well here and is not set yet: a tip, with the button.
    if cfg.ask_code_model.is_empty()
        && !cfg.ask_model.is_empty()
        && let Some(model) = code_advice_at(cfg, look, metal).recommended
    {
        let text = t!("setup.code_tip", "model" => model.as_str());
        let mut changes = serde_json::Map::new();
        changes.insert("ask_code_model".into(), model.clone().into());
        out.push(Poor {
            ask: true,
            short: text.clone(),
            text,
            button: Some(t!("settings.use_model", "model" => model)),
            changes,
            tip: true,
            id: Some(format!("tip:code:{model}")),
            ..Default::default()
        });
    }
    // A model for code that is slow here: Same as Ask is quicker.
    if !cfg.ask_code_model.is_empty() && cfg.ask_code_model != cfg.ask_model {
        let advice = code_advice_at(cfg, look, metal);
        let builtin_slow = crate::chat::of(&cfg.ask_code_model)
            .is_some_and(|m| !metal && first(&m).is_none_or(|s| s >= crate::chat::QUICK));
        if advice.slow.contains(&cfg.ask_code_model) || builtin_slow {
            let text = if builtin_slow {
                t!("setup.code_poor_cpu", "model" => crate::chat::shown(&cfg.ask_code_model))
            } else {
                advice.why
            };
            let mut changes = serde_json::Map::new();
            changes.insert("ask_code_model".into(), "".into());
            out.push(Poor {
                ask: true,
                short: text.clone(),
                text,
                button: Some(t!("settings.code_use_same")),
                changes,
                tip: false,
                ..Default::default()
            });
        }
    }
    if cfg.meaning
        && cfg.meaning_engine == "builtin"
        && let Some((found, model, sure)) = better_meaning(metal, &meaning_servers(cfg, look))
    {
        let key = if sure {
            "meaning.poor_server_sure"
        } else {
            "meaning.poor_server_maybe"
        };
        let text = if metal {
            t!("meaning.tip_metal", "model" => model.as_str(), "server" => found.kind.name())
        } else {
            format!(
                "{} {}",
                t!("meaning.poor_cpu"),
                t!(key, "model" => model.as_str(), "server" => found.kind.name(), "gpu" => look.card())
            )
        };
        let mut changes = serde_json::Map::new();
        changes.insert("meaning_engine".into(), found.engine.clone().into());
        changes.insert("meaning_url".into(), found.url.clone().into());
        changes.insert("meaning_model".into(), model.clone().into());
        out.push(Poor {
            ask: false,
            short: text.clone(),
            text,
            button: Some(t!("settings.use_model", "model" => model)),
            changes,
            tip: metal,
            id: metal.then(|| format!("tip:meaning-metal:{model}")),
            ..Default::default()
        });
    }
    // A Mac with plenty of memory, no server answering and the built-in models in use: a server
    // with MLX takes models larger than the built-in ones. A tip to read; nothing is installed.
    if uses_builtin(cfg)
        && let Some(gb) = mlx_tip(&look.machine, &look.found, metal)
    {
        let text = t!("setup.tip_mlx", "gb" => gb.to_string());
        out.push(Poor {
            ask: crate::chat::of(&cfg.ask_model).is_some(),
            short: text.clone(),
            text,
            tip: true,
            id: Some(MLX_TIP.into()),
            ..Default::default()
        });
    }
    // No server answers and the built-in models run on the processor: a graphics card could
    // do better. A tip with the install command to copy; Coxswain installs nothing.
    if uses_builtin(cfg)
        && let Some(f) = faster_with_ollama(&look.machine, &look.found, std::env::consts::OS)
    {
        let gpu = look.machine.gpu.as_ref().map_or("", |g| g.1.as_str());
        out.push(Poor {
            ask: crate::chat::of(&cfg.ask_model).is_some(),
            short: t!("find.tip_ollama", "gpu" => gpu),
            text: f.text + &f.how,
            tip: true,
            id: Some(format!("{OLLAMA_TIP}{gpu}")),
            copy: f.copy,
            ..Default::default()
        });
    }
    out
}

/// The chat model to recommend and preselect for Ask: a server's model on the graphics card
/// when one answers that Ask can use (on a Mac's GPU the one larger than the built-in one,
/// as `better_ask` says, if it has one), else the built-in one for this machine. `look`
/// None: the servers have not been asked yet.
pub fn recommend_ask(cfg: &crate::config::SearchConfig, look: Option<&Look>) -> String {
    let cpu_only = cfg.meaning_device == "cpu";
    let builtin = crate::chat::preselect(ram_gb(), cpu_only);
    if let Some(l) = look {
        let hint = advise(&l.machine, &l.found).chat;
        let metal = crate::chat::metal(cpu_only);
        if let Some(m) = ask_servers(cfg, l).iter().find_map(|(f, _)| {
            metal
                .then(|| larger(f, builtin, &hint))
                .flatten()
                .map(|(m, _)| m)
                .or_else(|| pick(f, true, &hint))
        }) {
            return m;
        }
    }
    builtin.key()
}

// ---------------------------------------------------------------- how much Ask reads

/// Whether Ask's context setting fits the model on the server: the line Settings and the setup
/// guide show, and the value a **Use …** button sets; nothing when it fits or is not known.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ContextAdvice {
    pub why: String,
    pub suggest: Option<usize>,
}

/// The most a server's model is given by default: more holds more of the card's memory, and
/// an answer rarely needs more than this of the files.
const CONTEXT_PLENTY: usize = 32_768;

/// `ContextAdvice` for `cfg` on this machine as `look` saw it: when the model takes at least
/// twice what Ask gives it, suggest up to `CONTEXT_PLENTY`, if that is more than Ask gives; when
/// it takes less than Ask gives, suggest what it takes, if that is at least the 2048 Ask allows.
/// The built-in models keep their own sizes.
pub fn context_advice(cfg: &crate::config::SearchConfig, look: Option<&Look>) -> ContextAdvice {
    use crate::t;
    let now = cfg.ask_context.clamp(2048, 131_072);
    let model = &cfg.ask_model;
    if model.is_empty() || crate::chat::of(model).is_some() {
        return ContextAdvice::default();
    }
    let Some(ctx) = look
        .and_then(|l| {
            l.found
                .iter()
                .flat_map(|f| &f.models)
                .find(|m| m.chat && &m.name == model)
        })
        .and_then(|m| m.context)
    else {
        return ContextAdvice::default();
    };
    // Only a change for the better: more, up to CONTEXT_PLENTY; or less, down to what Ask allows.
    let more = (ctx.min(CONTEXT_PLENTY) / 1024) * 1024;
    let less = (ctx / 1024) * 1024;
    if ctx >= now * 2 && more > now {
        ContextAdvice {
            why: t!("setup.context_more", "model" => model.as_str(), "ctx" => ctx, "now" => now),
            suggest: Some(more),
        }
    } else if ctx < now && less >= 2048 {
        ContextAdvice {
            why: t!("setup.context_over", "model" => model.as_str(), "ctx" => ctx, "now" => now),
            suggest: Some(less),
        }
    } else {
        ContextAdvice::default()
    }
}

// ---------------------------------------------------------------- the model for code questions

/// Whether a chat model is made for code, by its name: Qwen3-Coder, Devstral, Codestral, …
pub fn is_coder(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "coder",
        "codestral",
        "devstral",
        "codegemma",
        "codellama",
        "starcoder",
        "granite-code",
        "codeqwen",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// Memory a model of `params` billion weights takes on a graphics card, in GB, about: 4.5 bits
/// a weight as Ollama gives them (Q4_K_M), and the context.
fn needs_gb(params: f64) -> f64 {
    params * 0.6 + 0.5
}

/// What a model for code questions would be here, and why: the recommended one (None: *Same
/// as Ask*), the models for code that would run slowly, and the line Settings shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CodeAdvice {
    pub recommended: Option<String>,
    pub slow: Vec<String>,
    pub why: String,
}

/// `CodeAdvice` for `cfg` on this machine as `look` saw it. A model made for code is
/// recommended only where it runs well: a server's, on a graphics card whose memory holds it
/// (on a Mac's GPU, the memory it may use of the machine's); one that does not fit is slow
/// here, and so is any on the processor. *Same as Ask* stays the default otherwise.
pub fn code_advice(cfg: &crate::config::SearchConfig, look: Option<&Look>) -> CodeAdvice {
    use crate::t;
    let Some(look) = look else {
        return CodeAdvice {
            why: t!("common.loading"),
            ..Default::default()
        };
    };
    let metal = crate::chat::metal(cfg.meaning_device == "cpu");
    code_advice_at(cfg, look, metal)
}

fn code_advice_at(cfg: &crate::config::SearchConfig, look: &Look, metal: bool) -> CodeAdvice {
    use crate::t;
    let fmt = |gb: f64| format!("{gb:.0}");
    // The memory a model may use: the card's own, or what a GPU that shares the system's may
    // take of it (on a Mac two thirds).
    let room = match &look.machine.gpu {
        _ if metal => Some((
            look.machine.ram as f64 * 2.0 / 3.0,
            look.machine
                .gpu
                .as_ref()
                .map_or("Mac".into(), |g| g.1.clone()),
            true,
        )),
        Some((_, name, Some(gb))) if look.machine.gpu_for_big_models() => {
            Some((*gb as f64, name.clone(), look.machine.shared))
        }
        _ => None,
    };
    let Some((room, card, shared)) = room else {
        return CodeAdvice {
            why: t!("setup.code_no_card"),
            ..Default::default()
        };
    };
    let servers = ask_servers(cfg, look);
    let coders: Vec<(&str, f64)> = servers
        .iter()
        .flat_map(|(f, _)| f.models.iter())
        .filter(|m| m.chat && is_coder(&m.name))
        .filter_map(|m| Some((m.name.as_str(), m.params.or(size(&m.name).0)?)))
        .collect();
    let Some(&(best, params)) = coders
        .iter()
        .filter(|(_, p)| needs_gb(*p) <= room)
        .max_by(|a, b| a.1.total_cmp(&b.1))
    else {
        let slow: Vec<String> = coders.iter().map(|(n, _)| n.to_string()).collect();
        let why = match coders.first() {
            Some((name, p)) => {
                let (gb, gpu, room) = (fmt(needs_gb(*p)), card.as_str(), fmt(room));
                if shared {
                    t!("setup.code_too_large_shared", "model" => *name, "gb" => gb, "gpu" => gpu, "room" => room)
                } else {
                    t!("setup.code_too_large", "model" => *name, "gb" => gb, "gpu" => gpu, "room" => room)
                }
            }
            None => {
                t!("setup.code_none", "server" => servers.first().map_or("Ollama", |(f, _)| f.kind.name()))
            }
        };
        return CodeAdvice {
            slow,
            why,
            recommended: None,
        };
    };
    let slow = coders
        .iter()
        .filter(|(_, p)| needs_gb(*p) > room)
        .map(|(n, _)| n.to_string())
        .collect();
    // Beside Ask's own model, or in its place each time the kind of question changes.
    let ask = servers
        .iter()
        .flat_map(|(f, _)| f.models.iter())
        .find(|m| m.name == cfg.ask_model)
        .and_then(|m| m.params.or(size(&m.name).0));
    let server = servers
        .iter()
        .find(|(f, _)| f.models.iter().any(|m| m.name == best))
        .map_or("Ollama", |(f, _)| f.kind.name());
    let (gb, has) = (fmt(needs_gb(params)), fmt(room));
    let why = match ask {
        Some(a) if needs_gb(a) + needs_gb(params) > room => {
            t!("setup.code_swaps", "model" => best, "server" => server, "gb" => gb, "gpu" => card.as_str(), "room" => has, "ask" => cfg.ask_model.as_str())
        }
        _ => {
            t!("setup.code_fits", "model" => best, "server" => server, "gb" => gb, "gpu" => card.as_str(), "room" => has)
        }
    };
    CodeAdvice {
        recommended: Some(best.to_string()),
        slow,
        why,
    }
}

/// The chat models for code questions, as Settings lists them: Ask's list, with the one
/// `code_advice` recommends and those it finds slow here marked; *Same as Ask* is the empty
/// value, listed by the apps first.
pub fn code_choices(cfg: &crate::config::SearchConfig, look: Option<&Look>) -> Vec<AskGroup> {
    let advice = code_advice(cfg, look);
    let mut groups = ask_choices(cfg, look);
    for g in &mut groups {
        // A built-in model is downloaded from Ask's list or Built-in models first.
        g.models.retain(|m| m.installed);
        for m in &mut g.models {
            m.slow |= advice.slow.contains(&m.value);
            m.recommended = advice.recommended.as_deref() == Some(m.value.as_str());
        }
    }
    groups
}

/// A chat model Ask can take, as Settings and the guide list it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AskChoice {
    /// `ask_model` for it.
    pub value: String,
    /// How it is shown: its name, and for a built-in one its size and speed here.
    pub label: String,
    /// Downloaded (a server's always is).
    pub installed: bool,
    pub recommended: bool,
    /// A poor choice here: slow on the processor while something quicker is at hand.
    pub slow: bool,
}

/// The chat models of one place: the server Ask uses, or the built-in ones.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AskGroup {
    /// "On Ollama at localhost:11434 · on the graphics card (RTX 4070)", "Built in · on the CPU".
    pub label: String,
    pub models: Vec<AskChoice>,
    /// Why a server's group has none (it does not answer, or is still being asked).
    pub missing: Option<String>,
    /// The servers are still being asked.
    pub loading: bool,
    pub server: bool,
}

/// Every chat model Ask can take as `cfg` stands, in one list: the server's (Ollama here with
/// the built-in vectors, else the server that makes them) and the built-in ones, so one pick
/// sets `ask_model`. `look` None: the servers are still being asked.
pub fn ask_choices(cfg: &crate::config::SearchConfig, look: Option<&Look>) -> Vec<AskGroup> {
    use crate::t;
    let url = crate::settings::ask_server_url(cfg);
    let host = crate::settings::host(&url).to_string();
    let recommended = recommend_ask(cfg, look);
    let at = look.and_then(|l| {
        l.found
            .iter()
            .position(|f| same_server(&f.url, &url))
            .map(|i| (l, i))
    });
    let server = at.map(|(l, i)| &l.found[i]);
    let kind = server.map_or(
        if crate::meaning::chat_view(cfg).meaning_engine == "openai" {
            Kind::Other
        } else {
            Kind::Ollama
        },
        |f| f.kind,
    );
    let mut label =
        t!("settings.ask_group_server", "server" => kind.name(), "host" => host.as_str());
    let card = at.is_some_and(|(l, i)| {
        (l.machine.gpu_for_models() || l.machine.npu) && l.gpu[i] != Some(false)
    });
    if let Some((l, _)) = at.filter(|_| crate::settings::is_local(&url)) {
        label = format!(
            "{label} · {}",
            if card {
                t!("settings.ask_on_card", "gpu" => l.card())
            } else {
                t!("meaning.on_cpu")
            }
        );
    }
    let models: Vec<AskChoice> = server
        .map(|f| {
            f.models
                .iter()
                .filter(|m| m.chat)
                .map(|m| AskChoice {
                    value: m.name.clone(),
                    label: m.name.clone(),
                    installed: true,
                    recommended: m.name == recommended,
                    slow: false,
                })
                .collect()
        })
        .unwrap_or_default();
    let missing = match (look, server) {
        (None, _) => Some(t!("common.loading")),
        (_, None) => {
            Some(t!("settings.ask_no_server", "server" => kind.name(), "host" => host.as_str()))
        }
        (_, Some(_)) if models.is_empty() => {
            Some(t!("settings.ask_no_chat_model", "server" => kind.name()))
        }
        _ => None,
    };
    let quicker = card && !models.is_empty();
    let cpu_only = cfg.meaning_device == "cpu";
    // The suggestions for this machine, then the models the user named that are downloaded,
    // and the one Ask is set to when it is named but not downloaded (yet).
    let mut mine: Vec<crate::chat::Model> = crate::chat::named();
    if let Some(m) = crate::chat::of(&cfg.ask_model).filter(|m| m.is_named() && !mine.iter().any(|x| x.id == m.id)) {
        mine.push(m.into_owned());
    }
    let builtin = crate::chat::fitting(ram_gb())
        .map(std::borrow::Cow::Borrowed)
        .chain(mine.into_iter().map(std::borrow::Cow::Owned))
        .map(|m| {
            let first = crate::chat::estimate(&m, cpu_only, false).map(|e| e.first);
            let mut label = m.name.to_string();
            if m.size() > 0 {
                label = format!("{label} · {}", crate::settings::human(m.size()));
            }
            if let Some(s) = first {
                label = format!(
                    "{label} · {}",
                    t!("settings.ask_first_word", "seconds" => format!("{:.0}", s.max(1.0)))
                );
            }
            if !m.installed() {
                label = format!("{label} · {}", t!("settings.ask_downloads_first", "host" => crate::meaning::hub_host_of(cfg)));
            }
            let slow = !crate::chat::metal(cpu_only)
                && (quicker || first.is_some_and(|s| s >= crate::chat::QUICK));
            // Never both: a model slow here is not recommended, even as the one preselected.
            AskChoice {
                value: m.key(),
                label,
                installed: m.installed(),
                recommended: m.key() == recommended && !slow,
                slow,
            }
        })
        .collect();
    vec![
        AskGroup {
            label,
            models,
            missing,
            loading: look.is_none(),
            server: true,
        },
        AskGroup {
            label: format!(
                "{} · {}",
                t!("settings.ask_group_builtin"),
                builtin_runs(cfg, None)
            ),
            models: builtin,
            missing: None,
            loading: false,
            server: false,
        },
    ]
}

/// Ask the servers again at the next `look`: Settings opened, a model pulled.
pub fn forget_look() {
    LOOK_AGAIN.store(true, std::sync::atomic::Ordering::SeqCst);
}

static LOOK_AGAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ---------------------------------------------------------------- pulling and trying

/// Download `model` onto the server, with its progress in `p` where the server tells it.
/// LM Studio and the others download in their own windows: the error says how.
pub fn pull(f: &Found, model: &str, p: &crate::meaning::Progress) -> Result<(), String> {
    match f.kind {
        Kind::Ollama => crate::meaning::ollama_pull(&f.url, model, p).map_err(|e| e.to_string()),
        Kind::Lemonade => {
            // Lemonade answers when the download is done.
            let a = crate::meaning::agent(|b| b.timeout_connect(Some(Duration::from_secs(10))).http_status_as_error(false));
            let mut res = a
                .post(&format!("{}/pull", f.url))
                .header("Content-Type", "application/json")
                .send(serde_json::json!({ "model_name": model }).to_string())
                .map_err(|e| format!("{}: {e}", shown(&f.url)))?;
            if res.status().as_u16() >= 400 {
                return Err(said(&res.body_mut().read_to_string().unwrap_or_default()));
            }
            Ok(())
        }
        _ => Err(crate::t!("setup.pull_elsewhere", "server" => f.kind.name(), "model" => model)),
    }
}

/// Ask the chat model of `cfg` a question about one made-up source: the time to its first word.
pub fn try_ask(cfg: &crate::config::SearchConfig) -> Result<Duration, String> {
    if let Some(why) = crate::meaning::chat_problem(cfg, false) {
        return Err(why);
    }
    let start = Instant::now();
    let mut first = None;
    let sources = [(
        std::path::PathBuf::from("rocket.md"),
        "The rocket is named Tern and flies in May.".to_string(),
    )];
    let question = "What is the rocket called?";
    let on = |piece: &str| {
        if !piece.trim().is_empty() {
            first = Some(start.elapsed());
        }
        first.is_none()
    };
    // The built-in model is tried where Ask runs it, in the search helper, so it stays loaded.
    if crate::chat::of(&cfg.ask_model).is_some() {
        crate::helper::Client::start(cfg).answer(cfg, &[], question, &sources, on)?;
    } else {
        crate::meaning::ask(cfg, &[], question, &sources, on)?;
    }
    first.ok_or_else(|| crate::t!("setup.no_answer"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// A server answering by path: the first route whose key the request line contains.
    fn fake(routes: Vec<(&'static str, &'static str)>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in listener.incoming() {
                let mut c = c.unwrap();
                let mut got = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = c.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got);
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        if n == 0 { break } else { continue }
                    };
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.split_once(':')
                                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .and_then(|(_, n)| n.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if body.len() >= len || n == 0 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&got).into_owned();
                let (status, body) = routes
                    .iter()
                    .find(|(k, _)| text.contains(k))
                    .map_or(("404 Not Found", "{\"error\":\"no\"}"), |(_, b)| {
                        ("200 OK", *b)
                    });
                let _ = write!(
                    c,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = c.shutdown(std::net::Shutdown::Write);
                let _ = c.read_to_end(&mut Vec::new());
            }
        });
        url
    }

    /// Each kind of server says in its own way which models make vectors and which answer, and
    /// each is listed with only what its models can do.
    #[test]
    fn servers_are_found_with_what_their_models_can_do() {
        let ollama = fake(vec![
            (
                "GET /api/tags",
                r#"{"models":[{"name":"qwen3:8b","details":{"parameter_size":"8.2B"}},{"name":"bge-m3:latest","capabilities":["embedding"]}]}"#,
            ),
            (
                r#""model":"qwen3:8b""#,
                r#"{"capabilities":["completion","tools"]}"#,
            ),
        ]);
        let lemonade = fake(vec![(
            "GET /api/v1/models",
            r#"{"data":[{"id":"Qwen3-8B-GGUF","recipe":"llamacpp","labels":["reasoning"],"downloaded":true},{"id":"nomic-embed-text-v1-GGUF","recipe":"llamacpp","labels":["embeddings"],"downloaded":true},{"id":"bge-reranker","recipe":"llamacpp","labels":["reranking"]},{"id":"Gemma-3-4b","recipe":"oga-hybrid","downloaded":false}]}"#,
        )]);
        let lmstudio = fake(vec![(
            "GET /api/v0/models",
            r#"{"data":[{"id":"text-embedding-nomic","type":"embeddings"},{"id":"qwen2.5-7b","type":"llm"}]}"#,
        )]);
        let llamacpp = fake(vec![
            ("GET /v1/models", r#"{"data":[{"id":"only-vectors"}]}"#),
            ("GET /props", "{}"),
            ("POST /v1/embeddings", r#"{"data":[]}"#),
        ]);
        let nobody = "http://127.0.0.1:9".to_string();
        let found = probe_at(
            &[
                (Kind::Ollama, ollama.clone()),
                (Kind::Lemonade, format!("{lemonade}/api/v1")),
                (Kind::LmStudio, format!("{lmstudio}/v1")),
                (Kind::LlamaCpp, format!("{llamacpp}/v1")),
                (Kind::Jan, nobody),
                (Kind::Lemonade, format!("{lmstudio}/api/v1")),
            ],
            None,
        );
        let kinds: Vec<Kind> = found.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [Kind::Ollama, Kind::Lemonade, Kind::LmStudio, Kind::LlamaCpp],
            "nobody on 9; LM Studio is not taken for Lemonade"
        );
        let can = |f: &Found| {
            f.models
                .iter()
                .map(|m| (m.name.clone(), m.embed, m.chat))
                .collect::<Vec<_>>()
        };
        let all = |v: &[(&str, bool, bool)]| {
            v.iter()
                .map(|(n, e, c)| (n.to_string(), *e, *c))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            can(&found[0]),
            all(&[("qwen3:8b", false, true), ("bge-m3:latest", true, false)])
        );
        assert_eq!(found[0].engine, "ollama");
        assert_eq!(found[0].models[0].params, Some(8.2), "as Ollama says");
        assert_eq!(
            can(&found[1]),
            all(&[
                ("Qwen3-8B-GGUF", false, true),
                ("nomic-embed-text-v1-GGUF", true, false),
                ("bge-reranker", false, false)
            ]),
            "not downloaded: not listed"
        );
        assert_eq!(found[1].url, format!("{lemonade}/api/v1"));
        assert_eq!(
            can(&found[2]),
            all(&[
                ("text-embedding-nomic", true, false),
                ("qwen2.5-7b", false, true)
            ])
        );
        assert_eq!(
            can(&found[3]),
            all(&[("only-vectors", true, false)]),
            "tried both ways: it makes vectors only"
        );
        assert_eq!(
            probe_url_with(&format!("{lmstudio}/v1/"), None).map(|f| f.kind),
            Some(Kind::LmStudio)
        );
    }

    /// The saved key goes only to the saved server: another address typed in the setup, or the
    /// same one on another scheme, is asked without it (#1792).
    #[test]
    fn the_saved_key_goes_only_to_its_own_server() {
        // Answers only a request that carries the key.
        let server = fake(vec![("Bearer sk-1792", r#"{"models":[]}"#)]);
        unsafe { std::env::set_var("COXSWAIN_TEST_KEY_1792", "sk-1792") };
        let cfg = |url: &str| crate::config::SearchConfig {
            meaning_url: url.into(),
            meaning_key_env: "COXSWAIN_TEST_KEY_1792".into(),
            ..Default::default()
        };
        assert!(probe_url(&server, &cfg(&format!("{server}/v1/"))).is_some(), "its own server gets it");
        assert!(probe_url(&server, &cfg("http://127.0.0.1:9")).is_none(), "another port does not");
        assert!(probe_url(&server, &cfg("http://192.168.1.20:11434")).is_none(), "nor another host");
        assert!(probe_url(&server, &cfg(&server.replace("http:", "https:"))).is_none(), "nor plain http for https");
        assert!(probe_url(&server, &cfg("")).is_none(), "nor any with no server saved");
        assert_eq!(key_for("localhost:11434", &cfg("localhost:11434")), None, "no scheme: no key");
    }

    /// With no server on the machine (nothing listens, or something listens and never answers)
    /// the look ends within a second or two, with nothing found: the built-in model is the way.
    #[test]
    fn no_server_is_found_quickly() {
        let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = format!("http://{}", mute.local_addr().unwrap());
        let start = Instant::now();
        let found = probe_at(
            &[
                (Kind::Ollama, "http://127.0.0.1:9".into()),
                (Kind::LmStudio, format!("{silent}/v1")),
                (Kind::Lemonade, format!("{silent}/api/v1")),
            ],
            None,
        );
        assert!(found.is_empty(), "{found:?}");
        // Given up by the quick agent: sooner than the slow one would have. The time is waiting
        // on a socket, not work, so a slow machine adds little to it.
        assert!(start.elapsed() < SLOW_ANSWER, "{:?}", start.elapsed());
        assert!(probe_url_with(&silent, None).is_none());
        drop(mute);
    }

    #[test]
    fn a_graphics_card_with_no_server_is_told_ollama_and_how() {
        let card = |v, gb| Machine {
            gpu: Some((v, "Card".into(), gb)),
            npu: false,
            shared: false,
            ram: 32,
        };
        let server = [Found {
            kind: Kind::LmStudio,
            url: "http://localhost:1234/v1".into(),
            engine: "openai".into(),
            models: vec![],
        }];
        let says = |m: &Machine, found: &[Found], os| faster_with_ollama(m, found, os);
        // Each kind of card, each system Ollama is known on: the backend and how to get it.
        for (v, os, backend, copy) in [
            (
                Vendor::Nvidia,
                "freebsd",
                "Vulkan",
                Some("pkg install ollama"),
            ),
            (Vendor::Amd, "freebsd", "Vulkan", Some("pkg install ollama")),
            (
                Vendor::Intel,
                "freebsd",
                "Vulkan",
                Some("pkg install ollama"),
            ),
            (
                Vendor::Nvidia,
                "linux",
                "CUDA",
                Some("curl -fsSL https://ollama.com/install.sh | sh"),
            ),
            (
                Vendor::Amd,
                "linux",
                "ROCm / Vulkan",
                Some("curl -fsSL https://ollama.com/install.sh | sh"),
            ),
            (
                Vendor::Intel,
                "linux",
                "Vulkan",
                Some("curl -fsSL https://ollama.com/install.sh | sh"),
            ),
            (Vendor::Nvidia, "windows", "CUDA", None),
            (Vendor::Intel, "windows", "Vulkan", None),
        ] {
            let Faster {
                text,
                how,
                copy: cmd,
            } = says(&card(v, Some(8)), &[], os).expect(os);
            // The how is not in the text, and is said once, after it.
            let line = match copy {
                Some(c) => crate::t!("setup.ollama_install", "cmd" => c),
                None => {
                    crate::t!("setup.ollama_download", "url" => "https://ollama.com/download/windows")
                }
            };
            assert_eq!(how.trim_start(), line, "{os}");
            assert!(
                !text.contains(&line) && !text.ends_with(' '),
                "{os}: {text}"
            );
            let text = format!("{text}{how}");
            assert!(
                text.contains("Card") && text.contains(backend),
                "{os}: {text}"
            );
            assert_eq!(cmd.as_deref(), copy, "{os}");
            assert!(
                copy.is_some() || text.contains("ollama.com/download/windows"),
                "{text}"
            );
            // Its memory not known: said all the same.
            assert!(says(&card(v, None), &[], os).is_some(), "{os}");
            // A server answers: nothing.
            assert_eq!(says(&card(v, Some(8)), &server, os), None, "{os}");
            // Too little memory of its own for the models: nothing.
            assert_eq!(says(&card(v, Some(2)), &[], os), None, "{os}");
        }
        // A Ryzen's Radeon: Lemonade's on Linux, but FreeBSD has none, and advises Ollama on
        // Vulkan for it like any card, so says how to get it.
        let ryzen = Machine { shared: true, ..card(Vendor::Amd, Some(32)) };
        assert_eq!(says(&ryzen, &[], "linux"), None);
        let f = says(&ryzen, &[], "freebsd").expect("FreeBSD");
        assert_eq!(f.copy.as_deref(), Some("pkg install ollama"));
        assert!(f.text.contains("Vulkan"), "{}", f.text);
        // macOS: the built-in models use Metal (Ollama on an Intel Mac uses the processor).
        assert_eq!(says(&card(Vendor::Apple, None), &[], "macos"), None);
        assert_eq!(says(&card(Vendor::Amd, Some(8)), &[], "macos"), None);
        // No card, or a system Ollama is not known on: nothing.
        assert_eq!(says(&Machine::default(), &[], "linux"), None);
        assert_eq!(says(&card(Vendor::Nvidia, Some(8)), &[], "netbsd"), None);
        assert_eq!(says(&card(Vendor::Amd, Some(8)), &[], "illumos"), None);
    }

    #[test]
    fn freebsd_cards_are_read_from_pciconf() {
        let igpu = "vgapci0@pci0:0:2:0:\tclass=0x030000 rev=0x06 hdr=0x00 vendor=0x8086 device=0x5916 subvendor=0x17aa subdevice=0x2245\n";
        let arc = "vgapci1@pci0:3:0:0:\tclass=0x030000 rev=0x08 hdr=0x00 vendor=0x8086 device=0x56a0 subvendor=0x8086 subdevice=0x1020\n";
        let radeon = "vgapci1@pci0:1:0:0:\tclass=0x030000 rev=0xc1 hdr=0x00 vendor=0x1002 device=0x73bf subvendor=0x1002 subdevice=0x0e3a\n";
        let nic =
            "em0@pci0:0:31:6:\tclass=0x020000 rev=0x21 hdr=0x00 vendor=0x8086 device=0x15d7\n";
        // The graphics in the processor alone: shared, two thirds of 48 GB.
        assert_eq!(
            card_in_pciconf(&format!("{igpu}{nic}"), 48),
            Some(((Vendor::Intel, INTEL_IGPU.into(), Some(32)), true))
        );
        assert_eq!(card_in_pciconf(nic, 48), None);
        assert_eq!(
            card_in_pciconf(&format!("{igpu}{arc}"), 48),
            Some(((Vendor::Intel, INTEL_CARD.into(), None), false))
        );
        assert_eq!(
            card_in_pciconf(&format!("{igpu}{radeon}"), 48).map(|c| (c.0.0, c.1)),
            Some((Vendor::Amd, false))
        );
        // A Ryzen's Radeon (Phoenix, 0x15bf) borrows two thirds of the memory; a card beside it
        // is the one counted.
        let ryzen = "vgapci0@pci0:6:0:0:\tclass=0x030000 rev=0xc1 hdr=0x00 vendor=0x1002 device=0x15bf subvendor=0x1043 subdevice=0x1ac2\n";
        assert_eq!(
            card_in_pciconf(ryzen, 48),
            Some(((Vendor::Amd, "AMD Radeon".into(), Some(32)), true))
        );
        assert_eq!(card_in_pciconf(&format!("{ryzen}{radeon}"), 48).map(|c| c.1), Some(false));
        // Ryzens with a small carve-out (Renoir 0x1636, Raphael 0x164e) are shared too.
        for id in ["0x1636", "0x164e", "0x15e7", "0x1638"] {
            let l = ryzen.replace("0x15bf", id);
            assert_eq!(card_in_pciconf(&l, 48).map(|c| c.1), Some(true), "{id}");
        }
    }

    /// The graphics in an Intel processor (at 00:02.0, i915 or xe) borrow two thirds of the
    /// memory; an Intel card of its own beside them is the one counted.
    #[test]
    #[cfg(unix)] // Windows takes no `:` in a folder's name.
    fn intel_graphics_are_read_from_sysfs() {
        let root = std::env::temp_dir().join(format!("coxswain-test-intel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dev = |path: &str| {
            let d = root.join(path);
            std::fs::create_dir_all(&d).unwrap();
            (d, "0x8086".to_string())
        };
        let igpu = dev("pci0000:00/0000:00:02.0");
        let arc = dev("pci0000:00/0000:00:01.0/0000:03:00.0");
        let gone = (root.join("pci0000:00/0000:00:1f.6"), "0x8086".to_string());
        assert_eq!(
            intel_on_linux(std::slice::from_ref(&igpu), 32),
            Some(((Vendor::Intel, INTEL_IGPU.into(), Some(21)), true))
        );
        // A device id of the Xe class names it so.
        std::fs::write(igpu.0.join("device"), "0x7d55\n").unwrap();
        assert_eq!(
            intel_on_linux(std::slice::from_ref(&igpu), 32),
            Some(((Vendor::Intel, INTEL_XE.into(), Some(21)), true))
        );
        std::fs::remove_file(igpu.0.join("device")).unwrap();
        // Memory not known: none counted.
        assert_eq!(
            intel_on_linux(std::slice::from_ref(&igpu), 0),
            Some(((Vendor::Intel, INTEL_IGPU.into(), None), true))
        );
        assert_eq!(
            intel_on_linux(&[igpu, arc.clone()], 32),
            Some(((Vendor::Intel, INTEL_CARD.into(), None), false))
        );
        // A device whose folder cannot be read counts as nothing.
        assert_eq!(intel_on_linux(&[gone], 32), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Windows' DXGI: a card counts its own memory, the GPU in a processor what Windows lets
    /// it borrow; NVIDIA (nvidia-smi's) and others are not taken from it.
    #[test]
    fn windows_gpus_are_read_from_dxgi() {
        const GIB: u64 = 1 << 30;
        let a = |vendor, device, name: &str, own, shared| Adapter {
            vendor,
            device,
            name: name.into(),
            own,
            shared,
            uma: None,
        };
        let uhd = a(0x8086, 0x4680, "Intel(R) UHD Graphics 770", GIB / 8, 16 * GIB - 1);
        let radeon780 = a(0x1002, 0x15bf, "AMD Radeon 780M Graphics", 2 * GIB, 15 * GIB);
        let halo = a(0x1002, 0x1586, "AMD Radeon 8060S Graphics", 64 * GIB, 31 * GIB);
        let rx = a(0x1002, 0x744c, "AMD Radeon RX 7900 XTX", 24 * GIB, 31 * GIB);
        let rtx = a(0x10de, 0x2786, "NVIDIA GeForce RTX 4070", 12 * GIB, 16 * GIB);
        assert_eq!(
            gpu_in_dxgi(std::slice::from_ref(&uhd)),
            Some(((Vendor::Intel, uhd.name.clone(), Some(15)), true))
        );
        assert_eq!(
            gpu_in_dxgi(std::slice::from_ref(&radeon780)),
            Some(((Vendor::Amd, radeon780.name.clone(), Some(15)), true))
        );
        // A Ryzen AI Max with a large carve-out: still shared, counts the carve-out.
        assert_eq!(
            gpu_in_dxgi(std::slice::from_ref(&halo)),
            Some(((Vendor::Amd, halo.name.clone(), Some(64)), true))
        );
        // A card beside the processor's graphics is the one counted, with its own memory.
        assert_eq!(
            gpu_in_dxgi(&[uhd, rx]),
            Some(((Vendor::Amd, "AMD Radeon RX 7900 XTX".into(), Some(24)), false))
        );
        assert_eq!(gpu_in_dxgi(&[rtx]), None);
        // An old card with 2 GB of its own: D3D12 says it is no UMA adapter, so it counts its
        // own memory; a processor's graphics with 4 GB carved out say they are.
        let old = Adapter { uma: Some(false), ..a(0x1002, 0x6810, "AMD Radeon HD 7850", 2 * GIB, 8 * GIB) };
        assert_eq!(
            gpu_in_dxgi(std::slice::from_ref(&old)),
            Some(((Vendor::Amd, old.name.clone(), Some(2)), false))
        );
        let xe = Adapter { uma: Some(true), ..a(0x8086, 0x9a49, "Intel(R) Iris(R) Xe Graphics", 4 * GIB, 16 * GIB) };
        assert_eq!(
            gpu_in_dxgi(&[xe]),
            Some(((Vendor::Intel, "Intel(R) Iris(R) Xe Graphics".into(), Some(16)), true))
        );
    }

    #[test]
    fn a_mac_gpu_is_named_after_its_chip() {
        assert_eq!(apple_gpu("Apple M3 Pro\n"), "Apple M3 Pro GPU");
        assert_eq!(apple_gpu(""), "Apple silicon");
    }

    /// The graphics in an Intel processor of the Arc or Xe class get Ollama's Vulkan for the chat
    /// and vector models, with a chat model of no more than `IGPU_CHAT_GB`, and the hint to turn
    /// the graphics on in Ollama; older ones, or ones with little memory, keep the built-in
    /// model; none count as a GPU for code or for the fit of a file.
    #[test]
    fn intel_graphics_are_advised_for_chat_only_when_they_suit() {
        let m = Machine {
            gpu: Some((Vendor::Intel, "Intel(R) Arc(TM) Graphics".into(), Some(21))),
            npu: false,
            shared: true,
            ram: 32,
        };
        assert!(m.gpu_for_models() && m.igpu() && !m.gpu_for_big_models());
        let a = advise(&m, &[]);
        assert_eq!((a.server, a.embed.as_str(), a.chat.as_str()), (Some(Kind::Ollama), "bge-m3", "qwen3:8b"));
        assert!(a.why.contains("Arc(TM) Graphics"), "{}", a.why);
        let f = faster_with_ollama(&m, &[], "linux").expect("a hint");
        assert!(f.how.contains("OLLAMA_IGPU_ENABLE=1"), "{}", f.how);
        // An old one (UHD, or the constant name where the device id is not Xe class) keeps the
        // built-in model, with no hint and no server counted on the GPU.
        let old = Machine { gpu: Some((Vendor::Intel, INTEL_IGPU.into(), Some(21))), ..m.clone() };
        assert!(!old.gpu_for_models());
        let a = advise(&old, &[]);
        assert_eq!((a.server, a.embed.as_str()), (None, ""));
        assert_eq!(faster_with_ollama(&old, &[], "linux"), None);
        let uhd = Machine { gpu: Some((Vendor::Intel, "Intel(R) UHD Graphics 770".into(), Some(21))), ..m.clone() };
        assert_eq!(advise(&uhd, &[]).server, None);
        // Too little memory for the models: the built-in model, too.
        let small = Machine { gpu: Some((Vendor::Intel, INTEL_XE.into(), Some(3))), ram: 4, ..m.clone() };
        assert_eq!(advise(&small, &[]).server, None);
        assert_eq!(faster_with_ollama(&small, &[], "linux"), None);
        // 8 GB of memory is 5 GB for the graphics: qwen3:4b. Memory not known: allowed.
        let some = Machine { gpu: Some((Vendor::Intel, INTEL_XE.into(), Some(5))), ram: 8, ..m.clone() };
        assert_eq!(advise(&some, &[]).chat, "qwen3:4b");
        let unknown = Machine { gpu: Some((Vendor::Intel, INTEL_XE.into(), None)), ram: 0, ..m.clone() };
        assert_eq!(advise(&unknown, &[]).server, Some(Kind::Ollama));
        // An Intel card of its own: Vulkan, and no iGPU hint.
        let arc = Machine { gpu: Some((Vendor::Intel, INTEL_CARD.into(), Some(16))), shared: false, ..m.clone() };
        assert!(arc.gpu_for_big_models() && !arc.igpu());
        assert_eq!(advise(&arc, &[]).server, Some(Kind::Ollama));
        let f = faster_with_ollama(&arc, &[], "linux").expect("a hint");
        assert!(!f.how.contains("OLLAMA_IGPU_ENABLE"), "{}", f.how);
        // The code advice does not count the graphics in a processor.
        let look = Look { found: vec![ollama()], machine: m, gpu: vec![Some(true)] };
        let cfg = crate::config::SearchConfig::default();
        assert_eq!(code_advice_at(&cfg, &look, false).recommended, None);
    }

    /// The generation of the graphics in an Intel processor is told by the PCI device id.
    #[test]
    fn intel_graphics_of_the_xe_class_are_told_by_device_id() {
        for id in ["0x7d55", "0x9a49", "0x4680", "0xa780", "0x64a0", "0x4c8a", "0x7D55"] {
            assert_eq!(intel_igpu_name(Some(id)), INTEL_XE, "{id}");
        }
        for id in ["0x5916", "0x0412", "0x3e92", "0x8a52", "0x1912", "", "xyz", "0x7dé5"] {
            assert_eq!(intel_igpu_name(Some(id)), INTEL_IGPU, "{id}");
        }
        assert_eq!(intel_igpu_name(None), INTEL_IGPU);
        let l = "vgapci0@pci0:0:2:0:\tclass=0x030000 rev=0x08 hdr=0x00 vendor=0x8086 device=0x7d55 subvendor=0x17aa subdevice=0x2245\n";
        assert_eq!(card_in_pciconf(l, 48).map(|c| c.0.1), Some(INTEL_XE.to_string()));
    }

    /// The speed check on Ollama running the models on the processor, with the graphics in an
    /// Intel processor: names the graphics and says how to switch them on.
    #[test]
    fn the_speed_check_tells_an_igpu_how_to_be_used() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = c.read(&mut b);
            let body = r#"{"models":[{"name":"qwen3:8b","size_vram":0}]}"#;
            write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let mut f = ollama();
        f.url = url;
        let m = Machine {
            gpu: Some((Vendor::Intel, INTEL_XE.into(), Some(21))),
            npu: false,
            shared: true,
            ram: 32,
        };
        let said = speed_problem(&f, &m, "qwen3:8b").expect("a problem");
        assert!(said.contains("OLLAMA_IGPU_ENABLE=1") && said.contains("Intel Xe Graphics"), "{said}");
        t.join().unwrap();
    }

    /// A dedicated Radeon counts its VRAM; the Radeon in a Ryzen, with a small carve-out and
    /// no `board_info` or `pcie_bw`, counts what it borrows through GTT.
    #[test]
    fn amd_memory_is_read_from_sysfs() {
        let root = std::env::temp_dir().join(format!("coxswain-test-amd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dev = |name: &str, files: &[(&str, &str)]| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in files {
                std::fs::write(d.join(f), v).unwrap();
            }
            vec![(d, "0x1002".to_string())]
        };
        const GIB: u64 = 1 << 30;
        let card = dev(
            "card",
            &[
                ("mem_info_vram_total", &(16 * GIB).to_string()),
                ("mem_info_gtt_total", &(32 * GIB).to_string()),
                ("board_info", "type : cem\n"),
                ("pcie_bw", "0 0 128\n"),
                ("product_name", "AMD Radeon RX 7800 XT\n"),
            ],
        );
        let ryzen = dev(
            "apu",
            &[
                ("mem_info_vram_total", &GIB.to_string()),
                ("mem_info_gtt_total", &(88 * GIB).to_string()),
            ],
        );
        // A small card on a kernel with `board_info` keeps its VRAM.
        let small = dev(
            "small",
            &[
                ("mem_info_vram_total", &(2 * GIB).to_string()),
                ("mem_info_gtt_total", &(16 * GIB).to_string()),
                ("board_info", "type : cem\n"),
            ],
        );
        // A small card on a kernel before 6.7 (`pcie_bw` only) keeps its VRAM too.
        let old_small = dev(
            "old-small",
            &[
                ("mem_info_vram_total", &(2 * GIB).to_string()),
                ("mem_info_gtt_total", &(16 * GIB).to_string()),
                ("pcie_bw", "0 0 128\n"),
            ],
        );
        // An APU with a 4 GB carve-out, on any kernel: shared, counts its GTT.
        let big_carve = dev(
            "big-carve",
            &[
                ("mem_info_vram_total", &(4 * GIB).to_string()),
                ("mem_info_gtt_total", &(60 * GIB).to_string()),
            ],
        );
        // A Ryzen AI Max of 128 GB with 64 GB carved out (its device id, no `board_info` or
        // `pcie_bw`): shared, counts the larger of carve-out and GTT, not taken for a card.
        // Another device of that size is a card.
        let ai_max = dev(
            "ai-max",
            &[
                ("device", "0x1586\n"),
                ("mem_info_vram_total", &(64 * GIB).to_string()),
                ("mem_info_gtt_total", &(32 * GIB).to_string()),
            ],
        );
        let ai_max_small = dev(
            "ai-max-small",
            &[
                ("device", "0x1586\n"),
                ("mem_info_vram_total", &(16 * GIB).to_string()),
                ("mem_info_gtt_total", &(56 * GIB).to_string()),
            ],
        );
        let big_card = dev(
            "big-card",
            &[
                ("device", "0x744c\n"),
                ("mem_info_vram_total", &(24 * GIB).to_string()),
                ("mem_info_gtt_total", &(32 * GIB).to_string()),
            ],
        );
        // Before Linux 6.7, no `board_info` or `pcie_bw`: a Cezanne with 16 GB carved out is
        // still a Ryzen's Radeon, and an RX 6600 (8 GB, GTT above it) is still a card.
        let cezanne = dev(
            "cezanne",
            &[
                ("device", "0x1638\n"),
                ("mem_info_vram_total", &(16 * GIB).to_string()),
                ("mem_info_gtt_total", &(12 * GIB).to_string()),
            ],
        );
        let rx6600 = dev(
            "rx6600",
            &[
                ("device", "0x73ff\n"),
                ("mem_info_vram_total", &(8 * GIB).to_string()),
                ("mem_info_gtt_total", &(24 * GIB).to_string()),
            ],
        );
        // A desktop Ryzen's small Radeon listed before a card: the card.
        let both: Vec<_> = ryzen.iter().chain(&card).cloned().collect();
        let got = |d| amd_on_linux(d).map(|((_, n, gb), s)| (n, gb, s));
        assert_eq!(
            got(&both),
            Some(("AMD Radeon RX 7800 XT".into(), Some(16), false))
        );
        assert_eq!(
            got(&card),
            Some(("AMD Radeon RX 7800 XT".into(), Some(16), false))
        );
        assert_eq!(got(&ryzen), Some(("AMD Radeon".into(), Some(88), true)));
        assert_eq!(got(&small), Some(("AMD Radeon".into(), Some(2), false)));
        assert_eq!(got(&old_small), Some(("AMD Radeon".into(), Some(2), false)));
        let mixed: Vec<_> = ryzen.iter().chain(&old_small).cloned().collect();
        assert_eq!(got(&mixed), Some(("AMD Radeon".into(), Some(2), false)));
        assert_eq!(got(&big_carve), Some(("AMD Radeon".into(), Some(60), true)));
        assert_eq!(got(&ai_max), Some(("AMD Radeon".into(), Some(64), true)));
        assert_eq!(got(&ai_max_small), Some(("AMD Radeon".into(), Some(56), true)));
        assert_eq!(got(&big_card), Some(("AMD Radeon".into(), Some(24), false)));
        assert_eq!(got(&cezanne), Some(("AMD Radeon".into(), Some(16), true)));
        assert_eq!(got(&rx6600), Some(("AMD Radeon".into(), Some(8), false)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn amd_memory_is_read_from_lemonade() {
        let read = |j: &str| {
            let (g, s) = amd_in_lemonade(&serde_json::from_str(j).unwrap());
            (g.and_then(|g| g.2), s)
        };
        // Lemonade's own example: the Radeon 8060S in a Ryzen AI Max+ 395.
        assert_eq!(
            read(
                r#"{"integrated":true,"name":"Radeon 8060S Graphics","virtual_mem_gb":61.3,"vram_gb":0.5}"#
            ),
            (Some(61), true)
        );
        assert_eq!(
            read(
                r#"{"integrated":false,"name":"Radeon RX 7900 XTX","virtual_mem_gb":31.0,"vram_gb":24.0}"#
            ),
            (Some(24), false)
        );
    }

    #[test]
    fn nvidia_memory_is_read_from_nvidia_smi() {
        let read = |t| nvidia_in_smi(t, 120).map(|((_, n, gb), s)| (n, gb, s));
        assert_eq!(
            read("NVIDIA GeForce RTX 4070, 12282\n"),
            Some(("NVIDIA GeForce RTX 4070".into(), Some(12), false))
        );
        // GB10 and Jetson have no memory of their own: two thirds of the system's.
        assert_eq!(
            read("NVIDIA GB10, [N/A]\n"),
            Some(("NVIDIA GB10".into(), Some(80), true))
        );
        assert_eq!(read("Orin, [Not Supported]\n").map(|r| r.2), Some(true));
        assert_eq!(read(""), None);
        // Several GPUs: their memory added up; the name carries the count when all are alike.
        assert_eq!(
            read("GeForce RTX 3060, 12288\nGeForce RTX 3060, 12288\n"),
            Some(("GeForce RTX 3060 ×2".into(), Some(24), false))
        );
        assert_eq!(
            read("RTX 4090, 24564\nRTX 3060, [N/A]\n"),
            Some(("RTX 4090".into(), Some(24), false))
        );
        assert_eq!(
            read("RTX 4090, 24564\nRTX 3060, 12288\n"),
            Some(("RTX 4090".into(), Some(36), false))
        );
        assert_eq!(
            nvidia_in_smi("NVIDIA GB10, [N/A]", 0).map(|r| r.0.2),
            Some(None)
        );
    }

    #[test]
    fn advice_follows_the_hardware() {
        let nvidia = Machine {
            gpu: Some((Vendor::Nvidia, "RTX 4070".into(), Some(12))),
            npu: false,
            shared: false,
            ram: 32,
        };
        let some = [Found {
            kind: Kind::Ollama,
            url: "y".into(),
            engine: "ollama".into(),
            models: vec![],
        }];
        let a = advise(&nvidia, &some);
        assert_eq!(
            (a.server, a.embed.as_str(), a.chat.as_str()),
            (Some(Kind::Ollama), "bge-m3", "qwen3:8b")
        );
        assert!(a.why.contains("RTX 4070"), "{}", a.why);
        let ryzen = Machine {
            gpu: Some((Vendor::Amd, "Radeon 890M".into(), None)),
            npu: true,
            shared: false,
            ram: 64,
        };
        // FreeBSD has no Lemonade: every card goes to Ollama's Vulkan there.
        let amd = if cfg!(target_os = "freebsd") {
            Kind::Ollama
        } else {
            Kind::Lemonade
        };
        assert_eq!(advise(&ryzen, &some).server, Some(amd));
        let mac = Machine {
            gpu: Some((Vendor::Apple, "Apple silicon".into(), None)),
            npu: false,
            shared: false,
            ram: 36,
        };
        assert_eq!(
            (
                advise(&mac, &some).server,
                advise(&mac, &some).chat.as_str()
            ),
            (Some(Kind::Ollama), "qwen3:14b")
        );
        // A Mac with no server (no Ollama, no LM Studio): the built-in model, on its GPU.
        let alone = advise(&mac, &[]);
        assert_eq!(
            (alone.server, alone.embed.as_str()),
            (None, ""),
            "the built-in model"
        );
        assert!(
            alone.why.contains("Metal") && alone.why.contains("36"),
            "{}",
            alone.why
        );
        assert_eq!(best(&[], &alone).map(|f| f.kind), None);
        let cpu = advise(
            &Machine {
                ram: 16,
                ..Machine::default()
            },
            &[],
        );
        assert_eq!(
            (cpu.server, cpu.embed.as_str(), cpu.chat.as_str()),
            (None, "", "qwen3:4b"),
            "the built-in model"
        );
        let found = [
            Found {
                kind: Kind::LmStudio,
                url: "x".into(),
                engine: "openai".into(),
                models: vec![],
            },
            Found {
                kind: Kind::Ollama,
                url: "y".into(),
                engine: "ollama".into(),
                models: vec![],
            },
        ];
        assert_eq!(best(&found, &a).map(|f| f.kind), Some(Kind::Ollama));
    }

    /// Ollama that keeps a model off the graphics card is told so, with the fix.
    #[test]
    fn a_model_on_the_cpu_is_named() {
        let url = fake(vec![(
            "GET /api/ps",
            r#"{"models":[{"name":"qwen3:8b","size_vram":0}]}"#,
        )]);
        let f = Found {
            kind: Kind::Ollama,
            url,
            engine: "ollama".into(),
            models: vec![],
        };
        let gpu = Machine {
            gpu: Some((Vendor::Nvidia, "RTX 4070".into(), Some(12))),
            npu: false,
            shared: false,
            ram: 32,
        };
        let why = speed_problem(&f, &gpu, "qwen3:8b").unwrap();
        assert!(
            why.contains("qwen3:8b") && why.contains("RTX 4070"),
            "{why}"
        );
        assert_eq!(
            speed_problem(&f, &Machine::default(), "qwen3:8b"),
            None,
            "no GPU, nothing to say"
        );
        let ok = fake(vec![(
            "GET /api/ps",
            r#"{"models":[{"name":"qwen3:8b","size_vram":5000000000}]}"#,
        )]);
        assert_eq!(
            speed_problem(&Found { url: ok, ..f }, &gpu, "qwen3:8b"),
            None
        );
    }

    fn ollama() -> Found {
        let m = |name: &str, embed| Model {
            name: name.into(),
            embed,
            chat: !embed,
            params: None,
            context: None,
        };
        Found {
            kind: Kind::Ollama,
            url: crate::meaning::OLLAMA.into(),
            engine: "ollama".into(),
            models: vec![
                m("bge-m3:latest", true),
                m("llama3.2:3b", false),
                m("qwen3:8b", false),
            ],
        }
    }

    /// A model for code is recommended only where it runs well, per machine: on a card that
    /// holds it, never on one too small (the 8 GB card and qwen3-coder:30b) nor without a card;
    /// on a Mac by two thirds of its memory. Same as Ask otherwise, and a chosen one that is
    /// slow here is a poor choice with Same as Ask as the button.
    #[test]
    fn a_model_for_code_only_where_it_runs_well() {
        let with = |models: &[(&str, f64)]| {
            let mut f = ollama();
            f.models.extend(models.iter().map(|(n, p)| Model {
                name: n.to_string(),
                embed: false,
                chat: true,
                params: Some(*p),
                context: None,
            }));
            f
        };
        let card = |gb| Machine {
            gpu: Some((Vendor::Nvidia, "RTX 4070".into(), Some(gb))),
            npu: false,
            shared: false,
            ram: 32,
        };
        let cfg = crate::config::SearchConfig {
            ask_model: "qwen3:8b".into(),
            meaning: true,
            ..Default::default()
        };
        let look = |f: Found, m: Machine| Look {
            found: vec![f],
            machine: m,
            gpu: vec![Some(true)],
        };
        // An 8 GB card: the 30B coder does not fit; slow here, and none recommended.
        let small = look(with(&[("qwen3-coder:30b", 30.5)]), card(8));
        let a = code_advice_at(&cfg, &small, false);
        assert_eq!(
            (a.recommended.as_deref(), a.slow.as_slice()),
            (None, &["qwen3-coder:30b".to_string()][..])
        );
        assert!(
            a.why.contains("qwen3-coder:30b")
                && a.why.contains("19 GB")
                && a.why.contains("RTX 4070")
                && a.why.contains("8 GB"),
            "{}",
            a.why
        );
        // The list asks whether this machine has Metal: on a Mac the Mac's memory counts.
        if !crate::chat::metal(false) {
            let choices = code_choices(&cfg, Some(&small));
            let coder = choices
                .iter()
                .flat_map(|g| &g.models)
                .find(|m| m.value == "qwen3-coder:30b")
                .unwrap();
            assert!(coder.slow && !coder.recommended, "never preselected");
        }
        let chosen = crate::config::SearchConfig {
            ask_code_model: "qwen3-coder:30b".into(),
            ..cfg.clone()
        };
        let poor = poor_at(&chosen, &small, false);
        let p = poor
            .iter()
            .find(|p| p.changes.contains_key("ask_code_model"))
            .expect("a poor choice");
        assert_eq!(
            (p.changes["ask_code_model"].as_str(), p.tip),
            (Some(""), false)
        );
        // A 24 GB card holds it, but not beside qwen3:8b: recommended, and the swap said.
        let big = look(with(&[("qwen3-coder:30b", 30.5)]), card(24));
        let a = code_advice_at(&cfg, &big, false);
        assert_eq!(a.recommended.as_deref(), Some("qwen3-coder:30b"));
        assert!(
            a.why.contains("qwen3:8b") && a.why.contains("Ollama"),
            "{}",
            a.why
        );
        assert!(
            poor_at(
                &crate::config::SearchConfig {
                    ask_code_model: "qwen3-coder:30b".into(),
                    ..cfg.clone()
                },
                &big,
                false
            )
            .iter()
            .all(|p| !p.changes.contains_key("ask_code_model"))
        );
        let tip = poor_at(&cfg, &big, false)
            .into_iter()
            .find(|p| p.changes.contains_key("ask_code_model"))
            .expect("a tip while it is not set");
        assert!(tip.tip && tip.changes["ask_code_model"] == "qwen3-coder:30b");
        assert!(
            poor_at(&cfg, &small, false)
                .iter()
                .all(|p| !p.changes.contains_key("ask_code_model")),
            "no tip where it does not fit"
        );
        // A smaller coder that fits beside it on the 8 GB card is the one.
        let both = look(
            with(&[("qwen3-coder:30b", 30.5), ("qwen2.5-coder:1.5b", 1.5)]),
            card(8),
        );
        assert_eq!(
            code_advice_at(&cfg, &both, false).recommended.as_deref(),
            Some("qwen2.5-coder:1.5b")
        );
        // No card: none, and why.
        let cpu = Look {
            found: vec![with(&[("qwen3-coder:30b", 30.5)])],
            machine: Machine {
                ram: 64,
                ..Default::default()
            },
            gpu: vec![Some(false)],
        };
        let a = code_advice_at(&cfg, &cpu, false);
        assert_eq!(a.recommended, None);
        assert_eq!(a.why, crate::t!("setup.code_no_card"));
        // A Mac with 64 GB: two thirds hold the 30B coder; with 16 GB they do not.
        let mac = |ram| Look {
            found: vec![with(&[("qwen3-coder:30b", 30.5)])],
            machine: Machine {
                gpu: Some((Vendor::Apple, "Apple M3".into(), None)),
                npu: false,
                shared: false,
                ram,
            },
            gpu: vec![Some(true)],
        };
        assert_eq!(
            code_advice_at(&cfg, &mac(64), true).recommended.as_deref(),
            Some("qwen3-coder:30b")
        );
        assert_eq!(code_advice_at(&cfg, &mac(16), true).recommended, None);
        let a = code_advice_at(&cfg, &mac(16), true);
        assert!(
            a.why.contains("Apple M3") && a.why.contains("11 GB"),
            "{}",
            a.why
        );
        // A Ryzen whose Radeon borrows 88 GB holds it; with 12 GB it does not, and the line
        // says the memory is shared, not that the Radeon has 1 GB.
        let ryzen = |gb| Machine {
            gpu: Some((Vendor::Amd, "AMD Radeon 8060S".into(), Some(gb))),
            shared: true,
            ram: 128,
            ..Machine::default()
        };
        let roomy = look(with(&[("qwen3-coder:30b", 30.5)]), ryzen(88));
        assert_eq!(
            code_advice_at(&cfg, &roomy, false).recommended.as_deref(),
            Some("qwen3-coder:30b")
        );
        let tight = look(with(&[("qwen3-coder:30b", 30.5)]), ryzen(12));
        let a = code_advice_at(&cfg, &tight, false);
        assert_eq!(
            a.why,
            crate::t!("setup.code_too_large_shared", "model" => "qwen3-coder:30b", "gb" => "19", "gpu" => "AMD Radeon 8060S", "room" => "12")
        );
        // No model for code on the server: Same as Ask, said.
        let a = code_advice_at(&cfg, &look(ollama(), card(24)), false);
        assert!(
            a.recommended.is_none() && a.why.contains("qwen3-coder"),
            "{}",
            a.why
        );
    }

    /// The built-in chat model against what else answers: a server on the graphics card beats
    /// any built-in model on the processor; on a Mac's GPU the built-in one is a good choice;
    /// with no server, one too slow for the processor is told the smaller one that is quick.
    #[test]
    fn the_better_choice_for_ask() {
        use crate::chat::MODELS;
        let ollama = ollama();
        let (small, large) = (&MODELS[0], &MODELS[2]);
        let first = |m: &crate::chat::Model| {
            Some(match m.id.as_ref() {
                "qwen3-14b" => 110.0,
                "qwen3-4b" => 30.0,
                _ => 8.0,
            })
        };
        match better_ask(large, false, first, &[(&ollama, true)], "qwen3:8b") {
            Some(Better::Server { found, model, sure }) => assert_eq!(
                (found.kind, model.as_str(), sure),
                (Kind::Ollama, "qwen3:8b", true)
            ),
            _ => panic!("the server's model"),
        }
        assert!(
            matches!(better_ask(small, false, first, &[(&ollama, false)], ""), Some(Better::Server { model, .. }) if model == "qwen3:8b"),
            "a Qwen without a hint; even the quick small one loses"
        );
        assert!(
            better_ask(large, true, first, &[(&ollama, true)], "").is_none(),
            "a Mac's GPU: the server's 8B is no larger"
        );
        assert!(
            matches!(better_ask(large, false, first, &[], ""), Some(Better::Smaller(Some(m))) if m.id == "qwen3-1.7b")
        );
        assert!(
            better_ask(small, false, first, &[], "").is_none(),
            "quick enough"
        );
        assert!(
            better_ask(large, false, |_| None, &[], "").is_none(),
            "nothing said before the estimate"
        );
        assert!(
            matches!(
                better_ask(large, false, |_| Some(60.0), &[], ""),
                Some(Better::Smaller(None))
            ),
            "none is quick: a server, said in words"
        );
        assert_eq!(
            better_meaning(false, &[(&ollama, true)])
                .map(|(_, m, _)| m)
                .as_deref(),
            Some("bge-m3:latest")
        );
        assert!(
            better_meaning(true, &[(&ollama, true)]).is_some(),
            "bge-m3 beats e5 on Metal too"
        );
        let nomic = Found {
            models: vec![Model {
                name: "nomic-embed-text:latest".into(),
                embed: true,
                ..Default::default()
            }],
            ..ollama.clone()
        };
        assert!(
            better_meaning(true, &[(&nomic, true)]).is_none(),
            "on Metal, only a stronger one"
        );
    }

    /// A server whose models are on the processor does not count, nor any without a graphics
    /// card; one with nothing loaded counts when there is a card. What is said, and the button.
    #[test]
    fn a_poor_choice_is_said_with_the_better_one() {
        let lemonade = Found {
            kind: Kind::Lemonade,
            url: "http://localhost:13305/api/v1".into(),
            engine: "openai".into(),
            models: vec![Model {
                name: "Qwen3-8B-GGUF".into(),
                embed: false,
                chat: true,
                params: None,
                context: None,
            }],
        };
        let card = Machine {
            gpu: Some((Vendor::Nvidia, "RTX 4070".into(), Some(8))),
            npu: false,
            shared: false,
            ram: 32,
        };
        let look = Look {
            found: vec![ollama(), lemonade.clone()],
            machine: card.clone(),
            gpu: vec![Some(false), None],
        };
        assert_eq!(
            look.gpu_servers()
                .iter()
                .map(|(f, sure)| (f.kind, *sure))
                .collect::<Vec<_>>(),
            [(Kind::Lemonade, false)]
        );
        assert!(
            Look {
                found: vec![ollama()],
                machine: Machine::default(),
                gpu: vec![None]
            }
            .gpu_servers()
            .is_empty(),
            "no card"
        );
        let cfg = crate::config::SearchConfig {
            ask_model: "builtin:qwen3-14b".into(),
            meaning: true,
            ..Default::default()
        };
        // Lemonade is no server for Ask with the built-in vectors: Ollama here is.
        assert!(ask_servers(&cfg, &look).is_empty());
        let look = Look {
            gpu: vec![Some(true), None],
            ..look
        };
        let poor = poor_at(&cfg, &look, false);
        let ask = poor.iter().find(|p| p.ask).unwrap();
        assert!(
            ask.text.contains("Qwen3 14B")
                && ask.text.contains("qwen3:8b")
                && ask.text.contains("Ollama")
                && ask.text.contains("RTX 4070"),
            "{}",
            ask.text
        );
        assert_eq!(
            (ask.button.as_deref(), ask.changes["ask_model"].as_str()),
            (
                Some(crate::t!("settings.use_model", "model" => "qwen3:8b").as_str()),
                Some("qwen3:8b")
            )
        );
        let meaning = poor.iter().find(|p| !p.ask).unwrap();
        assert_eq!(
            (
                meaning.changes["meaning_engine"].as_str(),
                meaning.changes["meaning_model"].as_str()
            ),
            (Some("ollama"), Some("bge-m3:latest"))
        );
        if !cfg!(target_os = "macos") {
            assert_eq!(recommend_ask(&cfg, Some(&look)), "qwen3:8b");
        }
        assert!(
            recommend_ask(&cfg, None).starts_with(crate::chat::PREFIX),
            "before the servers are asked: built in"
        );
        // A server's model for Ask: nothing to say about it.
        let cfg = crate::config::SearchConfig {
            ask_model: "qwen3:8b".into(),
            ..cfg
        };
        assert!(poor_at(&cfg, &look, false).iter().all(|p| !p.ask));
    }

    /// A built-in model too large for the processor, a graphics card and no server: the tip that
    /// Ollama would use the card is there beside the slow model, in Settings and in Find.
    #[test]
    fn the_ollama_tip_is_not_hidden_by_a_slow_model() {
        let cfg = crate::config::SearchConfig {
            ask_model: "builtin:qwen3-14b".into(),
            meaning: true,
            text: true,
            ..Default::default()
        };
        let slow = Poor { ask: true, text: "slow".into(), short: "slow".into(), ..Default::default() };
        let tip = Poor { ask: true, tip: true, id: Some(format!("{OLLAMA_TIP}RTX 4070")), ..slow.clone() };
        let both = [slow, Poor { silenced: true, ..tip.clone() }];
        let lines = crate::settings::status(&cfg, &Default::default(), true, &both, &crate::preview_tools::default_images());
        let ask = lines.iter().find(|l| l.part == crate::settings::Part::Ask).unwrap();
        assert_eq!(ask.poor, both, "Settings: every one, a silenced tip too");
        // Ask cannot be asked (no meaning): a tip is still listed, so it can be shown again.
        let off = crate::config::SearchConfig { meaning: false, ..cfg };
        let lines = crate::settings::status(&off, &Default::default(), true, &both, &crate::preview_tools::default_images());
        assert_eq!(lines.iter().find(|l| l.part == crate::settings::Part::Ask).unwrap().poor, both[1..]);
    }

    /// Dismissed before the update, under the one id all of Ask's lines had: a tip stays away,
    /// and Show again brings it back. The Ollama tip had an id of its own.
    #[test]
    fn tips_dismissed_under_their_old_ids_stay_dismissed() {
        let tip = |ask, id: &str| Poor { ask, tip: true, id: Some(id.into()), ..Default::default() };
        let tips = [tip(true, "tip:code:m"), tip(false, "tip:meaning-metal:m"), tip(true, "tip:ollama:A")];
        let mut st = crate::state::AppState { notices_dismissed: vec!["poor-ask:qwen3:8b".into(), "poor-meaning".into()], ..Default::default() };
        let silenced = |st: &crate::state::AppState, model: &str| {
            let mut t = tips.clone();
            mark_silenced(&mut t, model, &st.notices_dismissed);
            t.map(|p| (p.id.unwrap(), p.silenced))
        };
        assert_eq!(silenced(&st, "qwen3:8b").map(|t| t.1), [true, true, false]);
        assert_eq!(silenced(&st, "another").map(|t| t.1), [false, true, false], "it was about one model");
        for (id, off) in silenced(&st, "qwen3:8b") {
            if off {
                crate::notices::unsilence(&mut st, &id);
            }
        }
        assert_eq!(silenced(&st, "qwen3:8b").map(|t| t.1), [false; 3]);
        crate::notices::dismiss(&mut st, "tip:code:m");
        assert_eq!(silenced(&st, "qwen3:8b").map(|t| t.1), [true, false, false]);
    }

    /// Sizes from names: the weights, and those each word goes through in a mixture of experts.
    #[test]
    fn sizes_are_read_from_names() {
        assert_eq!(size("qwen3:30b-a3b"), (Some(30.0), Some(3.0)));
        assert_eq!(
            size("mlx-community/Qwen3-30B-A3B-4bit"),
            (Some(30.0), Some(3.0))
        );
        assert_eq!(size("qwen3-1.7b"), (Some(1.7), None));
        assert_eq!(size("llama3.2:latest"), (None, None));
        assert_eq!(billions("567.75M"), Some(0.56775));
    }

    /// Ask's context against what the server's model takes: a line and a value to use when the
    /// model takes twice as much, or less than Ask gives; nothing when it fits, is unknown or
    /// the model is built in.
    #[test]
    fn ask_context_is_advised_from_the_model() {
        let m = |name: &str, context| Model {
            name: name.into(),
            embed: false,
            chat: true,
            params: None,
            context,
        };
        let look = |models| Look {
            found: vec![Found { models, ..ollama() }],
            machine: Machine::default(),
            gpu: vec![Some(true)],
        };
        let cfg = |model: &str, ask_context| crate::config::SearchConfig {
            ask_model: model.into(),
            ask_context,
            ..Default::default()
        };
        let a = context_advice(
            &cfg("qwen3:8b", 8192),
            Some(&look(vec![m("qwen3:8b", Some(40_960))])),
        );
        assert_eq!(a.suggest, Some(32_768));
        assert!(
            a.why.contains("qwen3:8b") && a.why.contains("40960") && a.why.contains("8192"),
            "{}",
            a.why
        );
        let a = context_advice(
            &cfg("qwen3:8b", 16_384),
            Some(&look(vec![m("qwen3:8b", Some(4096))])),
        );
        assert_eq!((a.suggest, a.why.is_empty()), (Some(4096), false));
        assert_eq!(
            context_advice(
                &cfg("qwen3:8b", 8192),
                Some(&look(vec![m("qwen3:8b", Some(12_000))]))
            ),
            ContextAdvice::default(),
            "fits"
        );
        assert_eq!(
            context_advice(
                &cfg("qwen3:8b", 8192),
                Some(&look(vec![m("qwen3:8b", None)]))
            ),
            ContextAdvice::default(),
            "unknown"
        );
        assert_eq!(
            context_advice(
                &cfg("builtin:qwen3-4b", 8192),
                Some(&look(vec![m("qwen3:8b", Some(40_960))]))
            ),
            ContextAdvice::default(),
            "built in"
        );
        assert_eq!(
            context_advice(&cfg("qwen3:8b", 8192), None),
            ContextAdvice::default(),
            "no look yet"
        );
        // Already as much as it is given by default, or more: no line that would keep or
        // lower it.
        for now in [32_768, 65_536] {
            assert_eq!(
                context_advice(
                    &cfg("llama3.1:8b", now),
                    Some(&look(vec![m("llama3.1:8b", Some(131_072))]))
                ),
                ContextAdvice::default(),
                "{now}"
            );
        }
        // A model that takes less than the least Ask gives: nothing to change to.
        assert_eq!(
            context_advice(
                &cfg("tiny", 4096),
                Some(&look(vec![m("tiny", Some(1500))]))
            ),
            ContextAdvice::default(),
            "under 2048"
        );
        assert_eq!(
            ctx_of(&serde_json::json!({ "max_context_window": 40960 })),
            Some(40960)
        );
        assert_eq!(
            ctx_of(&serde_json::json!({ "meta": { "n_ctx_train": 32768 } })),
            Some(32768)
        );
    }

    #[test]
    fn a_mac_with_memory_and_no_server_is_told_of_mlx() {
        let mac = |ram| Machine { gpu: Some((Vendor::Apple, "Apple M3".into(), None)), shared: true, ram, ..Default::default() };
        assert_eq!(mlx_tip(&mac(64), &[], true), Some(64));
        assert_eq!(mlx_tip(&mac(16), &[], true), None, "too little memory");
        assert_eq!(mlx_tip(&mac(64), &[], false), None, "the processor only");
        let found = Found { kind: Kind::Ollama, url: String::new(), engine: "ollama".into(), models: vec![] };
        assert_eq!(mlx_tip(&mac(64), &[found], true), None, "a server answers");
        let card = Machine { gpu: Some((Vendor::Nvidia, "RTX".into(), Some(12))), ram: 64, ..Default::default() };
        assert_eq!(mlx_tip(&card, &[], true), None);
    }

    #[test]
    fn strata_and_basalt_are_named_where_they_say_so() {
        let j = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();
        let none = j(r#"{"data":[{"id":"qwen3-8b"}]}"#);
        assert_eq!(named_in(&j(r#"{"model_alias":"Basalt"}"#), &none), Some(Kind::Basalt));
        assert_eq!(named_in(&j("{}"), &j(r#"{"data":[{"id":"m","owned_by":"strata"}]}"#)), Some(Kind::Strata));
        // A llama.cpp whose model path or template says strata stays llama.cpp.
        let props = j(r#"{"model_path":"/home/u/strata/x.gguf","chat_template":"basalt","build_info":"b4567"}"#);
        assert_eq!(named_in(&props, &none), None);
    }

    /// On a Mac's GPU the built-in models are a good choice: a server there only says a tip,
    /// when it has a larger chat model or a stronger embedding model; one with smaller models,
    /// or none, says nothing.
    #[test]
    fn on_metal_a_larger_server_model_is_a_tip() {
        let mac = Machine {
            gpu: Some((Vendor::Apple, "Apple silicon".into(), None)),
            npu: false,
            shared: false,
            ram: 36,
        };
        let m = |name: &str, embed, params| Model {
            name: name.into(),
            embed,
            chat: !embed,
            params,
            context: None,
        };
        let cfg = crate::config::SearchConfig {
            ask_model: "builtin:qwen3-14b".into(),
            meaning: true,
            ..Default::default()
        };
        // No server: the built-in models, and only the tip that a server with MLX takes larger ones.
        let none = poor_at(
                &cfg,
                &Look {
                    found: vec![],
                    machine: mac.clone(),
                    gpu: vec![]
                },
                true
            );
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].id.as_deref(), Some(MLX_TIP));
        assert!(none[0].tip && none[0].button.is_none() && none[0].text.contains("36 GB"));

        // Ollama on Metal with a mixture of experts and bge-m3.
        let ollama = Found {
            models: vec![
                m("qwen3:8b", false, Some(8.2)),
                m("qwen3:30b-a3b", false, Some(30.5)),
                m("bge-m3:latest", true, Some(0.567)),
            ],
            ..ollama()
        };
        let poor = poor_at(
            &cfg,
            &Look {
                found: vec![ollama.clone()],
                machine: mac.clone(),
                gpu: vec![Some(true)],
            },
            true,
        );
        let ask = poor.iter().find(|p| p.ask).unwrap();
        assert!(
            ask.tip
                && ask.text.contains("qwen3:30b-a3b")
                && ask.text.contains("Ollama")
                && ask.text.contains("Metal"),
            "{ask:?}"
        );
        assert_eq!(
            ask.text,
            crate::t!("ask.tip_metal_quicker", "model" => "qwen3:30b-a3b", "server" => "Ollama", "builtin" => "Qwen3 14B")
        );
        assert_eq!(ask.changes["ask_model"].as_str(), Some("qwen3:30b-a3b"));
        let meaning = poor.iter().find(|p| !p.ask).unwrap();
        assert!(
            meaning.tip && meaning.changes["meaning_model"] == "bge-m3:latest",
            "{meaning:?}"
        );
        // A larger dense model is larger, not quicker.
        let dense = Found {
            models: vec![m("qwen3:32b", false, None)],
            ..ollama.clone()
        };
        assert!(matches!(
            better_ask(
                &crate::chat::MODELS[2],
                true,
                |_| None,
                &[(&dense, true)],
                ""
            ),
            Some(Better::Metal { quicker: false, .. })
        ));
        // LM Studio with MLX models: Ask uses it once it makes the vectors.
        let lms = Found {
            kind: Kind::LmStudio,
            url: "http://localhost:1234/v1".into(),
            engine: "openai".into(),
            models: vec![
                m("qwen3-30b-a3b-mlx", false, None),
                m("text-embedding-qwen3-embedding-0.6b", true, None),
            ],
        };
        let look = Look {
            found: vec![lms],
            machine: mac.clone(),
            gpu: vec![None],
        };
        let poor = poor_at(&cfg, &look, true);
        assert_eq!(
            poor.iter().map(|p| (p.ask, p.tip)).collect::<Vec<_>>(),
            [(false, true)],
            "built-in vectors: Ask stays with Ollama here"
        );
        assert_eq!(
            poor[0].changes["meaning_model"],
            "text-embedding-qwen3-embedding-0.6b"
        );
        let on_lms = crate::config::SearchConfig {
            meaning_engine: "openai".into(),
            meaning_url: "http://localhost:1234/v1".into(),
            ..cfg.clone()
        };
        let ask = poor_at(&on_lms, &look, true)
            .into_iter()
            .find(|p| p.ask)
            .unwrap();
        assert!(
            ask.tip
                && ask.changes["ask_model"] == "qwen3-30b-a3b-mlx"
                && ask.text.contains("LM Studio"),
            "{ask:?}"
        );
        // A server whose models are smaller and weaker than the built-in ones: nothing.
        let small = Found {
            models: vec![
                m("qwen3:8b", false, Some(8.2)),
                m("nomic-embed-text:latest", true, Some(0.137)),
            ],
            ..ollama
        };
        assert!(
            poor_at(
                &cfg,
                &Look {
                    found: vec![small],
                    machine: mac,
                    gpu: vec![Some(true)]
                },
                true
            )
            .is_empty()
        );
    }

    /// What this machine has: `cargo test -p coxswain-core setup -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_this_machine() {
        let found = probe();
        let m = machine(&found);
        println!("{m:?}\n{:?}", advise(&m, &found));
        for f in &found {
            println!("{} {} {:?}", f.kind.name(), f.url, f.models);
        }
    }

    /// A model Ollama sends on to its cloud is never listed or chosen by the setup guide, by its
    /// name or by its listing.
    #[test]
    fn a_cloud_model_is_never_offered() {
        let tags = serde_json::json!({"models": [
            {"name": "qwen3-coder:480b-cloud", "remote_model": "qwen3-coder:480b", "remote_host": "https://ollama.com:443"},
            {"name": "mine:latest", "remote_host": "https://ollama.com:443"},
            {"name": "gemma4:cloud"},
            {"name": "llama3:8b", "details": {"parameter_size": "8B"}}
        ]});
        let names: Vec<_> = runs_here(&tags).iter().map(|m| m["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["llama3:8b"]);
    }
}
