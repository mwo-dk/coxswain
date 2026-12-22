//! *Run this page's scripts* (#1565): an HTML file's own scripts, run only when the user asks,
//! for that one file, in a sealed view of their own (`docs/previews/html-scripts.md`).
//!
//! The view is a window with a web view of its own, so a web process of its own: a page that
//! loops for ever stops that window, never the app's page (#1507), and stopping ends its process
//! first. It is served the page alone (`sealed::Root::Page`), under `sealed::page_policy`: inline
//! scripts and styles run, nothing is loaded or sent, and the page has no origin. Its window
//! goes to its own address and nowhere else, opens no other window, downloads nothing, has
//! WebRTC and media capture off and the network sent to the proxy that answers nothing; it gets
//! no invoke key (`sealed::top_frame_ipc`) and the app's calls refuse it by its label (`main.rs`).
//! The app's page stops it when the user leaves the file.

use crate::sealed;
use coxswain_core::preview::Files;
use coxswain_core::t;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

/// The start of the window's label: no capability names it, and the app's calls refuse every
/// web view but `main`.
const LABEL: &str = "page-scripts";

/// The page whose scripts run now: its file, its view's token and its window's label.
struct Running {
    path: PathBuf,
    token: String,
    label: String,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stops the scripts running, if any: the window's web process is ended first, so a page in an
/// endless loop stops at once, then the window and its view go. The page's file, when one ran.
pub fn stop(app: &tauri::AppHandle) -> Option<PathBuf> {
    let was = running().take()?;
    if let Some(w) = app.get_webview_window(&was.label) {
        #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
        let _ = w.with_webview(|v| {
            use webkit2gtk::WebViewExt;
            v.inner().terminate_web_process();
        });
        let _ = w.destroy();
    }
    sealed::close(&was.token);
    Some(was.path)
}

/// WebKitGTK: the page's web view captures no camera, microphone or screen and reads no
/// clipboard (`sealed::no_webrtc` turns WebRTC and name lookups ahead of time off).
fn page_settings(window: &tauri::WebviewWindow) {
    sealed::no_webrtc(window);
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    let _ = window.with_webview(|w| {
        use webkit2gtk::{SettingsExt, WebViewExt};
        if let Some(s) = WebViewExt::settings(&w.inner()) {
            s.set_enable_media_stream(false);
            s.set_javascript_can_access_clipboard(false);
            s.set_javascript_can_open_windows_automatically(false);
        }
    });
}

/// Whether `url` is the page's own address, a part of it (`#results`) too.
fn own(url: &tauri::Url, page: &tauri::Url) -> bool {
    let mut u = url.clone();
    u.set_fragment(None);
    u == *page
}

/// Runs the scripts of the page at `path` in their sealed window, or stops them when that page's
/// run already: whether they run now. Another page's stop first.
#[tauri::command]
pub async fn page_scripts(app: tauri::AppHandle, path: String) -> Result<bool, String> {
    let path = PathBuf::from(path);
    if running().as_ref().is_some_and(|r| r.path == path) {
        stop(&app);
        return Ok(false);
    }
    stop(&app);
    if !coxswain_core::viewers::is_page(&path) || !path.is_file() {
        return Err(t!("page_scripts.not_page"));
    }
    let p = path.clone();
    let (token, url) = tauri::async_runtime::spawn_blocking(move || sealed::open(sealed::Root::Page(p), sealed::PAGE, &Files::default(), vec![], None)).await.map_err(|e| e.to_string())??;
    let page = url.parse::<tauri::Url>().map_err(|e| e.to_string())?;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // A label of its own each time: the last window may not be gone yet.
    let label = format!("{LABEL}-{}", SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let to = page.clone();
    let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::CustomProtocol(page))
        .title(t!("page_scripts.window", "name" => name))
        .inner_size(1000.0, 760.0)
        .on_navigation(move |u| own(u, &to))
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_download(|_, _| false);
    if crate::sealed_check::checking() {
        builder = builder.on_document_title_changed(|_, title| crate::sealed_check::page_said(&title));
    }
    let window = match sealed::no_network(builder).build() {
        Ok(w) => w,
        Err(e) => {
            sealed::close(&token);
            return Err(e.to_string());
        }
    };
    page_settings(&window);
    *running() = Some(Running { path, token: token.clone(), label });
    // Closed by the user: its view closes with it.
    window.on_window_event(move |e| {
        if matches!(e, tauri::WindowEvent::Destroyed) {
            let mut r = running();
            if r.as_ref().is_some_and(|r| r.token == token) {
                *r = None;
                sealed::close(&token);
            }
        }
    });
    Ok(true)
}

/// The page's scripts stop: the user left its file, or the app's page asks for the page that runs.
/// The file whose scripts ran, if any.
#[tauri::command]
pub fn page_scripts_stop(app: tauri::AppHandle) -> Option<String> {
    stop(&app).map(|p| p.to_string_lossy().into_owned())
}

/// The file whose scripts run now, if any.
#[tauri::command]
pub fn page_scripts_running() -> Option<String> {
    running().as_ref().map(|r| r.path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window goes to the page's own address, a part of it too, and nowhere else: not another
    /// session's, nor another path of its own, nor a `data:` or web address.
    #[test]
    fn the_window_stays_on_its_page() {
        let page: tauri::Url = "sealed://localhost/0a1b/web/page.html".parse().unwrap();
        for ok in ["sealed://localhost/0a1b/web/page.html", "sealed://localhost/0a1b/web/page.html#results"] {
            assert!(own(&ok.parse().unwrap(), &page), "{ok}");
        }
        for no in [
            "sealed://localhost/0a1b/web/page.html?x=1",
            "sealed://localhost/0a1b/file/0",
            "sealed://localhost/ffff/web/page.html",
            "asset://localhost/home/me/.ssh/id_ed25519",
            "tauri://localhost/index.html",
            "data:text/html,<p>",
            "blob:null/1234",
            "about:blank",
            "http://127.0.0.1:9/leak",
            "https://example.org/",
        ] {
            assert!(!own(&no.parse().unwrap(), &page), "{no}");
        }
    }
}
