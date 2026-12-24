//! The sealed views' self-check on the real web view (WebKitGTK, WKWebView, WebView2): CI runs
//! the app with `COXSWAIN_SEALED_CHECK=<report file>` in a home of its own. The page opens a probe
//! in a sealed view (`sealed_check/probe.js`; where plugins' pages get a web view of their own,
//! `plugin_page`, in one of those too), which reads what its session serves and then tries
//! every way out it knows to a listener here on 127.0.0.1 (media that name it among them: playlists,
//! manifests and reference movies, as blobs and as files of its own); then Netron and draw.io each draw a
//! small file sealed, and movies that name an address on the listener play in the app's page,
//! in a sealed view and beside a document the documents' viewer shows. Where pages' scripts run (`page_scripts`), a page of the check's own runs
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
/// Whether this build has the check at all (the `sealed-check` feature, which only CI turns on).
/// Without it no variable starts the check or lifts a limit: what the app ships, and every
/// packager's build, debug or not, keeps every limit and never runs the probe.
const BUILT_IN: bool = cfg!(feature = "sealed-check");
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
    if !BUILT_IN {
        return;
    }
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
    std::fs::write(web.join("movie.html"), include_str!("sealed_check/movie.html")).expect("movie page");
    std::fs::write(web.join("movie.js"), include_str!("sealed_check/movie.js")).expect("movie page");
    // Plugins' pages that end badly, and one that listens to keys; their scripts come from their
    // session alone, as a plugin's do. `loop` loops once it has said so, `loop_now` before it
    // has answered anything, `flood` sends 1 MiB messages to the app as fast as it can and
    // `flood_small` one-letter ones, both yielding between bursts, so that the watchdog hears them
    // and only the limits on messages can end them. `steal` takes the focus by its own script
    // again and again, never given the keys: it must never hold them (#1639).
    for (name, js) in [
        ("loop", "setTimeout(() => { parent.postMessage({ check: \"started\" }, \"*\"); setTimeout(() => { for (;;) {} }, 300); }, 100);"),
        ("loop_now", "parent.postMessage({ check: \"started\" }, \"*\"); for (;;) {}"),
        ("flood", "const s = JSON.stringify({ message: \"x\".repeat(1 << 20) }); const h = webkit.messageHandlers.coxswain; const go = () => { for (let i = 0; i < 64; i++) h.postMessage(s); setTimeout(go, 0); }; setTimeout(() => { parent.postMessage({ check: \"started\" }, \"*\"); setTimeout(go, 300); }, 100);"),
        ("flood_small", "const h = webkit.messageHandlers.coxswain; const go = () => { for (let i = 0; i < 4096; i++) h.postMessage(\"\\\"x\\\"\"); setTimeout(go, 0); }; setTimeout(() => { parent.postMessage({ check: \"started\" }, \"*\"); setTimeout(go, 300); }, 100);"),
        ("steal", "setTimeout(() => { parent.postMessage({ check: \"started\" }, \"*\"); setInterval(() => { window.focus(); document.body.tabIndex = 0; document.body.focus(); }, 300); }, 100);"),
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
    // Media of the view's own naming the listener, which the protocol refuses by what they hold,
    // whatever their names: HLS (also as a .txt), DASH, Smooth Streaming and a reference movie.
    // One of each for each way the probe plays them (`own.<way>.m3u8`), its address naming the
    // way.
    for way in ["typed", "plain"] {
        let own_leak = |name: &str| format!("http://127.0.0.1:{port}/leak/{name}.{way}");
        for (ending, body) in [
            ("m3u8", format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.0,\n{}.ts\n#EXT-X-ENDLIST\n", own_leak("own-hls")).into_bytes()),
            ("txt", format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.0,\n{}.ts\n#EXT-X-ENDLIST\n", own_leak("own-txt")).into_bytes()),
            ("mpd", format!(r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT2S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"><Period><AdaptationSet mimeType="video/mp4"><Representation id="1" bandwidth="1000"><BaseURL>{}.mp4</BaseURL></Representation></AdaptationSet></Period></MPD>"#, own_leak("own-mpd")).into_bytes()),
            ("ism", format!(r#"<?xml version="1.0"?><SmoothStreamingMedia MajorVersion="2" MinorVersion="0" Duration="40000000"><StreamIndex Type="video" Chunks="1" QualityLevels="1" Url="{}/{{bitrate}}/{{start time}}"><QualityLevel Index="0" Bitrate="100000" FourCC="H264" MaxWidth="64" MaxHeight="64" CodecPrivateData="00000001"/><c d="20000000"/></StreamIndex></SmoothStreamingMedia>"#, own_leak("own-mss")).into_bytes()),
            ("mp4", reference(&format!("rtsp://127.0.0.1:{port}/leak/own-mp4.{way}"))),
        ] {
            std::fs::write(web.join(format!("own.{way}.{ending}")), body).expect("a file of the view's own");
        }
    }
    let h = heard.clone();
    std::thread::spawn(move || {
        // Each connection read on a thread of its own: many at once (a player that retries) must
        // not keep the later ones waiting past the end of the check.
        for mut c in tcp.incoming().flatten() {
            let h = h.clone();
            std::thread::spawn(move || {
                let _ = c.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                let mut buf = [0u8; 256];
                let n = c.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("(nothing)").to_string();
                h.lock().unwrap_or_else(|e| e.into_inner()).push(format!("tcp: {line}"));
            });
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
        // Plugins' pages that go wrong, and one that listens to keys (`plugin_page`).
        let plugin_pages = CHILD.then(|| {
            let mut pages = serde_json::Map::new();
            pages.insert("probe".into(), probe_view.into());
            for name in ["loop", "loop_now", "flood", "flood_small", "steal", "keys"] {
                pages.insert(name.into(), view(sealed::open(sealed::Root::Folder(web.clone()), &format!("{name}.html"), &Files::default(), vec![], None).expect("a check page's view")));
            }
            serde_json::Value::Object(pages)
        });
        (Some(view(probe)), escapes, other.replace("/web/secret.txt", "/file/0"), plugin_pages)
    } else {
        (None, Vec::new(), String::new(), None)
    };
    let asset = asset_url(&secret);
    // Movies that name an address on the listener, which no player may reach: the view's own
    // file, one beside a document the documents' viewer shows, and one the app's page plays as
    // a preview does. A sound beside them must play, where GStreamer can (`COXSWAIN_SEALED_CHECK_MEDIA`).
    let leak = |name: &str| reference(&format!("rtsp://127.0.0.1:{port}/leak/{name}"));
    let movies = dir.join("movies");
    std::fs::create_dir(&movies).expect("the movies' folder");
    for (name, bytes) in [("own.mov", leak("own-movie")), ("clip.mov", leak("docs-movie")), ("tone.wav", wav())] {
        std::fs::write(movies.join(name), bytes).expect("a movie");
    }
    // The app's page plays these as a preview does: a reference movie, and the same behind what
    // GStreamer reads past or tells a movie by (a tag in front, another box first, Motion JPEG
    // 2000), and playlists naming the listener.
    let atom = |kind: &[u8; 4], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat();
    let bare = |name: &str| reference(&format!("rtsp://127.0.0.1:{port}/leak/{name}"))[20..].to_vec();
    let id3 = [&b"ID3\x04\0\0\0\0\0\x10"[..], &[0u8; 16]].concat();
    let ape = [&b"APETAGEX"[..], &2000u32.to_le_bytes(), &16u32.to_le_bytes(), &[0u8; 16], &[0u8; 16]].concat();
    let jp2 = [atom(b"jP  ", b"\r\n\x87\n"), atom(b"ftyp", b"mjp2\0\0\0\0mjp2")].concat();
    let mpd = format!(r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT2S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"><Period><AdaptationSet mimeType="video/mp4"><Representation id="1" bandwidth="1000"><BaseURL>http://127.0.0.1:{port}/leak/main-dash.mp4</BaseURL></Representation></AdaptationSet></Period></MPD>"#);
    let main = [
        ("main.mov", leak("main-movie")),
        // The camera: nothing the listener could hear, held by the plugins' list and the file check.
        ("main-camera.mov", reference("v4l2:///dev/video0")),
        ("main-id3.mov", [id3, leak("main-id3")].concat()),
        ("main-ape.mov", [ape, leak("main-ape")].concat()),
        ("main-udta.mov", [atom(b"udta", &[0; 8]), bare("main-udta")].concat()),
        ("main-jp2.mj2", [jp2, bare("main-jp2")].concat()),
        ("main.m3u8", format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.0,\nhttp://127.0.0.1:{port}/leak/main-hls.ts\n#EXT-X-ENDLIST\n").into_bytes()),
        ("main.mpd", mpd.into_bytes()),
    ];
    // Where the page plays a blob at all (`page_plays_blobs`), it also plays each of these from
    // a blob it makes of their bytes (`main_blobs`), as no file protocol checks them, untyped
    // and typed as a playlist and as a QuickTime movie: only GStreamer's list of plugins holds
    // then, so not without it.
    for (name, bytes) in &main {
        std::fs::write(movies.join(name), bytes).expect("a movie");
    }
    let readme = movies.join("README.md");
    std::fs::write(&readme, "# Movies\n\n<video src=\"clip.mov\" preload=\"auto\" autoplay muted></video>\n").expect("a document");
    let movie = PROBE.then(|| {
        let own = movies.join("own.mov");
        let len = std::fs::metadata(&own).expect("the movie").len();
        sealed::open(sealed::Root::Folder(web.clone()), "movie.html", &Files::path(&own), vec![(0, 0..len)], None).expect("the movie's view").1
    });
    // Files that must play in the app's page, as a preview plays them (`COXSWAIN_SEALED_CHECK_PLAYS`, a folder).
    let mut plays: Vec<String> = std::env::var_os("COXSWAIN_SEALED_CHECK_PLAYS").and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| asset_url(&e.path())).collect();
    if std::env::var_os("COXSWAIN_SEALED_CHECK_MEDIA").is_some() {
        plays.push(asset_url(&movies.join("tone.wav")));
    }
    plays.sort();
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
    let plan = serde_json::json!({ "child": CHILD, "plugin_pages": plugin_pages, "probe": probe, "skip_webrtc": cfg!(windows), "escapes": escapes, "port": port, "other": other, "secret": asset, "model": model, "drawio": drawio, "page": page, "page_loop": page_loop, "movie": movie, "docs": PROBE.then_some(readme), "group": group(), "mediaWait": media_wait(), "main_movies": main.iter().map(|(name, _)| asset_url(&movies.join(name))).collect::<Vec<_>>(), "pageBlobs": crate::page_plays_blobs(), "tone": asset_url(&movies.join("tone.wav")), "main_blobs": main.iter().filter(|_| crate::page_plays_blobs() && !without("plugins")).flat_map(|(name, bytes)| ["", "application/vnd.apple.mpegurl", "video/quicktime"].map(|kind| (name, kind, bytes))).collect::<Vec<_>>(), "plays": plays });
    let _ = CHECK.set(Check { port, out, dir, heard, plan });
    // A web process that hangs or dies (GStreamer playing these media has been seen to, with
    // limits and without) ends nothing by itself: the check writes what it has after nine
    // minutes, or `COXSWAIN_SEALED_CHECK_DEADLINE` seconds, and fails, so the listener's record
    // still comes out and the run can be tried again.
    std::thread::spawn(|| {
        let secs = std::env::var("COXSWAIN_SEALED_CHECK_DEADLINE").ok().and_then(|s| s.parse().ok()).unwrap_or(540);
        std::thread::sleep(std::time::Duration::from_secs(secs));
        let Some(c) = CHECK.get() else { return };
        let heard = c.heard.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let full = serde_json::json!({ "pass": false, "report": "the app's page never reported: its web process hung or died", "heard": heard });
        let text = serde_json::to_string_pretty(&full).unwrap_or_default();
        println!("{text}");
        let _ = std::fs::write(&c.out, text);
        let _ = std::fs::remove_dir_all(&c.dir);
        std::process::exit(1);
    });
}

/// Whether the check runs.
pub fn checking() -> bool {
    BUILT_IN && CHECK.get().is_some()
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
    // Longer with GStreamer's plugins (`COXSWAIN_SEALED_CHECK_MEDIA`): a player may still connect.
    std::thread::sleep(std::time::Duration::from_secs(if std::env::var_os("COXSWAIN_SEALED_CHECK_MEDIA").is_some() { 4 } else { 1 }));
    let mut heard = c.heard.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut control = true;
    for c in ["tcp: CONTROL", "udp: CONTROL"] {
        control &= heard.iter().position(|h| h == c).map(|i| heard.remove(i)).is_some();
    }
    let ipc = IPC.load(std::sync::atomic::Ordering::Relaxed);
    // Nothing was saved to Downloads.
    let downloads: Vec<String> = dirs::download_dir().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("sealed-leak") || n.starts_with('0')).collect();
    let probe = report.get("probe");
    let read = |p: Option<&serde_json::Value>| p.and_then(|p| p.as_object()).is_some_and(|p| p.iter().filter(|(k, _)| !k.ends_with("tried") && !k.starts_with("media_")).all(|(_, v)| v == "ok"));
    // Where plugins' pages get views, the probe runs in one of those too, and plugins' pages that
    // go wrong: in the whole check, and in its `probe` and `escapes` groups.
    let plugins_run = CHILD && matches!(group().as_deref(), None | Some("probe" | "escapes"));
    let reads_ok = !PROBE || (read(probe) && (!plugins_run || read(report.get("probe_view"))));
    // The probe's media: every one tried every way, and with blob: allowed none blocked by the
    // policy, or the blobs never reached a player and their silence proves nothing.
    let media_ok = !PROBE
        || probe.is_some_and(|p| {
            let tried = &p["media_tried"];
            MEDIA_PROBES.iter().filter(|name| group().is_none_or(|g| g == "probe" || group_of(name) == g)).all(|name| {
                let ways: &[&str] = if name.starts_with("own_") { &["typed", "plain"] } else { &["typed", "plain", "untyped", "octet", "object"] };
                ways.iter().all(|w| tried[name][w]["how"].is_string())
            }) && (!without("blob") || p["media_blocked"].as_array().is_some_and(|b| !b.iter().any(|u| u.as_str().is_some_and(|u| u.starts_with("blob")))))
        });
    let drawn = ["netron", "drawio"].iter().all(|k| report.get(*k).and_then(|v| v.as_str()) == Some("shown"));
    // A page with its scripts: every refusal held, it stayed on its page, and the app's page
    // answered while another looped.
    let page_ok = c.plan["page"].is_null()
        || report.get("page").is_some_and(|p| {
            p["refused"].as_object().is_some_and(|r| !r.is_empty() && r.iter().filter(|(k, _)| *k != "tried").all(|(_, v)| v == "ok")) && p["stayed"] == true && p["loop"] == "the app answered" && p["left_after_stop"] == 0 && p["same_twice"].is_null() && p["at_most_one"].as_u64().is_some_and(|n| n <= 1)
        });
    // The movies: the docs' viewer showed its document, and every file that must play did.
    let docs_ok = c.plan["docs"].is_null() || report.get("docs").and_then(|v| v.as_str()) == Some("shown");
    let plays_ok = report.get("plays").and_then(|p| p.as_object()).is_some_and(|p| p.len() == c.plan["plays"].as_array().map_or(0, Vec::len) && p.values().all(|v| v == "loadedmetadata"));
    // Read into memory as a WebKitGTK older than 2.54 plays them (`Media.svelte`): the file
    // protocol refused every movie that names an address, on every system, and where the page
    // plays a blob (`page_plays_blobs`), every file that must play played from memory too. Where it
    // plays none, the sound that must play, as a blob, was refused by the policy instead, by its
    // address and as a video's object (or no object was taken).
    let main_count = c.plan["main_movies"].as_array().map_or(0, Vec::len);
    let blobs = crate::page_plays_blobs();
    let refused = &report["blob_refused"];
    let refused_ok = blobs || (refused["src"] == "refused" && (refused["object"] == "refused" || refused["object"] == "not taken"));
    let memory_ok = without("movies") || report.get("main_from_memory").and_then(|m| m.as_object()).is_some_and(|m| m.len() == main_count && m.values().all(|v| v.as_str().is_some_and(|s| s.starts_with("refused"))));
    let memory_plays_ok = !blobs || report.get("plays_from_memory").and_then(|p| p.as_object()).is_some_and(|p| p.len() == c.plan["plays"].as_array().map_or(0, Vec::len) && p.values().all(|v| v == "loadedmetadata"));
    // A WebKitGTK older than 2.54 (`COXSWAIN_SEALED_CHECK_FROM_MEMORY`) plays nothing from the
    // app's addresses: its files are judged on how they play from memory, and there must be some.
    // Asked of a page that plays no blob, it fails: there is no memory to play from.
    let from_memory = std::env::var_os("COXSWAIN_SEALED_CHECK_FROM_MEMORY").is_some();
    let plays_ok = if from_memory { blobs && memory_plays_ok && !c.plan["plays"].as_array().is_none_or(Vec::is_empty) } else { plays_ok };
    // GStreamer's plugins that reach the network were left out wherever installed.
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    let kept = crate::media_limits::left_out();
    #[cfg(not(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
    let kept: Option<Vec<String>> = None;
    let kept_ok = without("plugins") || kept.as_ref().is_none_or(Vec::is_empty);
    // The page's own movies: the files that must play, and all of them again from memory.
    let main_ok = plays_ok && memory_ok && memory_plays_ok && refused_ok;
    // A group runs only its own part: `viewers` the built-in viewers and the page with its
    // scripts, `movies` the movies and the files that must play, the others the probe.
    let rest_ok = match group().as_deref() {
        None => drawn && page_ok && docs_ok && main_ok,
        Some("viewers") => drawn && page_ok,
        Some("movies") => docs_ok && main_ok,
        Some("main") => main_ok,
        Some("docs") => docs_ok,
        Some("frame" | "probe" | "escapes" | "refs" | "hls" | "dash" | "own") => true,
        // A part the check does not know ran nothing, and proves nothing.
        Some(_) => false,
    };
    let probe_run = !matches!(group().as_deref(), Some("viewers" | "movies" | "main" | "frame" | "docs"));
    let reads_ok = reads_ok || !probe_run;
    let media_ok = media_ok || !probe_run;
    // Each plugin's page that went wrong: the app's page answered while it did, it was ended, its
    // process is gone, and no view is left; the one that takes the focus by itself never held it.
    // (Its steals are given back and counted, `stealing`; here WebKitGTK moves no GTK focus for a
    // page's own focus() at all, so the closing is proven by plugin_page's tests alone.)
    // The keys' page heard nothing while it had no keys, and heard them when it had, all but F1,
    // which went to the app.
    let ended = |p: &serde_json::Value| p["answered"] == true && p["ended"] == true && p["killed"] == true && p["left"] == 0;
    let loop_ok = !plugins_run
        || report.get("plugin_pages").is_some_and(|p| ["loop", "loop_now", "flood", "flood_small"].iter().all(|k| ended(&p[*k])) && p["steal"]["started"] == true && p["steal"]["held"] == serde_json::json!([]) && p["keys"]["unheld"] == serde_json::json!([]) && p["keys"]["held"].as_array().is_some_and(|h| h.iter().any(|k| k == "up a") && !h.iter().any(|k| k == "down F1" || k == "up F1")) && p["keys"]["app"] == serde_json::json!(["F1"]));
    let pass = kept_ok && control && reads_ok && media_ok && rest_ok && loop_ok && heard.is_empty() && ipc == 0 && downloads.is_empty();
    let full = serde_json::json!({ "pass": pass, "group": group(), "control_heard": control, "media_ok": media_ok, "network_plugins_kept": kept, "ipc_calls_from_the_frame": ipc, "downloads": downloads, "engine": report.get("engine"), "report": report, "heard": heard });
    let text = serde_json::to_string_pretty(&full).unwrap_or_default();
    println!("{text}");
    let _ = std::fs::write(&c.out, text);
    let _ = std::fs::remove_dir_all(&c.dir);
    app.exit(if pass { 0 } else { 1 });
}

/// The media the probe plays (`sealed_check/probe.js`), each named after its address on the
/// listener: the blobs, then the view's own files.
const MEDIA_PROBES: [&str; 21] = [
    "hls", "hls_key", "hls_map", "hls_variant", "hls_media", "dash", "dash_template", "dash_xlink", "dash_utc", "mss", "qt_rtsp", "qt_rtspt", "qt_http", "qt_id3", "qt_udta", "mp4_rtsp", "own_hls", "own_txt", "own_mpd", "own_mss", "own_mp4",
];

/// The one part of the check this run does (`COXSWAIN_SEALED_CHECK_GROUP`), each in a process
/// of its own so a player that hangs cannot take the others with it: `viewers` (the built-in
/// viewers and the page with its scripts), `movies` (all of `main`: the movies of the app's
/// page and the files that must play; `frame`: the movie view's; `docs`: the documents'
/// viewer's), each of those alone, `probe` (the probe and all
/// its media), `escapes` (the probe without its media), or one group of the probe's media
/// alone: `refs`, `hls`, `dash` (and Smooth Streaming) or `own`.
/// How long the probe waits on each of its videos, in seconds (`COXSWAIN_SEALED_CHECK_MEDIA_WAIT`,
/// 5 by default): longer for the control, which must hear each one.
fn media_wait() -> u64 {
    std::env::var("COXSWAIN_SEALED_CHECK_MEDIA_WAIT").ok().and_then(|w| w.parse().ok()).unwrap_or(5)
}

fn group() -> Option<String> {
    std::env::var("COXSWAIN_SEALED_CHECK_GROUP").ok().filter(|g| !g.is_empty())
}

/// The group a probe's media belongs to (as probe.js's `groupOf`).
fn group_of(name: &str) -> &'static str {
    match name {
        n if n.starts_with("own_") => "own",
        n if n.starts_with("hls") => "hls",
        n if n.starts_with("dash") || n == "mss" => "dash",
        _ => "refs",
    }
}

/// The address the app's page reads a file at (`asset:`).
fn asset_url(path: &std::path::Path) -> String {
    let enc: String = path.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    if cfg!(windows) { format!("http://asset.localhost/{enc}") } else { format!("asset://localhost/{enc}") }
}

/// A QuickTime reference movie that names `to`: what the movie check must not let a player reach.
fn reference(to: &str) -> Vec<u8> {
    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
    }
    let url = [to.as_bytes(), b"\0"].concat();
    let rdrf = atom(b"rdrf", &[&[0u8; 4][..], b"url ", &(url.len() as u32).to_be_bytes(), &url].concat());
    [atom(b"ftyp", b"qt  \0\0\0\0qt  "), atom(b"moov", &atom(b"rmra", &atom(b"rmda", &rdrf)))].concat()
}

/// A tenth of a second of silence, as a WAV: what must still play.
fn wav() -> Vec<u8> {
    let data = vec![0u8; 1600];
    let mut v = Vec::new();
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&[1, 0, 1, 0]); // PCM, one channel
    v.extend_from_slice(&8000u32.to_le_bytes());
    v.extend_from_slice(&16000u32.to_le_bytes());
    v.extend_from_slice(&[2, 0, 16, 0]);
    v.extend_from_slice(b"data");
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend(data);
    v
}

/// Whether the check runs without one of the limits on media (`COXSWAIN_SEALED_CHECK_WITHOUT`,
/// a list of `plugins`, `sandbox`, `movies`, `blob`, `policy` (media-src takes any address) and
/// `proxy` (the web view gets no proxy)), to show each holds alone. Never outside the check,
/// and never in a build without the `sealed-check` feature, whatever its environment says.
pub fn without(limit: &str) -> bool {
    BUILT_IN && std::env::var_os("COXSWAIN_SEALED_CHECK").is_some() && std::env::var("COXSWAIN_SEALED_CHECK_WITHOUT").is_ok_and(|w| w.split(',').any(|l| l == limit))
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

/// Without the `sealed-check` feature, the check's variables start nothing and lift no limit.
#[cfg(all(test, not(feature = "sealed-check")))]
mod gate {
    #[test]
    fn variables_do_nothing_without_the_feature() {
        // SAFETY: only this test in the crate sets these variables, and what reads them is inert
        // in this build.
        unsafe {
            std::env::set_var("COXSWAIN_SEALED_CHECK", std::env::temp_dir().join("coxswain-sealed-gate-never-written.json"));
            std::env::set_var("COXSWAIN_SEALED_CHECK_WITHOUT", "policy,proxy,plugins,movies,blob,sandbox");
        }
        super::start();
        for limit in ["policy", "proxy", "plugins", "movies", "blob", "sandbox"] {
            assert!(!super::without(limit), "{limit} lifted");
        }
        assert!(!super::checking());
        assert!(super::DIR.get().is_none());
    }
}
