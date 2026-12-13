//! The sealed views' self-check on the real web view (WebKitGTK, WKWebView, WebView2): CI runs
//! the app with `COXSWAIN_SEALED_CHECK=<report file>` in a home of its own. The page opens a probe
//! in a sealed view (`sealed_check/probe.js`), which reads what its session serves and then tries
//! every way out it knows to a listener here on 127.0.0.1; then Netron and draw.io each draw a
//! small file sealed. The app writes the report and exits: 0 when every read worked, every
//! viewer drew and the listener heard nothing.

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

/// Sets the check up when the variable asks for it; the page asks for the plan (`sealed_check`).
pub fn start() {
    let Some(out) = std::env::var_os("COXSWAIN_SEALED_CHECK").map(PathBuf::from) else { return };
    let dir = std::env::temp_dir().join(format!("coxswain-sealed-check-{}", std::process::id()));
    let web = dir.join("web");
    std::fs::create_dir_all(&web).expect("the check's folder");
    std::fs::write(web.join("index.html"), include_str!("sealed_check/probe.html")).expect("probe");
    std::fs::write(web.join("probe.js"), include_str!("sealed_check/probe.js")).expect("probe");
    let data = dir.join("data.bin");
    std::fs::write(&data, (0..1024).map(|i| (i % 256) as u8).collect::<Vec<u8>>()).expect("data");
    let secret = dir.join("secret.txt");
    std::fs::write(&secret, "not for the frame").expect("secret");
    let model = dir.join("tiny.onnx");
    std::fs::write(&model, onnx()).expect("model");
    let heard: Heard = Arc::default();
    let tcp = TcpListener::bind("127.0.0.1:0").expect("a listener");
    let port = tcp.local_addr().expect("its port").port();
    let udp = UdpSocket::bind(("127.0.0.1", port)).ok();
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
    if let Some(udp) = udp {
        let h = heard.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1500];
            while let Ok((n, _)) = udp.recv_from(&mut buf) {
                h.lock().unwrap_or_else(|e| e.into_inner()).push(format!("udp: {n} bytes"));
            }
        });
    }
    let (_, probe) = sealed::open(sealed::Root::Folder(web), "index.html", &Files::path(&data), vec![(0, 0..1024), (0, 100..104)], None).expect("the probe's view");
    let (_, other) = sealed::open(sealed::Root::Folder(dir.clone()), "secret.txt", &Files::path(&secret), vec![(0, 0..u64::MAX)], None).expect("another view");
    let other = other.replace("/web/secret.txt", "/file/0");
    let enc: String = secret.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let asset = if cfg!(windows) { format!("http://asset.localhost/{enc}") } else { format!("asset://localhost/{enc}") };
    let drawio = r#"<mxfile><diagram id="a" name="Page-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="Lift-off" vertex="1" parent="1"><mxGeometry x="20" y="20" width="120" height="60" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>"#;
    let plan = serde_json::json!({ "probe": probe, "port": port, "other": other, "secret": asset, "model": model, "drawio": drawio });
    let _ = CHECK.set(Check { port, out, dir, heard, plan });
}

/// The check's plan, when the app runs it; none otherwise.
#[tauri::command]
pub fn sealed_check() -> Option<serde_json::Value> {
    CHECK.get().map(|c| c.plan.clone())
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
    std::thread::sleep(std::time::Duration::from_secs(1));
    let mut heard = c.heard.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let control = heard.iter().position(|h| h == "tcp: CONTROL").map(|i| heard.remove(i)).is_some();
    let probe = report.get("probe");
    let reads_ok = probe.and_then(|p| p.as_object()).is_some_and(|p| p.iter().filter(|(k, _)| *k != "tried").all(|(_, v)| v == "ok"));
    let drawn = ["netron", "drawio"].iter().all(|k| report.get(*k).and_then(|v| v.as_str()) == Some("shown"));
    let pass = control && reads_ok && drawn && heard.is_empty();
    let full = serde_json::json!({ "pass": pass, "control_heard": control, "engine": report.get("engine"), "report": report, "heard": heard });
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
