//! The sealed views' self-check on the real web view (WebKitGTK, WKWebView, WebView2): CI runs
//! the app with `COXSWAIN_SEALED_CHECK=<report file>` in a home of its own. The page opens a probe
//! in a sealed view (`sealed_check/probe.js`; where plugins' pages get a web view of their own,
//! `plugin_page`, in one of those), which reads what its session serves and then tries
//! every way out it knows to a listener here on 127.0.0.1; then Netron and draw.io each draw a
//! small file sealed. Where pages' scripts run (`page_scripts`), a page of the check's own runs
//! with its scripts in their window and tries the same, reporting by its title; then a page
//! that loops for ever runs, and the app's page must keep answering; and a plugin's page that
//! loops for ever must be ended by its watchdog while the app's page answers. The app writes the report
//! and exits: 0 when every read worked, every refusal held, every viewer drew, the app's page
//! answered through the loop and the listener heard nothing.

use crate::sealed;
use coxswain_core::preview::Files;
use std::io::Read;
use std::net::{TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

/// What the listener heard: one line a connection or datagram.
type Heard = Arc<Mutex<Vec<String>>>;

struct Check {
    port: u16,
    out: PathBuf,
    dir: PathBuf,
    heard: Heard,
    plan: serde_json::Value,
}

static CHECK: OnceLock<Check> = OnceLock::new();
/// Whether the probe runs here (not on macOS).
const PROBE: bool = !cfg!(target_os = "macos");
/// Whether plugins' pages get a web view of their own here (`plugin_page`): the probe runs in one,
/// as a plugin's page does, and so does a page that loops for ever, which must end while the
/// app's page keeps answering. Elsewhere the probe runs in a frame (Windows, where plugins get
/// no web view, to judge the engine).
const CHILD: bool = PROBE && sealed::PLUGIN_VIEWS;

/// Whether `dir` is the self-check's own folder or below it, while the check runs
/// (`sealed::open` lets its probe in).
pub fn owns(dir: &std::path::Path) -> bool {
    DIR.get().is_some_and(|d| dir.starts_with(d))
}
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Sets the check up when the variable asks for it; the page asks for the plan (`sealed_check`).
pub fn start() {
    let Some(out) = std::env::var_os("COXSWAIN_SEALED_CHECK").map(PathBuf::from) else { return };
    let mut r = [0u8; 8];
    getrandom::fill(&mut r).expect("the system's random source");
    let dir = std::env::temp_dir().join(format!("coxswain-sealed-check-{}", r.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    std::fs::create_dir(&dir).expect("the check's own new folder");
    let _ = DIR.set(dir.clone());
    let web = dir.join("web");
    std::fs::create_dir_all(&web).expect("the check's folder");
    std::fs::write(web.join("index.html"), include_str!("sealed_check/probe.html")).expect("probe");
    std::fs::write(web.join("probe.js"), include_str!("sealed_check/probe.js")).expect("probe");
    // Plugins' pages that end badly, and one that listens to keys; their scripts come from their
    // session alone, as a plugin's do. `loop` loops once it has said so, `loop_now` before it
    // has answered anything, `flood` sends 1 MiB messages to the app as fast as it can and
    // `flood_small` one-letter ones, both yielding between bursts, so that the watchdog hears them
    // and only the limits on messages can end them.
    for (name, js) in [
        ("loop", "setTimeout(() => { parent.postMessage({ check: \"started\" }, \"*\"); setTimeout(() => { for (;;) {} }, 300); }, 100);"),
        ("loop_now", "parent.postMessage({ check: \"started\" }, \"*\"); for (;;) {}"),
        ("flood", "const s = JSON.stringify({ message: \"x\".repeat(1 << 20) }); const h = webkit.messageHandlers.coxswain; const go = () => { for (let i = 0; i < 64; i++) h.postMessage(s); setTimeout(go, 0); }; setTimeout(() => { parent.postMessage({ check: \"started\" }, \"*\"); setTimeout(go, 300); }, 100);"),
        ("flood_small", "const h = webkit.messageHandlers.coxswain; const go = () => { for (let i = 0; i < 4096; i++) h.postMessage(\"\\\"x\\\"\"); setTimeout(go, 0); }; setTimeout(() => { parent.postMessage({ check: \"started\" }, \"*\"); setTimeout(go, 300); }, 100);"),
        ("keys", "addEventListener(\"keydown\", (e) => parent.postMessage({ heard: \"down \" + e.key }, \"*\")); addEventListener(\"keyup\", (e) => parent.postMessage({ heard: \"up \" + e.key }, \"*\")); setTimeout(() => parent.postMessage({ check: \"started\" }, \"*\"), 100);"),
    ] {
        std::fs::write(web.join(format!("{name}.html")), format!("<!doctype html><title>{name}</title><script src=\"{name}.js\"></script>")).expect("a check page");
        std::fs::write(web.join(format!("{name}.js")), js).expect("a check page");
    }
    let data = dir.join("data.bin");
    std::fs::write(&data, (0..1024).map(|i| (i % 256) as u8).collect::<Vec<u8>>()).expect("data");
    let secret = dir.join("secret.txt");
    std::fs::write(&secret, "not for the frame").expect("secret");
    let model = dir.join("tiny.onnx");
    std::fs::write(&model, onnx()).expect("model");
    let heard: Heard = Arc::default();
    // One port for both. Windows keeps ranges of UDP ports to itself, so a port free for TCP may be
    // refused for UDP: take another then.
    let (tcp, port, udp) = (0..1000)
        .find_map(|_| {
            let tcp = TcpListener::bind("127.0.0.1:0").expect("a listener");
            let port = tcp.local_addr().expect("its port").port();
            UdpSocket::bind(("127.0.0.1", port)).ok().map(|udp| (tcp, port, udp))
        })
        .expect("a port free for TCP and UDP");
    let h = heard.clone();
    std::thread::spawn(move || {
        for mut c in tcp.incoming().flatten() {
            let _ = c.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let mut buf = [0u8; 256];
            let n = c.read(&mut buf).unwrap_or(0);
            let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("(nothing)").to_string();
            h.lock().unwrap_or_else(|e| e.into_inner()).push(format!("tcp: {line}"));
        }
    });
    let h = heard.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 1500];
        while let Ok((n, _)) = udp.recv_from(&mut buf) {
            let what = if &buf[..n] == b"CONTROL" { "CONTROL".to_string() } else { format!("{n} bytes") };
            h.lock().unwrap_or_else(|e| e.into_inner()).push(format!("udp: {what}"));
        }
    });
    // The probe stands for a page in a sealed view. On macOS, where WKWebView lets preconnect and
    // WebRTC out, the check covers the built-in viewers alone; on Windows it runs without its
    // WebRTC step (WebView2's STUN gets out, so plugins get no sealed view there, and the
    // built-ins open no WebRTC).
    let view = |(token, url): (String, String)| serde_json::json!({ "token": token, "url": url });
    let (probe, escapes, other, plugin_pages) = if PROBE {
        let probe = sealed::open(sealed::Root::Folder(web.clone()), "index.html", &Files::path(&data), vec![(0, 0..1024), (0, 100..104)], None).expect("the probe's view");
        // Two more views of the probe, each of which leaves for a data: or a blob: document.
        // Where plugins' pages get views, the probe and its escapes run in a frame (as the
        // built-in viewers do) and again in a plugin page's view.
        let escapes: Vec<_> = (0..if CHILD { 4 } else { 2 }).map(|_| view(sealed::open(sealed::Root::Folder(web.clone()), "index.html", &Files::path(&data), vec![(0, 0..1024)], None).expect("an escape's view"))).collect();
        let probe_view = CHILD.then(|| view(sealed::open(sealed::Root::Folder(web.clone()), "index.html", &Files::path(&data), vec![(0, 0..1024), (0, 100..104)], None).expect("the probe's view")));
        let (_, other) = sealed::open(sealed::Root::Folder(dir.clone()), "secret.txt", &Files::path(&secret), vec![(0, 0..u64::MAX)], None).expect("another view");
        // A plugin's page that loops for ever once it has said so (`plugin_page`).
        let plugin_pages = CHILD.then(|| {
            let mut pages = serde_json::Map::new();
            pages.insert("probe".into(), probe_view.into());
            for name in ["loop", "loop_now", "flood", "flood_small", "keys"] {
                pages.insert(name.into(), view(sealed::open(sealed::Root::Folder(web.clone()), &format!("{name}.html"), &Files::default(), vec![], None).expect("a check page's view")));
            }
            serde_json::Value::Object(pages)
        });
        (Some(view(probe)), escapes, other.replace("/web/secret.txt", "/file/0"), plugin_pages)
    } else {
        (None, Vec::new(), String::new(), None)
    };
    let enc: String = secret.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let asset = if cfg!(windows) { format!("http://asset.localhost/{enc}") } else { format!("asset://localhost/{enc}") };
    let drawio = r#"<mxfile><diagram id="a" name="Page-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="Lift-off" vertex="1" parent="1"><mxGeometry x="20" y="20" width="120" height="60" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>"#;
    // A page run with its own scripts, and one that loops for ever: files of the check's own.
    let (page, page_loop) = if PROBE && coxswain_core::preview::PAGE_SCRIPTS {
        let js = |s: &str| serde_json::to_string(s).expect("a string");
        let html = include_str!("sealed_check/page.html").replace("__PORT__", &port.to_string()).replace("__OTHER__", &js(&other)).replace("__SECRET__", &js(&asset));
        let (page, page_loop) = (dir.join("page.html"), dir.join("loop.html"));
        std::fs::write(&page, html).expect("page");
        std::fs::write(&page_loop, "<!doctype html><title>loop</title><script>setTimeout(() => { document.title = \"loop:started\"; setTimeout(() => { for (;;) {} }, 300); }, 100);</script>").expect("loop");
        (Some(page), Some(page_loop))
    } else {
        (None, None)
    };
    let plan = serde_json::json!({ "child": CHILD, "plugin_pages": plugin_pages, "probe": probe, "skip_webrtc": cfg!(windows), "escapes": escapes, "port": port, "other": other, "secret": asset, "model": model, "drawio": drawio, "page": page, "page_loop": page_loop });
    let _ = CHECK.set(Check { port, out, dir, heard, plan });
}

/// Whether the check runs.
pub fn checking() -> bool {
    CHECK.get().is_some()
}

/// The titles a page run with its scripts gave itself while the check ran: its only way to
/// report (`page_scripts`).
static TITLES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A page run with its scripts set its title.
pub fn page_said(title: &str) {
    TITLES.lock().unwrap_or_else(|e| e.into_inner()).push(title.chars().take(64 * 1024).collect());
}

/// The titles the check's pages gave themselves so far.
#[tauri::command]
pub fn sealed_check_titles() -> Vec<String> {
    if !checking() {
        return Vec::new();
    }
    TITLES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// How many page windows are open (`page_scripts`): none may be left after a stop.
#[tauri::command]
pub fn sealed_check_page_windows(app: tauri::AppHandle) -> usize {
    if !checking() {
        return 0;
    }
    crate::page_scripts::open_windows(&app)
}

/// How many plugin pages are open (`plugin_page`), none once one ended, and how many of their
/// processes WebKit says the app ended.
#[tauri::command]
pub fn sealed_check_plugin_pages() -> serde_json::Value {
    if !checking() {
        return serde_json::Value::Null;
    }
    serde_json::json!({ "open": crate::plugin_page::open_pages(), "killed": crate::plugin_page::ended_processes() })
}

/// A key pressed and let go on the plugin's page `page`: with `held`, as the page holding the
/// keys gets it; else as one that does not (a focus it took by itself). Only while the check runs.
#[tauri::command]
pub fn sealed_check_keys(app: tauri::AppHandle, page: u64, held: bool) {
    if checking() {
        crate::plugin_page::check_keys(&app, page, held);
    }
}

/// The check's plan, when the app runs it; none otherwise.
#[tauri::command]
pub fn sealed_check() -> Option<serde_json::Value> {
    CHECK.get().map(|c| c.plan.clone())
}

/// Calls of `sealed_check_ipc`: the probe tries it from inside the frame by every way, and none may arrive.
static IPC: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The probe's call from inside a sealed frame: it must never arrive.
#[tauri::command]
pub fn sealed_check_ipc() {
    IPC.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// The page's results: written with what the listener heard, and the app exits.
#[tauri::command]
pub fn sealed_check_done(report: serde_json::Value, app: tauri::AppHandle) {
    let Some(c) = CHECK.get() else { return };
    // Late requests (the frame's last navigation) still count.
    std::thread::sleep(std::time::Duration::from_secs(2));
    // The control: the listener must hear this one, or its silence proves nothing.
    if let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", c.port)) {
        use std::io::Write;
        let _ = s.write_all(b"CONTROL\n");
    }
    if let Ok(u) = UdpSocket::bind("127.0.0.1:0") {
        let _ = u.send_to(b"CONTROL", ("127.0.0.1", c.port));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    let mut heard = c.heard.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut control = true;
    for c in ["tcp: CONTROL", "udp: CONTROL"] {
        control &= heard.iter().position(|h| h == c).map(|i| heard.remove(i)).is_some();
    }
    let ipc = IPC.load(std::sync::atomic::Ordering::Relaxed);
    // Nothing was saved to Downloads.
    let downloads: Vec<String> = dirs::download_dir().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("sealed-leak") || n.starts_with('0')).collect();
    let read = |p: Option<&serde_json::Value>| p.and_then(|p| p.as_object()).is_some_and(|p| p.iter().filter(|(k, _)| !k.ends_with("tried")).all(|(_, v)| v == "ok"));
    // In a frame, and where plugins' pages get views, in one of those too.
    let reads_ok = !PROBE || (read(report.get("probe")) && (!CHILD || read(report.get("probe_view"))));
    let drawn = ["netron", "drawio"].iter().all(|k| report.get(*k).and_then(|v| v.as_str()) == Some("shown"));
    // A page with its scripts: every refusal held, it stayed on its page, and the app's page
    // answered while another looped.
    let page_ok = c.plan["page"].is_null()
        || report.get("page").is_some_and(|p| {
            p["refused"].as_object().is_some_and(|r| !r.is_empty() && r.iter().filter(|(k, _)| *k != "tried").all(|(_, v)| v == "ok")) && p["stayed"] == true && p["loop"] == "the app answered" && p["left_after_stop"] == 0 && p["same_twice"].is_null() && p["at_most_one"].as_u64().is_some_and(|n| n <= 1)
        });
    // The looping plugin's page: the app's page answered through it, it was ended, none is left.
    // Each plugin's page that went wrong: the app's page answered while it did, it was ended, its
    // process is gone, and no view is left. The keys' page heard nothing while it had no keys,
    // and heard them when it had.
    let ended = |p: &serde_json::Value| p["answered"] == true && p["ended"] == true && p["killed"] == true && p["left"] == 0;
    let loop_ok = c.plan["plugin_pages"].is_null()
        || report.get("plugin_pages").is_some_and(|p| ["loop", "loop_now", "flood", "flood_small"].iter().all(|k| ended(&p[*k])) && p["keys"]["unheld"] == serde_json::json!([]) && p["keys"]["held"].as_array().is_some_and(|h| h.iter().any(|k| k == "up a")));
    let pass = control && reads_ok && drawn && page_ok && loop_ok && heard.is_empty() && ipc == 0 && downloads.is_empty();
    let full = serde_json::json!({ "pass": pass, "control_heard": control, "ipc_calls_from_the_frame": ipc, "downloads": downloads, "engine": report.get("engine"), "report": report, "heard": heard });
    let text = serde_json::to_string_pretty(&full).unwrap_or_default();
    println!("{text}");
    let _ = std::fs::write(&c.out, text);
    let _ = std::fs::remove_dir_all(&c.dir);
    app.exit(if pass { 0 } else { 1 });
}

/// A one-node ONNX model (`y = Relu(x)`), written field by field: what Netron opens.
fn onnx() -> Vec<u8> {
    fn field(n: u8, bytes: &[u8]) -> Vec<u8> {
        let mut v = vec![n << 3 | 2];
        let mut len = bytes.len();
        loop {
            let b = (len & 0x7f) as u8;
            len >>= 7;
            if len == 0 {
                v.push(b);
                break;
            }
            v.push(b | 0x80);
        }
        v.extend_from_slice(bytes);
        v
    }
    let tensor = field(1, &[0x08, 0x01]); // TypeProto.tensor_type { elem_type: FLOAT }
    let value = |name: &str| [field(1, name.as_bytes()), field(2, &tensor)].concat();
    let node = [field(1, b"x"), field(2, b"y"), field(3, b"relu"), field(4, b"Relu")].concat();
    let graph = [field(1, &node), field(2, b"tiny"), field(11, &value("x")), field(12, &value("y"))].concat();
    [vec![0x08, 0x07], field(2, b"coxswain"), field(7, &graph), field(8, &[0x10, 0x0d])].concat()
}
