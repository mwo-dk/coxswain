//! The sealed web view (`docs/plugins/interactive.md`, "Two kinds of view, negotiated"): a frame
//! that runs a viewer's own HTML and script (Netron, draw.io, later a plugin's `web/` folder) and
//! reaches nothing but what its session serves it.
//!
//! Each open view is a session with a random token. Its addresses are
//! `sealed://localhost/<token>/web/<path>` (the viewer's own files) and
//! `sealed://localhost/<token>/file/<n>` (the n-th file range handed in, read-only, with range
//! requests); on Windows `http://sealed.localhost/<token>/…`. Every answer carries a policy that
//! allows scripts, styles, pictures, fonts and fetches from that session's addresses alone, no
//! frames, no forms and no base, and sandboxes the page to scripts (no origin: no storage, no
//! reach into the app's page, none of its calls). The frame's only other way out is a message to
//! the app's page, which answers its own session only.

use coxswain_core::preview::{Files, Source};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::http::{header, Method, Request, Response, StatusCode};

/// The scheme the views are served under.
pub const SCHEME: &str = "sealed";
/// The start of every view's address, as the page loads it.
pub const BASE: &str = if cfg!(windows) { "http://sealed.localhost" } else { "sealed://localhost" };
/// The most files one view may be served besides those it opened with: a model's weights and
/// external data (as Netron's frame had).
const MAX_BESIDE: usize = 64;
/// The most parts a path beside file 0 has.
const MAX_BESIDE_DEPTH: usize = 4;
/// The documents' viewer: the most pictures and style sheets beside a page or a Markdown file,
/// and how deep below its folder (the page's frame read its whole folder before).
const MAX_BESIDE_DOCS: usize = 1024;
const MAX_BESIDE_DOCS_DEPTH: usize = 12;

/// How many files a view may add beside file 0, and how deep.
fn beside_most(root: &Root) -> (usize, usize) {
    if matches!(root, Root::Bundled("vendor/docs")) { (MAX_BESIDE_DOCS, MAX_BESIDE_DOCS_DEPTH) } else { (MAX_BESIDE, MAX_BESIDE_DEPTH) }
}
/// The most whole-file answers read at once (each up to `MAX_WHOLE` in memory): a frame asking
/// for many at a time waits (503) instead of filling the memory.
const MAX_WHOLE_AT_ONCE: usize = 2;
/// The most range answers read at once (each up to `MAX_RANGE`).
const MAX_RANGES_AT_ONCE: usize = 16;
/// The largest file of a view's own folder served (a page, a script, a style sheet).
const MAX_WEB_FILE: u64 = 64 * 1024 * 1024;
/// The most one range answer holds.
const MAX_RANGE: u64 = 16 * 1024 * 1024;
/// The most a whole-file answer holds: the largest model Netron is handed.
const MAX_WHOLE: u64 = 512 * 1024 * 1024;

/// Whether a plugin's page may run in a sealed view (`preview::PLUGIN_WEB`): not on macOS and
/// Windows, whose web views let WebRTC out past any policy. Plugins there are offered blocks
/// alone (`Offer::desktop_plugin`); this is the second gate.
pub const PLUGIN_VIEWS: bool = coxswain_core::preview::PLUGIN_WEB;

/// Where a view's own files (its page, scripts, styles) come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    /// A folder of the app's own files (`gui/public/vendor/<name>`), built into the binary.
    Bundled(&'static str),
    /// A folder on disk: a plugin package's `web/`. Nothing outside it is served, links included.
    Folder(PathBuf),
    /// One web page on disk, run with its own scripts (`page_scripts`): served as [`PAGE`], with
    /// nothing beside it, under [`page_policy`].
    Page(PathBuf),
}

/// The one path a [`Root::Page`] view serves its page at.
pub const PAGE: &str = "page.html";

/// One open view.
struct View {
    root: Root,
    files: Vec<Source>,
    /// The ranges served, by index: (file, range).
    serves: Vec<(u32, Range<u64>)>,
    /// The folder files beside file 0 may be added from (`beside`), and how many were.
    beside: Option<(PathBuf, usize)>,
    /// Its scripts may compile WebAssembly (`wasm_allowed`).
    wasm: bool,
    /// A page run with its own scripts: its answers carry [`page_policy`].
    page: bool,
}

/// Whether a view's scripts may compile WebAssembly (`'wasm-unsafe-eval'`, which lets no script
/// run text as code): only the built-in viewers that need it, Graphviz in the documents' viewer.
/// Never a plugin's folder.
fn wasm_allowed(root: &Root) -> bool {
    matches!(root, Root::Bundled("vendor/docs"))
}

fn views() -> &'static Mutex<HashMap<String, View>> {
    static VIEWS: std::sync::OnceLock<Mutex<HashMap<String, View>>> = std::sync::OnceLock::new();
    VIEWS.get_or_init(Mutex::default)
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, View>> {
    views().lock().unwrap_or_else(|e| e.into_inner())
}

/// 128 bits from the system's random source, as hex: no frame can name another's session.
fn token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system's random source");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A relative path inside a view's folder: no `..`, no root, no drive, no empty part.
fn relative(path: &str) -> Option<&str> {
    let ok = !path.is_empty() && path.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', ':', '\0']));
    ok.then_some(path)
}

/// Opens a view of `entry` (a path in `root`) serving `serves` of `files`: what a `web` block
/// names (`preview::Block::Web`, its entry text and `Arena::serves`). `beside`: the folder more
/// files may be added from (`beside`). Returns the token and the entry page's address.
pub fn open(root: Root, entry: &str, files: &Files, serves: Vec<(u32, Range<u64>)>, beside: Option<PathBuf>) -> Result<(String, String), String> {
    let entry = relative(entry).ok_or("the entry page is not a path inside the view")?;
    if let Root::Folder(dir) = &root {
        // The self-check's own probe folder: opened before the window and its proxy exist, and
        // run on Windows too, where plugins get no view (the listener judges it).
        let check = crate::sealed_check::owns(dir);
        if !PLUGIN_VIEWS && !(check && cfg!(windows)) {
            return Err("a plugin's web view is not available on this system".into());
        }
        // Where plugins get a view, the proxy that answers nothing must be in place: the policy
        // alone lets a preconnect out.
        if PLUGIN_VIEWS && !check && !cfg!(test) && !PROXIED.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("a plugin's web view needs the app's network to be closed, which it is not".into());
        }
    }
    if let Root::Page(_) = &root {
        // A stranger's scripts: only where the engine keeps them off the network, and only with
        // the proxy that answers nothing in place (the policy alone lets a preconnect out).
        if !coxswain_core::preview::PAGE_SCRIPTS {
            return Err(coxswain_core::t!("page_scripts.unavailable"));
        }
        if entry != PAGE || !serves.is_empty() || beside.is_some() {
            return Err("a page run with its scripts is served alone".into());
        }
        if !cfg!(test) && !PROXIED.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("a page's scripts need the app's network to be closed, which it is not".into());
        }
    }
    let files: Vec<Source> = (0..files.len()).filter_map(|n| files.source(n)).collect();
    let mut checked = Vec::with_capacity(serves.len());
    for (n, r) in serves {
        let Some(Source::Path(p)) = files.get(n as usize) else { return Err(format!("no file {n}")) };
        if r.start > r.end {
            return Err(format!("range {}..{} of file {n} ends before it starts", r.start, r.end));
        }
        let meta = std::fs::metadata(p).map_err(|e| e.to_string())?;
        // Only a plain file: a pipe would hold the answering thread for ever.
        if !meta.is_file() {
            return Err(format!("file {n} is not a plain file"));
        }
        let len = meta.len();
        checked.push((n, r.start.min(len)..r.end.min(len)));
    }
    let token = token();
    let url = format!("{BASE}/{token}/web/{entry}");
    let wasm = wasm_allowed(&root);
    let page = matches!(root, Root::Page(_));
    lock().insert(token.clone(), View { root, files, serves: checked, beside: beside.map(|b| (b, 0)), wasm, page });
    Ok((token, url))
}

/// Serves the file `name` beside file 0, inside the folder given at `open` and below it, whole.
/// Returns its index among the ranges served.
pub fn beside(token: &str, name: &str) -> Result<u32, String> {
    const NOT: &str = "not a file in the model's folder";
    let name = relative(name).ok_or(NOT)?;
    let (folder, most) = {
        let views = lock();
        let view = views.get(token).ok_or("no such view")?;
        let (folder, added) = view.beside.as_ref().ok_or("this view takes no other files")?;
        let most = beside_most(&view.root);
        if *added >= most.0 {
            return Err("too many files".into());
        }
        (folder.clone(), most)
    };
    // No hidden file or folder (keys, a VCS's store) and no deeper than a model's own layout
    // (a Core ML package's `Data/com.apple.CoreML/weights/weight.bin`).
    if name.split('/').any(|p| p.starts_with('.')) || name.split('/').count() > most.1 {
        return Err(NOT.into());
    }
    // Looked at outside the lock: a slow disk holds no other view's answers.
    let path = name.split('/').fold(folder.clone(), |p, s| p.join(s));
    // A link out of the folder is not followed.
    let (real, real_folder) = (path.canonicalize().map_err(|e| e.to_string())?, folder.canonicalize().map_err(|e| e.to_string())?);
    let meta = std::fs::metadata(&real).map_err(|e| e.to_string())?;
    // Hidden parts and depth judged on the path as it really is, so neither a short name
    // (`SSH~1`) nor a link inside the folder reaches `.ssh`.
    let Ok(inside) = real.strip_prefix(&real_folder) else { return Err(NOT.into()) };
    let parts: Vec<_> = inside.components().collect();
    if parts.is_empty() || parts.len() > most.1 || parts.iter().any(|c| c.as_os_str().to_string_lossy().starts_with('.')) || !meta.is_file() {
        return Err(NOT.into());
    }
    let mut views = lock();
    let view = views.get_mut(token).ok_or("no such view")?;
    let most = beside_most(&view.root).0;
    let Some((_, added)) = view.beside.as_mut() else { return Err("this view takes no other files".into()) };
    if *added >= most {
        return Err("too many files".into());
    }
    *added += 1;
    view.files.push(Source::Path(real));
    view.serves.push((view.files.len() as u32 - 1, 0..meta.len()));
    Ok(view.serves.len() as u32 - 1)
}

/// Whether an address's path (`/<token>/…`) belongs to a view that is open.
pub fn is_open(path: &str) -> bool {
    path.trim_start_matches('/').split('/').next().is_some_and(|t| lock().contains_key(t))
}

/// The view is closed: its addresses answer nothing from now on.
pub fn close(token: &str) {
    lock().remove(token);
}

/// The policy every answer of a view carries: its own addresses alone; WebAssembly only for a
/// view `wasm_allowed`. Video and sound only from the view's own files, which `file_answer`
/// checks; never from a `blob:`, whose bytes a page makes itself.
fn policy(token: &str, wasm: bool) -> String {
    let me = format!("{BASE}/{token}/");
    let wasm = if wasm { " 'wasm-unsafe-eval'" } else { "" };
    let blob = if crate::sealed_check::without("blob") { " blob:" } else { "" };
    // The self-check without the media policy (`policy`): any address, as players fetch them.
    let blob = if crate::sealed_check::without("policy") { format!("{blob} *") } else { blob.to_string() };
    format!(
        "sandbox allow-scripts; default-src 'none'; script-src {me}{wasm}; style-src {me} 'unsafe-inline'; img-src {me} data: blob:; font-src {me} data:; media-src {me}{blob}; connect-src {me}; \
         frame-src 'none'; child-src 'none'; webrtc 'block'; worker-src 'none'; object-src 'none'; manifest-src 'none'; form-action 'none'; base-uri 'none'"
    )
}

/// The policy of a page run with its own scripts (`page_scripts`): its inline scripts and styles
/// run, and nothing is loaded or sent at all, not even from its own session: pictures and fonts
/// only as `data:` and `blob:`, no fetch, no frame, worker, form, base or WebRTC. Sandboxed to
/// scripts, so it has no origin (no storage, no cookies) and opens no pop-up. `'unsafe-eval'`
/// gives a script no reach it does not have already: the page's own scripts are all untrusted.
fn page_policy() -> &'static str {
    "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src 'none'; connect-src 'none'; \
     frame-src 'none'; child-src 'none'; webrtc 'block'; worker-src 'none'; object-src 'none'; manifest-src 'none'; form-action 'none'; base-uri 'none'"
}

/// The answer to one request. `bundled` reads one of the app's own files by its path in the
/// built frontend (`vendor/netron/index.html`); `unasked` tells a file only in the cloud that the
/// user has not asked for.
pub fn respond(req: &Request<Vec<u8>>, bundled: impl Fn(&str) -> Option<Vec<u8>>, unasked: impl Fn(&Path) -> bool) -> Response<Vec<u8>> {
    let path = req.uri().path().trim_start_matches('/');
    let (token, rest) = path.split_once('/').unwrap_or((path, ""));
    let (wasm, page) = lock().get(token).map_or((false, false), |v| (v.wasm, v.page));
    let answer = || {
        Response::builder()
            .header(header::CONTENT_SECURITY_POLICY, if page { page_policy().to_string() } else { policy(token, wasm) })
            // Only the frame (no origin: "null") may read what it fetches; the app's page has no need.
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "null")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::REFERRER_POLICY, "no-referrer")
            .header("X-DNS-Prefetch-Control", "off")
            .header(header::CACHE_CONTROL, "no-store")
    };
    let status = |s: StatusCode| answer().status(s).body(Vec::new()).expect("a plain answer");
    // A fetch with a range header asks first (CORS preflight).
    if req.method() == Method::OPTIONS {
        return answer()
            .status(StatusCode::NO_CONTENT)
            .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD")
            .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "range")
            .body(Vec::new())
            .expect("a preflight answer");
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    let Ok(rest) = String::from_utf8(coxswain_core::fs::percent_decode(rest.as_bytes())) else {
        return status(StatusCode::BAD_REQUEST);
    };
    // What the request names, looked up under the lock; read after it.
    enum Wants {
        Keys,
        Web(Root, String),
        File(PathBuf, Range<u64>),
    }
    let wants = {
        let views = lock();
        let Some(view) = views.get(token) else { return status(StatusCode::NOT_FOUND) };
        // A page run with its own scripts is served alone: no keys' script either.
        if rest == "keys.js" && !view.page {
            Wants::Keys
        } else if let Some(p) = rest.strip_prefix("web/") {
            let Some(p) = relative(p) else { return status(StatusCode::FORBIDDEN) };
            Wants::Web(view.root.clone(), p.to_string())
        } else if let Some(n) = rest.strip_prefix("file/") {
            let Some((file, range)) = n.parse::<usize>().ok().and_then(|n| view.serves.get(n)) else { return status(StatusCode::NOT_FOUND) };
            let Some(Source::Path(p)) = view.files.get(*file as usize) else { return status(StatusCode::NOT_FOUND) };
            Wants::File(p.clone(), range.clone())
        } else {
            return status(StatusCode::NOT_FOUND);
        }
    };
    match wants {
        Wants::Keys => {
            let body = if req.method() == Method::HEAD { Vec::new() } else { KEYS_JS.as_bytes().to_vec() };
            answer().header(header::CONTENT_TYPE, "text/javascript").body(body).expect("the keys' answer")
        }
        Wants::Web(root, p) => {
            let body = match root {
                Root::Bundled(dir) => bundled(&format!("{dir}/{p}")),
                // The page alone, at its one path; a plain file no larger than a page.
                Root::Page(file) => (p == PAGE && std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= MAX_WEB_FILE) && !unasked(&file)).then(|| std::fs::read(&file).ok()).flatten(),
                Root::Folder(dir) => {
                    let path = p.split('/').fold(dir.clone(), |a, s| a.join(s));
                    // A link out of the folder is not followed.
                    match (path.canonicalize(), dir.canonicalize()) {
                        (Ok(real), Ok(folder)) if real.starts_with(&folder) && std::fs::metadata(&real).is_ok_and(|m| m.is_file() && m.len() <= MAX_WEB_FILE) => std::fs::read(real).ok(),
                        _ => None,
                    }
                }
            };
            let Some(body) = body else { return status(StatusCode::NOT_FOUND) };
            if !crate::sealed_check::without("movies") && coxswain_core::movie_refs::names_another(&mut std::io::Cursor::new(&body[..])).unwrap_or(true) {
                return status(StatusCode::FORBIDDEN);
            }
            let mime = if page { "text/html".to_string() } else { tauri::utils::mime_type::MimeType::parse_with_fallback(&body, &p, tauri::utils::mime_type::MimeType::OctetStream) };
            // A page run with its own scripts is a window of its own: no keys to hand to the app's page.
            let body = if req.method() == Method::HEAD { Vec::new() } else if !page && mime == "text/html" { with_keys(body, token) } else { body };
            answer().header(header::CONTENT_TYPE, mime).body(body).expect("a page's answer")
        }
        Wants::File(path, range) => {
            if unasked(&path) {
                return status(StatusCode::FORBIDDEN);
            }
            match file_answer(req, &path, range, answer()) {
                Ok(r) => r,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => status(StatusCode::NOT_FOUND),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => status(StatusCode::FORBIDDEN),
                Err(_) => status(StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
    }
}

/// The script that hands the app's keys out of a view's page (gui/sealed/keys.js).
const KEYS_JS: &str = include_str!("../../sealed/keys.js");

/// A page with the keys' script (`KEYS_JS`) put first, before any script of its own: after its
/// doctype (the page keeps its standards mode), else at its start, after a UTF-8 byte order mark.
fn with_keys(page: Vec<u8>, token: &str) -> Vec<u8> {
    let tag = format!("<script src=\"/{token}/keys.js\"></script>");
    let bom = if page.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
    let lead = bom + page[bom..].iter().take_while(|b| b.is_ascii_whitespace()).count();
    let doctype = page.len() >= lead + 9 && page[lead..lead + 9].eq_ignore_ascii_case(b"<!doctype");
    let at = match page[lead..].iter().position(|&b| b == b'>') {
        Some(end) if doctype => lead + end + 1,
        _ => bom,
    };
    [&page[..at], tag.as_bytes(), &page[at..]].concat()
}

/// A range of a file, as a file of its own: whole, or the part a range header asks for.
fn file_answer(req: &Request<Vec<u8>>, path: &Path, served: Range<u64>, resp: tauri::http::response::Builder) -> std::io::Result<Response<Vec<u8>>> {
    let mut file = std::fs::File::open(path)?;
    // The file may have shrunk since the view opened.
    let real = file.metadata()?.len();
    let served = served.start.min(real)..served.end.min(real);
    // A movie that names another address to play: the player would open it with its own means,
    // past the view's policy and its proxy.
    if !crate::sealed_check::without("movies") && coxswain_core::movie_refs::file_names_another(path, &mut file, served.clone())? {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let len = served.end.saturating_sub(served.start);
    let resp = resp.header(header::CONTENT_TYPE, "application/octet-stream").header(header::ACCEPT_RANGES, "bytes").header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "content-range, content-length");
    let ranged = req.headers().get(header::RANGE).and_then(|r| r.to_str().ok());
    let (resp, (start, end)) = match ranged.map(|r| crate::asset::range(r, len, MAX_RANGE)) {
        Some(None) => return Ok(resp.status(StatusCode::RANGE_NOT_SATISFIABLE).header(header::CONTENT_RANGE, format!("bytes */{len}")).body(Vec::new()).expect("an answer")),
        Some(Some((a, b))) if req.method() == Method::HEAD => return Ok(resp.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{len}")).header(header::CONTENT_LENGTH, b + 1 - a).body(Vec::new()).expect("an answer")),
        Some(Some((a, b))) => (resp.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{len}")), (a, b + 1)),
        None if req.method() == Method::HEAD => return Ok(resp.header(header::CONTENT_LENGTH, len).body(Vec::new()).expect("an answer")),
        None if len > MAX_WHOLE => return Ok(resp.status(StatusCode::PAYLOAD_TOO_LARGE).body(Vec::new()).expect("an answer")),
        None => (resp, (0, len)),
    };
    // An answer counts against `MAX_WHOLE_AT_ONCE` (whole) or `MAX_RANGES_AT_ONCE` (a range) until
    // it is read: a frame asking for many at once waits instead of filling the memory.
    static WHOLE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static RANGES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    struct Held(&'static std::sync::atomic::AtomicUsize);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let (count, most) = if end - start > MAX_RANGE { (&WHOLE, MAX_WHOLE_AT_ONCE) } else { (&RANGES, MAX_RANGES_AT_ONCE) };
    if count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= most {
        count.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(resp.status(StatusCode::SERVICE_UNAVAILABLE).header(header::RETRY_AFTER, "1").body(Vec::new()).expect("an answer"));
    }
    let _held = Held(count);
    let mut buf = Vec::with_capacity((end - start) as usize);
    file.seek(SeekFrom::Start(served.start + start))?;
    file.take(end - start).read_to_end(&mut buf)?;
    Ok(resp.body(buf).expect("a file's answer"))
}

/// The web view's own network goes to a proxy in this process that answers nothing: what slips
/// past a page's policy (a `preconnect`, which no engine checks against it) reaches no host and
/// asks no name server. The app's pages need no network: its files come through its own
/// protocols, and the update check and every download are Rust's. Not under `tauri dev`, whose
/// page comes from a local server. macOS: WKWebView takes a proxy only through Tauri's
/// `macos-proxy` (macOS 14 and later), not built in.
pub fn no_network<'a, R: tauri::Runtime, M: tauri::Manager<R>>(builder: tauri::WebviewWindowBuilder<'a, R, M>) -> tauri::WebviewWindowBuilder<'a, R, M> {
    // The self-check without the proxy (`proxy`), to show what the other limits hold alone.
    if tauri::is_dev() || cfg!(target_os = "macos") || crate::sealed_check::without("proxy") {
        return builder;
    }
    let Some(port) = sink() else { return builder };
    PROXIED.store(true, std::sync::atomic::Ordering::Relaxed);
    #[cfg(windows)]
    {
        // wry's own arguments, then the proxy for every address, loopback included, and WebRTC
        // only through it (no UDP of its own: the self-check heard its STUN otherwise).
        builder.additional_browser_args(&format!("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --proxy-server=http://127.0.0.1:{port} --proxy-bypass-list=<-loopback> --force-webrtc-ip-handling-policy=disable_non_proxied_udp"))
    }
    #[cfg(not(windows))]
    {
        builder.proxy_url(format!("http://127.0.0.1:{port}").parse().expect("a proxy address"))
    }
}

/// WebKitGTK: WebRTC and DNS prefetching off by setting, not by default alone (a name looked up
/// could carry what a page read; the self-check hears connections, not lookups). WKWebView and
/// WebView2 have no such switch, which is why plugins get no sealed view there.
pub fn no_webrtc(window: &tauri::WebviewWindow) {
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    let _ = window.with_webview(|w| {
        use webkit2gtk::{SettingsExt, WebViewExt};
        if let Some(s) = WebViewExt::settings(&w.inner()) {
            s.set_enable_webrtc(false);
            #[allow(deprecated)]
            s.set_enable_dns_prefetching(false);
        }
    });
    #[cfg(not(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
    let _ = window;
}

/// The plugin pages open now, by their view's token, and whether each holds the keys
/// (`sealed_held`): one at most does, and only its keys are taken (`app_keys`).
static PAGES: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());

fn pages() -> std::sync::MutexGuard<'static, BTreeMap<String, bool>> {
    PAGES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The app's page says whether a plugin's page (`token`) has the keys now; `held: null` when the
/// page is gone (SealedFrame.svelte).
#[tauri::command]
pub fn sealed_held(token: String, held: Option<bool>) {
    let mut pages = pages();
    match held {
        Some(h) => {
            if h {
                pages.values_mut().for_each(|v| *v = false);
            }
            pages.insert(token, h);
        }
        None => {
            pages.remove(&token);
        }
    }
}

/// One of the app's keys, as the app's page takes it (`fromFrame` in gui/src/frame-keys.js).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppKey {
    key: String,
    code: String,
    repeat: bool,
    ctrl_key: bool,
    shift_key: bool,
    alt_key: bool,
    meta_key: bool,
}

/// The key GTK names `name` with these modifiers, when it is one of the app's: Esc, F1-F12 and
/// the menu key with any modifier, and Ctrl+Tab (the keys keys.js hands over).
fn app_key(name: &str, ctrl: bool, shift: bool, alt: bool, meta: bool, repeat: bool) -> Option<AppKey> {
    let key = match name {
        "Escape" => "Escape",
        "Menu" => "ContextMenu",
        "Tab" | "ISO_Left_Tab" if ctrl => "Tab",
        f if f.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=12).contains(&n)) => f,
        _ => return None,
    };
    Some(AppKey { key: key.into(), code: key.into(), repeat, ctrl_key: ctrl, shift_key: shift, alt_key: alt, meta_key: meta })
}

/// A plugin's page never sees the app's keys (#1511, #1639). Its script could keep them from
/// keys.js (by a document of its own making, which runs no keys.js), so they are taken here,
/// before WebKit hands them to any page: while a plugin's page holds the keys, each goes to the
/// app's page (`sealed-key`, with the page's token), which presses it where the page sits. Esc
/// also tells every plugin view to give the keys back (`sealed-leave`) whenever one is open,
/// held or not: the belt for a page that took the focus while the window was in the background.
/// Only WebKitGTK runs plugins' pages (`PLUGIN_VIEWS`).
pub fn app_keys(window: &tauri::WebviewWindow) {
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    {
        let to = window.clone();
        let hooked = window.with_webview(move |w| {
            use gtk::gdk::ModifierType as M;
            use gtk::glib::translate::IntoGlib;
            use gtk::prelude::WidgetExt;
            use tauri::Emitter;
            // The keys held down now, by GTK's value: a press of one is a repeat until its release.
            static DOWN: Mutex<std::collections::BTreeSet<u32>> = Mutex::new(std::collections::BTreeSet::new());
            let down = || DOWN.lock().unwrap_or_else(|e| e.into_inner());
            w.inner().connect_key_release_event(move |_, ev| {
                down().remove(&ev.keyval().into_glib());
                gtk::glib::Propagation::Proceed
            });
            // When a held page last said it was in use (`sealed-busy`): once a second at most.
            static BUSY: Mutex<Option<std::time::Instant>> = Mutex::new(None);
            w.inner().connect_key_press_event(move |_, ev| {
                let m = ev.state();
                let repeat = !down().insert(ev.keyval().into_glib());
                let Some(key) = ev.keyval().name().and_then(|n| app_key(&n, m.contains(M::CONTROL_MASK), m.contains(M::SHIFT_MASK), m.contains(M::MOD1_MASK), m.intersects(M::SUPER_MASK | M::META_MASK), repeat)) else {
                    // Another key, typed into a page that holds the keys: the page is in use.
                    if let Some((token, _)) = pages().iter().find(|(_, h)| **h) {
                        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
                        if busy.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1)) {
                            *busy = Some(std::time::Instant::now());
                            let _ = to.emit("sealed-busy", serde_json::json!({ "token": token }));
                        }
                    }
                    return gtk::glib::Propagation::Proceed;
                };
                let mut pages = pages();
                if pages.is_empty() {
                    return gtk::glib::Propagation::Proceed;
                }
                let esc = key.key == "Escape";
                if esc {
                    let _ = to.emit("sealed-leave", ());
                }
                let Some((token, held)) = pages.iter_mut().find(|(_, h)| **h) else { return gtk::glib::Propagation::Proceed };
                // Esc gives the keys back: the next one is the app's, until the page says again.
                *held = !esc;
                let _ = to.emit("sealed-key", serde_json::json!({ "token": token, "key": key }));
                gtk::glib::Propagation::Stop
            });
        });
        // Without it a plugin's page would see the app's keys; it still gives them back on Esc
        // (SealedFrame.svelte), but say so.
        if let Err(e) = hooked {
            eprintln!("coxswain-gui: the app's keys are not kept from plugins' pages: {e}");
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
    let _ = window;
}

/// Whether the web view's network was sent to the proxy that answers nothing (`no_network`).
static PROXIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A listener that closes every connection at once: the web view's proxy. Its port, or none
/// when no port could be had (the web view then keeps its policies alone). One for every web view
/// the app makes (a page's scripts' window too), not a thread each.
fn sink() -> Option<u16> {
    static PORT: std::sync::OnceLock<Option<u16>> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| {
        let l = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
        let port = l.local_addr().ok()?.port();
        std::thread::spawn(move || {
            for c in l.incoming() {
                drop(c);
            }
        });
        Some(port)
    })
}

/// Tauri's script that holds the invoke key and sends the page's calls, as Tauri renders it, run
/// in the app's own page only. WebView2 adds every start-up script to every frame, whatever
/// Tauri asks (wry: "scripts are always added to subframes"), which would hand a sealed frame
/// the key; WebKit keeps it to the main frame by itself. `tauri_ipc/` holds Tauri's two scripts
/// unchanged; a test fails when the Tauri in use has others.
pub fn top_frame_ipc() -> String {
    let script = include_str!("tauri_ipc/ipc-protocol.js")
        .replace("__TEMPLATE_invoke_key__", "__INVOKE_KEY__")
        .replace("__RAW_process_ipc_message_fn__", include_str!("tauri_ipc/process-ipc-message-fn.js"))
        .replace("__TEMPLATE_os_name__", &serde_json::to_string(std::env::consts::OS).expect("a string"))
        .replace("__TEMPLATE_fetch_channel_data_command__", "\"plugin:__TAURI_CHANNEL__|fetch\"");
    // Nor a page run with its own scripts in a window of its own (`page_scripts`), whose top frame
    // is a sealed address: it gets no key.
    format!("if (window === window.top && location.protocol !== \"sealed:\" && location.host !== \"sealed.localhost\") {{\n{script}\n}}\n")
}

/// The app's built-in files, shared between Tauri and this protocol: looked up by their exact
/// path (Tauri's own resolver answers a missing one with the app's `index.html`).
pub struct Shared(pub std::sync::Arc<dyn tauri::Assets<tauri::Wry>>);
/// Nothing: what the context holds for the moment its assets are taken out to be shared.
pub struct NoAssets;

impl tauri::Assets<tauri::Wry> for Shared {
    fn get(&self, key: &tauri::utils::assets::AssetKey) -> Option<std::borrow::Cow<'_, [u8]>> {
        self.0.get(key)
    }
    fn iter(&self) -> Box<tauri::utils::assets::AssetsIter<'_>> {
        self.0.iter()
    }
    fn csp_hashes(&self, html_path: &tauri::utils::assets::AssetKey) -> Box<dyn Iterator<Item = tauri::utils::assets::CspHash<'_>> + '_> {
        self.0.csp_hashes(html_path)
    }
}

impl tauri::Assets<tauri::Wry> for NoAssets {
    fn get(&self, _: &tauri::utils::assets::AssetKey) -> Option<std::borrow::Cow<'_, [u8]>> {
        None
    }
    fn iter(&self) -> Box<tauri::utils::assets::AssetsIter<'_>> {
        Box::new(std::iter::empty())
    }
    fn csp_hashes(&self, _: &tauri::utils::assets::AssetKey) -> Box<dyn Iterator<Item = tauri::utils::assets::CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

/// One of the app's own files for a view: from the binary, or under `tauri dev` (which embeds
/// none) from `gui/public`.
pub fn bundled(assets: &dyn tauri::Assets<tauri::Wry>, path: &str) -> Option<Vec<u8>> {
    if let Some(b) = assets.get(&path.into()) {
        return Some(b.into_owned());
    }
    // The documents' viewer is built (`npm run build`), not kept in `gui/public`.
    let gui = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    tauri::is_dev().then(|| std::fs::read(gui.join("public").join(path)).or_else(|_| std::fs::read(gui.join("dist").join(path))).ok()).flatten()
}

/// The built-in viewers that run sealed, by name: draw.io opened by the page, the documents'
/// viewer as a preview session's `web` view (`blocks::preview_web`). Netron is the model
/// session's `web` view (`blocks::preview_open`).
pub(crate) fn viewer(name: &str) -> Option<&'static str> {
    match name {
        "drawio" => Some("vendor/drawio"),
        "docs" => Some("vendor/docs"),
        _ => None,
    }
}

/// What the page gets back for a view it opened.
#[derive(serde::Serialize)]
pub struct Opened {
    pub(crate) token: String,
    pub(crate) url: String,
}

/// Opens a built-in viewer sealed over no file: draw.io, its diagram sent by message.
#[tauri::command]
pub async fn sealed_open(viewer: String) -> Result<Opened, String> {
    let root = Root::Bundled(self::viewer(&viewer).ok_or("no such viewer")?);
    tauri::async_runtime::spawn_blocking(move || open(root, "index.html", &Files::default(), vec![], None)).await.map_err(|e| e.to_string())?.map(|(token, url)| Opened { token, url })
}

/// Serves a file beside a view's file 0 (`beside`): its index among the files served.
#[tauri::command]
pub async fn sealed_beside(token: String, name: String) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || beside(&token, &name)).await.map_err(|e| e.to_string())?
}

/// The view is gone.
#[tauri::command]
pub fn sealed_close(token: String) {
    pages().remove(&token);
    close(&token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_keys_from_gtk() {
        let k = |n: &str, ctrl: bool, shift: bool| app_key(n, ctrl, shift, false, false, false).map(|k| (k.key, k.ctrl_key, k.shift_key));
        assert_eq!(k("Escape", false, false), Some(("Escape".into(), false, false)));
        assert_eq!(k("F1", false, false), Some(("F1".into(), false, false)));
        assert_eq!(k("F12", false, true), Some(("F12".into(), false, true)));
        assert_eq!(k("Menu", false, false), Some(("ContextMenu".into(), false, false)));
        assert_eq!(k("Tab", true, false), Some(("Tab".into(), true, false)));
        assert_eq!(k("ISO_Left_Tab", true, true), Some(("Tab".into(), true, true)), "Ctrl+Shift+Tab");
        assert!(app_key("F8", false, false, false, false, true).is_some_and(|k| k.repeat), "a key held down says so");
        for (n, ctrl) in [("Tab", false), ("F13", false), ("F0", false), ("Fx", false), ("a", true), ("Return", false), ("ISO_Left_Tab", false)] {
            assert_eq!(k(n, ctrl, false), None, "{n} stays the page's");
        }
    }

    #[test]
    fn one_page_holds_the_keys_by_its_token() {
        let held = || pages().iter().filter(|(_, h)| **h).map(|(t, _)| t.clone()).collect::<Vec<_>>();
        sealed_held("test-a".into(), Some(true));
        sealed_held("test-b".into(), Some(false));
        assert_eq!(held(), ["test-a"], "a second view that opens does not take them");
        sealed_held("test-b".into(), Some(true));
        assert_eq!(held(), ["test-b"]);
        sealed_held("test-a".into(), None);
        assert_eq!(held(), ["test-b"], "the first going leaves the second's alone");
        sealed_held("test-b".into(), None);
        assert!(!pages().keys().any(|t| t.starts_with("test-")));
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-test-sealed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn get(url: &str, range: Option<&str>) -> Request<Vec<u8>> {
        let mut r = Request::builder().uri(url);
        if let Some(v) = range {
            r = r.header("range", v);
        }
        r.body(Vec::new()).unwrap()
    }

    fn ask(url: &str, range: Option<&str>) -> Response<Vec<u8>> {
        respond(&get(url, range), |p| (p == "vendor/x/index.html").then(|| b"<!doctype html>".to_vec()), |_| false)
    }

    /// A view serves its ranges read-only, by range, clamped to what it was handed, and nothing
    /// once closed; every answer carries the policy of that view alone.
    #[test]
    fn a_view_serves_its_ranges_and_nothing_else() {
        let d = dir("ranges");
        let f = d.join("model.bin");
        std::fs::write(&f, b"0123456789").unwrap();
        std::fs::write(d.join("secret"), b"no").unwrap();
        let (token, url) = open(Root::Bundled("vendor/x"), "index.html", &Files::path(&f), vec![(0, 0..10), (0, 2..6), (0, 8..99)], None).unwrap();
        assert_eq!(url, format!("{BASE}/{token}/web/index.html"));
        let base = format!("sealed://localhost/{token}");
        let r = ask(&url.replace(BASE, "sealed://localhost"), None);
        assert_eq!((r.status(), String::from_utf8(r.body().clone()).unwrap()), (StatusCode::OK, format!("<!doctype html><script src=\"/{token}/keys.js\"></script>")));
        assert_eq!(r.headers()[header::CONTENT_TYPE], "text/html");
        let csp = r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.starts_with("sandbox allow-scripts; default-src 'none'"), "{csp}");
        assert!(csp.contains(&format!("connect-src {BASE}/{token}/;")), "{csp}");
        assert_eq!(ask(&format!("{base}/file/0"), None).body().as_slice(), b"0123456789");
        assert_eq!(ask(&format!("{base}/file/1"), None).body().as_slice(), b"2345");
        assert_eq!(ask(&format!("{base}/file/2"), None).body().as_slice(), b"89", "clamped to the file");
        let r = ask(&format!("{base}/file/1"), Some("bytes=1-2"));
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::PARTIAL_CONTENT, &b"34"[..]));
        assert_eq!(r.headers()[header::CONTENT_RANGE], "bytes 1-2/4");
        assert_eq!(ask(&format!("{base}/file/1"), Some("bytes=-1")).body().as_slice(), b"5");
        let head = Request::builder().method("HEAD").uri(format!("{base}/file/1")).header("range", "bytes=1-2").body(Vec::new()).unwrap();
        let r = respond(&head, |_| None, |_| false);
        assert_eq!((r.status(), r.body().len()), (StatusCode::PARTIAL_CONTENT, 0), "HEAD reads nothing");
        assert_eq!(r.headers()[header::CONTENT_LENGTH], "2");
        assert_eq!(ask(&format!("{base}/file/1"), Some("bytes=4-")).status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(ask(&format!("{base}/file/3"), None).status(), StatusCode::NOT_FOUND);
        assert_eq!(ask(&format!("{base}/web/../file/0"), None).status(), StatusCode::FORBIDDEN);
        assert_eq!(ask(&format!("{base}/web/%2E%2E/x"), None).status(), StatusCode::FORBIDDEN);
        assert_eq!(ask(&format!("{base}/web/other.html"), None).status(), StatusCode::NOT_FOUND);
        assert_eq!(ask("sealed://localhost/0123/file/0", None).status(), StatusCode::NOT_FOUND, "another token");
        let post = Request::builder().method("POST").uri(format!("{base}/file/0")).body(Vec::new()).unwrap();
        assert_eq!(respond(&post, |_| None, |_| false).status(), StatusCode::METHOD_NOT_ALLOWED);
        let pre = Request::builder().method("OPTIONS").uri(format!("{base}/file/0")).body(Vec::new()).unwrap();
        assert_eq!(respond(&pre, |_| None, |_| false).headers()[header::ACCESS_CONTROL_ALLOW_HEADERS], "range");
        assert_eq!(respond(&get(&format!("{base}/file/0"), None), |_| None, |_| true).status(), StatusCode::FORBIDDEN, "only in the cloud");
        close(&token);
        assert_eq!(ask(&format!("{base}/file/0"), None).status(), StatusCode::NOT_FOUND);
        assert!(open(Root::Bundled("vendor/x"), "../index.html", &Files::path(&f), vec![], None).is_err());
        assert!(open(Root::Bundled("vendor/x"), "index.html", &Files::path(&f), vec![(1, 0..1)], None).is_err());
        #[allow(clippy::reversed_empty_ranges)]
        let inverted = vec![(0, 6..2)];
        assert!(open(Root::Bundled("vendor/x"), "index.html", &Files::path(&f), inverted, None).is_err(), "a range that ends before it starts");
        assert!(open(Root::Bundled("vendor/x"), "index.html", &Files::path(&d), vec![(0, 0..1)], None).is_err(), "a folder is no file");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A plugin's page gets no sealed view on macOS; a built-in viewer does.
    #[test]
    fn plugin_views_only_where_they_are_sealed() {
        let d = dir("macos");
        std::fs::write(d.join("index.html"), b"<p>").unwrap();
        let plugin = open(Root::Folder(d.clone()), "index.html", &Files::default(), vec![], None);
        assert_eq!(plugin.is_ok(), PLUGIN_VIEWS);
        let (token, _) = open(Root::Bundled("vendor/x"), "index.html", &Files::default(), vec![], None).unwrap();
        close(&token);
        if let Ok((t, _)) = plugin {
            close(&t);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// WebAssembly only for the built-in viewer that needs it; never a plugin's folder, whatever
    /// it is named.
    #[test]
    fn only_the_documents_viewer_compiles_webassembly() {
        let d = dir("wasm");
        std::fs::write(d.join("index.html"), b"<p>").unwrap();
        // None: a plugin's folder where plugins get no sealed view (macOS).
        let csp = |root: Root| {
            let (token, url) = open(root, "index.html", &Files::default(), vec![], None).ok()?;
            let r = respond(&get(&url.replace(BASE, "sealed://localhost"), None), |_| Some(b"<p>".to_vec()), |_| false);
            close(&token);
            Some(r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_string())
        };
        assert!(csp(Root::Bundled("vendor/docs")).unwrap().contains("'wasm-unsafe-eval'"));
        for root in [Root::Bundled("vendor/netron"), Root::Bundled("vendor/drawio"), Root::Folder(d.clone()), Root::Folder(d.join("vendor/docs"))] {
            let c = csp(root.clone());
            assert_eq!(c.is_some(), PLUGIN_VIEWS || matches!(root, Root::Bundled(_)), "{root:?}");
            let c = c.unwrap_or_default();
            assert!(!c.contains("wasm") && !c.contains("unsafe-eval"), "{root:?}: {c}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every page of a view runs the keys' script before its own (#1511), in the mode it asked
    /// for; the script itself is served from the view's own addresses, and nothing else is changed.
    #[test]
    fn a_page_gets_the_keys_script_first() {
        let tag = "<script src=\"/t/keys.js\"></script>";
        let put = |page: &str| String::from_utf8(with_keys(page.as_bytes().to_vec(), "t")).unwrap();
        assert_eq!(put("<!DOCTYPE html>\n<script>x</script>"), format!("<!DOCTYPE html>{tag}\n<script>x</script>"));
        assert_eq!(put("  \n<!doctype html><p>"), format!("  \n<!doctype html>{tag}<p>"));
        assert_eq!(put("<script>x</script>"), format!("{tag}<script>x</script>"));
        assert_eq!(put("\u{feff}<!doctype html><p>"), format!("\u{feff}<!doctype html>{tag}<p>"));
        assert_eq!(put(""), tag);
        assert_eq!(put("<!doctype"), format!("{tag}<!doctype"), "no end to the doctype: first of all");

        // Served from a folder's view, which only a plugin gets, and not on every system.
        if !PLUGIN_VIEWS {
            return;
        }
        let d = dir("keys");
        std::fs::write(d.join("index.html"), b"<!doctype html><script src=a.js></script>").unwrap();
        std::fs::write(d.join("a.js"), b"<!doctype").unwrap();
        let (token, url) = open(Root::Folder(d.clone()), "index.html", &Files::default(), vec![], None).unwrap();
        let body = |u: &str| String::from_utf8(ask(u, None).into_body()).unwrap();
        assert_eq!(body(&url), format!("<!doctype html><script src=\"/{token}/keys.js\"></script><script src=a.js></script>"));
        assert_eq!(body(&url.replace("index.html", "a.js")), "<!doctype", "a script is left as it is");
        let keys = ask(&format!("{BASE}/{token}/keys.js"), None);
        assert_eq!((keys.status(), keys.headers()[header::CONTENT_TYPE].to_str().unwrap()), (StatusCode::OK, "text/javascript"));
        assert_eq!(keys.body().as_slice(), KEYS_JS.as_bytes());
        assert!(keys.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("sandbox"));
        close(&token);
        assert_eq!(ask(&format!("{BASE}/{token}/keys.js"), None).status(), StatusCode::NOT_FOUND, "only for an open view");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A page run with its own scripts is served alone, at its one path, under the policy that
    /// runs its inline scripts and loads nothing, its own session included; only where page
    /// scripts may run at all.
    #[test]
    fn a_page_with_its_scripts_is_served_alone() {
        let d = dir("page");
        let f = d.join("report.html");
        std::fs::write(&f, b"<p>hi<script>search()</script>").unwrap();
        std::fs::write(d.join("style.css"), b"p {}").unwrap();
        let opened = open(Root::Page(f.clone()), PAGE, &Files::default(), vec![], None);
        if !coxswain_core::preview::PAGE_SCRIPTS {
            assert!(opened.is_err());
            return std::fs::remove_dir_all(&d).unwrap();
        }
        let (token, url) = opened.unwrap();
        assert_eq!(url, format!("{BASE}/{token}/web/{PAGE}"));
        let base = format!("sealed://localhost/{token}");
        let r = ask(&format!("{base}/web/{PAGE}"), None);
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::OK, &b"<p>hi<script>search()</script>"[..]));
        assert_eq!(r.headers()[header::CONTENT_TYPE], "text/html");
        let csp = r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.starts_with("sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval';"), "{csp}");
        for part in ["connect-src 'none'", "frame-src 'none'", "worker-src 'none'", "form-action 'none'", "base-uri 'none'", "webrtc 'block'", "img-src data: blob:;", "media-src 'none'"] {
            assert!(csp.contains(part), "{part}: {csp}");
        }
        assert!(!csp.contains(&token) && !csp.contains("sealed") && !csp.contains("wasm"), "nothing from its own session either: {csp}");
        for path in ["web/style.css", "web/report.html", "file/0", "web/../web/page.html", "keys.js"] {
            assert_ne!(ask(&format!("{base}/{path}"), None).status(), StatusCode::OK, "{path}");
        }
        assert_eq!(respond(&get(&format!("{base}/web/{PAGE}"), None), |_| None, |_| true).status(), StatusCode::NOT_FOUND, "only in the cloud");
        close(&token);
        assert_eq!(ask(&format!("{base}/web/{PAGE}"), None).status(), StatusCode::NOT_FOUND, "closed");
        assert!(open(Root::Page(f.clone()), "index.html", &Files::default(), vec![], None).is_err());
        assert!(open(Root::Page(f.clone()), PAGE, &Files::path(&f), vec![(0, 0..1)], None).is_err(), "nothing served beside it");
        assert!(open(Root::Page(f.clone()), PAGE, &Files::default(), vec![], Some(d.clone())).is_err(), "no folder to add from");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The copy of Tauri's invoke script is the Tauri in use's, so only the top-frame guard differs.
    #[test]
    fn the_invoke_script_is_tauris_own() {
        let out = std::process::Command::new(env!("CARGO")).args(["metadata", "--format-version", "1", "--locked"]).current_dir(env!("CARGO_MANIFEST_DIR")).output().expect("cargo metadata");
        let meta: serde_json::Value = serde_json::from_slice(&out.stdout).expect("its JSON");
        let tauri = meta["packages"].as_array().unwrap().iter().find(|p| p["name"] == "tauri").expect("tauri in the tree");
        let dir = Path::new(tauri["manifest_path"].as_str().unwrap()).parent().unwrap().join("scripts");
        for (name, ours) in [("ipc-protocol.js", include_str!("tauri_ipc/ipc-protocol.js")), ("process-ipc-message-fn.js", include_str!("tauri_ipc/process-ipc-message-fn.js"))] {
            // Line ends as git checked them out (CRLF on a Windows checkout) do not count.
            let lf = |s: &str| s.replace("\r\n", "\n");
            assert_eq!(lf(&std::fs::read_to_string(dir.join(name)).unwrap()), lf(ours), "Tauri's {name} changed: copy it into gui/src-tauri/src/tauri_ipc/");
        }
        let s = top_frame_ipc();
        assert!(s.starts_with("if (window === window.top && location.protocol !== \"sealed:\" && location.host !== \"sealed.localhost\") {") && s.contains("__INVOKE_KEY__") && !s.contains("__TEMPLATE_") && !s.contains("__RAW_"));
    }

    /// Files beside the model come only from its folder and below, links out of it refused, at
    /// most `MAX_BESIDE`; a plugin's folder serves nothing outside it either.
    #[test]
    #[cfg_attr(any(target_os = "macos", windows), ignore = "no plugin views on macOS and Windows")]
    fn files_beside_and_a_folder_stay_inside() {
        let d = dir("beside");
        let (models, web) = (d.join("models"), d.join("web"));
        std::fs::create_dir_all(models.join("sub")).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(models.join("m.onnx"), b"model").unwrap();
        std::fs::write(models.join("sub/w.bin"), b"weights").unwrap();
        std::fs::write(d.join("secret"), b"no").unwrap();
        std::fs::write(web.join("index.html"), b"<p>hi").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("secret"), models.join("link")).unwrap();
            std::os::unix::fs::symlink(d.join("secret"), web.join("link")).unwrap();
        }
        let (token, _) = open(Root::Folder(web.clone()), "index.html", &Files::path(models.join("m.onnx")), vec![(0, 0..5)], Some(models.clone())).unwrap();
        let base = format!("sealed://localhost/{token}");
        let n = beside(&token, "sub/w.bin").unwrap();
        assert_eq!(ask(&format!("{base}/file/{n}"), None).body().as_slice(), b"weights");
        std::fs::create_dir_all(models.join(".ssh")).unwrap();
        std::fs::write(models.join(".ssh/id"), b"key").unwrap();
        std::fs::create_dir_all(models.join("a/b/c/d")).unwrap();
        std::fs::write(models.join("a/b/c/d/e"), b"deep").unwrap();
        for bad in ["../secret", "/etc/passwd", "sub/../../secret", "C:/x", "sub\\..\\..\\secret", "", ".ssh/id", "a/b/c/d/e"] {
            assert!(beside(&token, bad).is_err(), "{bad}");
        }
        #[cfg(unix)]
        {
            assert!(beside(&token, "link").is_err(), "a link out of the folder");
            std::os::unix::fs::symlink(models.join(".ssh"), models.join("keys")).unwrap();
            assert!(beside(&token, "keys/id").is_err(), "a link inside the folder to a hidden one");
            assert_eq!(ask(&format!("{base}/web/link"), None).status(), StatusCode::NOT_FOUND);
        }
        assert_eq!(ask(&format!("{base}/web/index.html"), None).body().as_slice(), format!("<script src=\"/{token}/keys.js\"></script><p>hi").as_bytes());
        for _ in 1..MAX_BESIDE {
            beside(&token, "sub/w.bin").unwrap();
        }
        assert!(beside(&token, "sub/w.bin").is_err(), "at most {MAX_BESIDE}");
        close(&token);
        assert!(beside(&token, "sub/w.bin").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
