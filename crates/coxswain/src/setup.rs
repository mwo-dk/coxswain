//! `coxswain --setup-search`: the guided setup of search inside files, by meaning and Ask, as
//! the desktop app's *Set up…* does it, asked step by step on the command line. Every step can
//! be skipped, and nothing is downloaded without a yes.

use coxswain_core::config::{Config, SearchConfig};
use coxswain_core::helper::Client;
use coxswain_core::chat;
use coxswain_core::meaning::{self, Progress};
use coxswain_core::setup::{self, Found, Kind};
use coxswain_core::t;
use std::io::Write;

fn line() -> String {
    let mut s = String::new();
    let _ = std::io::stdin().read_line(&mut s);
    s.trim().to_string()
}

/// Asks before the built-in model the settings name is downloaded, with that model's size and
/// not the default's; no when it cannot be downloaded, saying why.
fn yes_download(cfg: &SearchConfig, default_size: u64) -> bool {
    let named = cfg.meaning_builtin.trim();
    if named.is_empty() {
        return yes(&t!("setup.download_builtin", "host" => meaning::hub_host_of(cfg), "size" => format!("{} MB", default_size >> 20)));
    }
    match coxswain_core::hub_models::embedding_again_notice(named) {
        Ok(notice) => notice.is_none_or(|n| yes(&n)),
        Err(e) => {
            eprintln!("coxswain: {e}");
            false
        }
    }
}

/// A question with `[y/N]`: only a yes is one.
pub(crate) fn yes(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    matches!(line().as_str(), "y" | "Y" | "j" | "J")
}

/// One of `items` by its number; Enter takes `default`, `s` (or nothing to choose) skips.
fn choose(items: &[String], default: usize) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    for (i, it) in items.iter().enumerate() {
        println!("  {}{} {it}", i + 1, if i == default { "*" } else { " " });
    }
    loop {
        print!("{} ", t!("setup.tui_choose", "default" => default + 1));
        let _ = std::io::stdout().flush();
        match line().as_str() {
            "" => return Some(default),
            "s" | "S" => return None,
            n => match n.parse::<usize>() {
                Ok(n) if (1..=items.len()).contains(&n) => return Some(n - 1),
                _ => {}
            },
        }
    }
}

fn save(key: &str, value: &str) {
    if let Err(e) = Config::save_value(&["search", key], value.into()) {
        eprintln!("coxswain: {e}");
    }
}

fn turn_on(key: &str) {
    if let Err(e) = Config::save_value(&["search", key], true.into()) {
        eprintln!("coxswain: {e}");
    }
}

fn search() -> SearchConfig {
    Config::load_search()
}

/// Run `work` while a progress line shows how far `p` is.
fn with_progress(p: &std::sync::Arc<Progress>, work: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let q = p.clone();
    let shown = std::thread::spawn(move || {
        while !q.cancel.load(Ordering::Relaxed) {
            let (done, total) = (q.done.load(Ordering::Relaxed), q.total.load(Ordering::Relaxed));
            if let Some(percent) = (done * 100).checked_div(total) {
                eprint!("\r{}", t!("setup.downloading", "percent" => percent));
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        eprintln!();
    });
    let done = work();
    p.cancel.store(true, Ordering::Relaxed);
    let _ = shown.join();
    done
}

fn heading(text: String) {
    println!("\n\x1b[1m{text}\x1b[0m");
}

/// What a change means for the vectors, asked when it means something: whether to make it.
fn confirm(change: &dyn Fn(&mut SearchConfig)) -> bool {
    let old = search();
    let mut new = old.clone();
    change(&mut new);
    !meaning::may_ask(&old, &new) || meaning::change_notice(&old, &new, coxswain_core::helper::vectors_kept()).is_none_or(|c| yes(&c.why))
}

pub fn run() {
    heading(t!("setup.title"));
    println!("{}", t!("setup.intro"));

    // 1. Search inside files.
    // Step 4's probe, started now, before the helper starts reading and keeps the processor busy.
    let _ = chat::estimate(&chat::MODELS[0], search().meaning_device == "cpu", false);
    heading(t!("setup.step_text"));
    println!("{}", t!("setup.text_hint"));
    if search().text {
        println!("{}", t!("setup.on"));
    } else if yes(&t!("setup.turn_on")) && confirm(&|c| c.text = true) {
        turn_on("text");
    }

    // 2. Where the vectors come from.
    heading(t!("setup.step_server"));
    println!("{}\n{}", t!("setup.server_hint"), t!("setup.looking"));
    let mut found = setup::probe();
    let machine = setup::machine(&found);
    let advice = setup::advise(&machine, &found);
    let gpu = machine.gpu.as_ref().map_or_else(|| t!("setup.no_gpu"), |(_, name, vram)| vram.map_or(name.clone(), |v| format!("{name} ({v} GB)")));
    println!("{}", t!("setup.machine", "what" => if machine.npu { format!("{gpu} + NPU") } else { gpu }, "ram" => machine.ram));
    println!("{}", advice.why);
    // A graphics card and no server: a local Ollama would use the card, and how to get it.
    if let Some(faster) = &advice.faster {
        println!("{}{}", faster.text, faster.how);
    } else if found.is_empty() {
        println!("{}", t!("setup.none_found"));
    }
    let best = setup::best(&found, &advice).map(|b| b.url.clone());
    let describe = |f: &Found| {
        let n = |want: fn(&setup::Model) -> bool| f.models.iter().filter(|m| want(m)).count();
        let mut s = t!("setup.found", "server" => f.kind.name(), "url" => f.url.as_str(), "embed" => n(|m| m.embed), "chat" => n(|m| m.chat));
        if Some(&f.url) == best.as_ref() {
            s.push_str(&format!(" [{}]", t!("setup.recommended")));
        }
        s
    };
    let mut items: Vec<String> = found.iter().map(describe).collect();
    let builtin_size = meaning::size();
    let now = search();
    let runs = Client::start(&now).status_now().meaning_runs.filter(|_| now.meaning && now.meaning_engine == "builtin");
    items.push(t!("setup.builtin", "size" => format!("{} MB", builtin_size >> 20), "where" => setup::builtin_runs(&now, runs.as_ref())) + &if advice.server.is_none() || found.is_empty() { format!(" [{}]", t!("setup.recommended")) } else { String::new() });
    items.push(t!("setup.other"));
    let default = found.iter().position(|f| Some(&f.url) == best.as_ref()).unwrap_or(found.len());
    let mut server: Option<Found> = None;
    let mut builtin = false;
    match choose(&items, default) {
        Some(i) if i < found.len() => server = Some(found[i].clone()),
        Some(i) if i == found.len() => builtin = true,
        Some(_) => {
            println!("{}", t!("setup.other_hint"));
            print!("{} ", t!("setup.tui_url"));
            let _ = std::io::stdout().flush();
            let url = line();
            match setup::probe_url(&url, &search()) {
                Some(f) => {
                    println!("{}", describe(&f));
                    println!("{}", t!("settings.meaning_remote", "host" => f.url.as_str()));
                    found.push(f.clone());
                    server = Some(f);
                }
                None => println!("{}", t!("setup.nobody", "url" => url)),
            }
        }
        None => {}
    }

    // 3. The model for the vectors.
    heading(t!("setup.step_embed"));
    if builtin {
        println!("{}", t!("setup.builtin_hint"));
        if confirm(&|c| c.meaning_engine = "builtin".into()) && (meaning::installed_for(&search()) || yes_download(&search(), builtin_size)) {
            let p = std::sync::Arc::new(Progress::default());
            match with_progress(&p, || if meaning::installed_for(&search()) { Ok(()) } else { meaning::download_for(&search(), &p).map_err(|e| e.to_string()) }) {
                Ok(()) => {
                    save("meaning_engine", "builtin");
                    turn_on("meaning");
                    turn_on("text");
                    println!("{}", t!("setup.builtin_on"));
                }
                Err(e) => eprintln!("coxswain: {e}"),
            }
        }
    } else if let Some(f) = &server {
        let suggest = f.models.iter().find(|m| m.embed && (m.name.contains("bge-m3") || m.name.contains("nomic"))).map(|m| m.name.clone()).unwrap_or_else(|| if f.kind == Kind::Ollama { "bge-m3".into() } else { advice.embed.clone() });
        println!("{}", t!("setup.embed_hint", "model" => suggest.as_str()));
        let mut models: Vec<String> = f.models.iter().filter(|m| m.embed).map(|m| m.name.clone()).collect();
        if !suggest.is_empty() && !models.iter().any(|m| m.starts_with(&suggest)) && yes(&t!("setup.pull", "model" => suggest.as_str())) {
            let p = std::sync::Arc::new(Progress::default());
            match with_progress(&p, || setup::pull(f, &suggest, &p)) {
                Ok(()) => models.push(suggest.clone()),
                Err(e) => eprintln!("coxswain: {e}"),
            }
        }
        let default = models.iter().position(|m| m.starts_with(&suggest)).unwrap_or(0);
        if let Some(i) = choose(&models, default) {
            let model = models[i].clone();
            if confirm(&|c| (c.text, c.meaning, c.meaning_engine, c.meaning_url, c.meaning_model) = (true, true, f.engine.clone(), f.url.clone(), model.clone())) {
                save("meaning_engine", f.engine.as_str());
                save("meaning_url", f.url.as_str());
                save("meaning_model", model.as_str());
                turn_on("meaning");
                turn_on("text");
            }
        }
    }

    // 4. Ask: the built-in chat model, or one on that server (Ollama here with the built-in
    // model for the vectors).
    heading(t!("setup.step_ask"));
    let ask_server = if search().ask_url.is_empty() { server.clone().or_else(|| found.iter().find(|f| f.kind == Kind::Ollama).cloned()) } else { setup::ask_found(&search()) };
    let mut asked = false;
    println!("{}", t!("setup.ask_builtin_hint"));
    // On a processor only when it is quick enough here: the probe says (under a second).
    let cpu_only = search().meaning_device == "cpu";
    // What runs on the graphics card: a server's model there beats any built-in one on the
    // processor, and is the one recommended and preselected.
    let look = setup::Look { gpu: found.iter().map(|f| setup::on_gpu(f, &machine)).collect(), found: found.clone(), machine: machine.clone() };
    let recommended = setup::recommend_ask(&search(), Some(&look));
    let quicker = !setup::ask_servers(&search(), &look).is_empty();
    let builtin_models: Vec<&chat::Model> = chat::fitting(machine.ram).collect();
    let mark = |s: &mut String, value: &str, slow: bool| {
        if value == recommended && !slow {
            s.push_str(&format!(" [{}]", t!("setup.recommended")));
        }
        if slow {
            s.push_str(&format!(" [{}]", t!("settings.ask_slow_here")));
        }
    };
    let builtin_items: Vec<String> = builtin_models
        .iter()
        .map(|&m| {
            let mut s = t!("setup.ask_builtin", "model" => m.name, "size" => coxswain_core::settings::human(m.size()), "where" => setup::builtin_runs(&search(), None));
            let e = chat::estimate(m, cpu_only, true);
            // Quick on a Mac's GPU, unless set to the processor (as `chat::metal` says).
            let metal = cfg!(target_os = "macos") && !cpu_only;
            mark(&mut s, &m.key(), !metal && (quicker || e.is_some_and(|e| e.first >= chat::QUICK)));
            if let Some(e) = e {
                s.push_str(&format!("\n      {}", e.text()));
            }
            s
        })
        .collect();
    let mut models: Vec<String> = vec![];
    let mut suggest = String::new();
    if let Some(f) = &ask_server {
        suggest = if matches!(f.kind, Kind::Ollama | Kind::Lemonade) { advice.chat.clone() } else { String::new() };
        println!("{}", t!("setup.ask_hint", "model" => if suggest.is_empty() { "qwen3:8b" } else { suggest.as_str() }));
        models = f.models.iter().filter(|m| m.chat).map(|m| m.name.clone()).collect();
        if !suggest.is_empty() && !models.iter().any(|m| m.starts_with(&suggest)) && yes(&t!("setup.pull", "model" => suggest.as_str())) {
            let p = std::sync::Arc::new(Progress::default());
            match with_progress(&p, || setup::pull(f, &suggest, &p)) {
                Ok(()) => models.push(suggest.clone()),
                Err(e) => eprintln!("coxswain: {e}"),
            }
        }
    }
    // First the server's, each with where it runs: "qwen3:8b (On Ollama at localhost:11434 ·
    // on the graphics card (RTX 4070))", then the built-in ones.
    let place = setup::ask_choices(&search(), Some(&look)).into_iter().find(|g| g.server).map(|g| g.label).filter(|_| ask_server.is_some());
    let mut items: Vec<String> = models
        .iter()
        .map(|m| {
            let mut s = place.as_ref().map_or_else(|| m.clone(), |p| format!("{m} ({p})"));
            mark(&mut s, m, false);
            s
        })
        .collect();
    items.extend(builtin_items);
    // Last: skip Ask, never the default. The default: Ask's model as it is set, else the
    // server's suggestion or first chat model, else the built-in one for this machine.
    items.push(t!("setup.ask_off"));
    let servers = models.len();
    let off = items.len() - 1;
    let now = search().ask_model;
    let at = |value: &str| models.iter().position(|m| !value.is_empty() && *m == value).or_else(|| builtin_models.iter().position(|m| m.key() == value).map(|i| servers + i));
    // The model set stays the default, unless it is a poor choice here (a tip, on a Mac's GPU,
    // too): then the recommended one.
    let poor = setup::poor_in(&search(), &look).iter().any(|p| p.ask);
    let set = at(&now).filter(|_| !poor);
    let builtin = at(&recommended).unwrap_or(servers);
    let default = set.or(at(&recommended)).or_else(|| models.iter().position(|m| !suggest.is_empty() && m.starts_with(&suggest))).or((!models.is_empty()).then_some(0)).unwrap_or(builtin);
    let chosen = match choose(&items, default) {
        Some(i) if i == off => {
            save("ask_model", "");
            None
        }
        Some(i) if i >= servers => {
            let m = builtin_models[i - servers];
            let p = std::sync::Arc::new(Progress::default());
            let ready = m.installed() || (yes(&t!("setup.download_chat", "host" => meaning::hub_host_of(&search()), "model" => m.name, "size" => coxswain_core::settings::human(m.size()))) && with_progress(&p, || m.download(&p).map_err(|e| e.to_string())).inspect_err(|e| eprintln!("coxswain: {e}")).is_ok());
            ready.then(|| m.key())
        }
        Some(i) => Some(models[i].clone()),
        None => None,
    };
    if let Some(model) = chosen {
        save("ask_model", &model);
        println!("{}", t!("dialogs.ask_waiting", "model" => chat::shown(&model)));
        match setup::try_ask(&search()) {
            Ok(d) => {
                println!("{}", t!("setup.try_done", "seconds" => format!("{:.1}", d.as_secs_f64())));
                asked = true;
            }
            Err(e) => eprintln!("coxswain: {e}"),
        }
    }

    // 5. Speed.
    heading(t!("setup.step_speed"));
    if chat::of(&search().ask_model).is_some() {
        println!("{}", t!("setup.speed_builtin", "where" => setup::builtin_runs(&search(), None)));
    } else if !machine.gpu_for_models() && !machine.npu {
        println!("{}", t!("setup.speed_no_gpu"));
    } else if let (true, Some(f), None) = (asked, &ask_server, chat::of(&search().ask_model)) {
        match setup::speed_problem(f, &machine, &search().ask_model) {
            Some(why) => println!("{why}"),
            None => println!("{}", t!("setup.speed_ok")),
        }
    } else {
        println!("{}", t!("setup.speed_hint"));
    }

    // 6. Keep reading in the background.
    heading(t!("setup.step_service"));
    println!("{}", t!("setup.service_hint"));
    if coxswain_core::service::installed() {
        println!("{}", t!("setup.on"));
    } else if yes(&t!("setup.service_on"))
        && let Err(e) = coxswain_core::tools::this_app().and_then(|exe| coxswain_core::service::install(&exe))
    {
        eprintln!("coxswain: {e}");
    }
    println!("\n{}: {}", t!("setting.search_background"), t!("setting.search_background.hint"));
    let modes = coxswain_core::gentle::Background::ALL;
    let labels = modes.map(|(id, _)| t!(&format!("settings.background.{id}")));
    let now = modes.iter().position(|(_, b)| *b == coxswain_core::gentle::Background::of(&search())).unwrap_or(0);
    if let Some(i) = choose(&labels, now).filter(|i| *i != now) {
        save("background", modes[i].0);
    }

    // 7. What is set.
    heading(t!("setup.step_done"));
    let s = search();
    let on = |b: bool| if b { t!("setup.on") } else { t!("setup.off") };
    let meaning_now = if !s.meaning { t!("setup.off") } else if s.meaning_engine == "builtin" { t!("setup.builtin_short") } else { format!("{} · {}", s.meaning_model, if s.meaning_url.is_empty() { meaning::OLLAMA } else { &s.meaning_url }) };
    println!("{}", t!("setup.sum_text", "state" => on(s.text)));
    println!("{}", t!("setup.sum_meaning", "state" => meaning_now));
    println!("{}", t!("setup.sum_ask", "state" => if s.ask_model.is_empty() { t!("setup.off") } else { chat::shown(&s.ask_model) }));
    println!("{}", t!("setup.sum_service", "state" => on(coxswain_core::service::installed())));
    println!("{}: {}", t!("setting.search_background"), labels[modes.iter().position(|(_, b)| *b == coxswain_core::gentle::Background::of(&s)).unwrap_or(0)]);
    Client::start(&s).restart_now();
}
