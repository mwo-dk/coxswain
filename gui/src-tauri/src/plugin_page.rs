//! A plugin's web page in a web view of its own (#1507), laid over the preview pane: on WebKitGTK
//! (FreeBSD, the other BSDs and Linux), the only engine that runs plugins' pages (`PLUGIN_VIEWS`).
//!
//! WebKitGTK runs a frame in its parent's web process, on its main thread, so a page that looped
//! for ever in a frame of the app's page stopped the whole app. Here the page has a WebKit web view
//! of its own, made in GTK beside the app's and of the same web context (the `sealed:` protocol and
//! the proxy that answers nothing are the context's), so a web process of its own. A watchdog asks
//! the page's process for an answer every second; when ten go by without one, its process is
//! ended, and the app's page says that the plugin's page stopped answering and offers to open it
//! again. The app's page keeps answering all the while.
//!
//! The seal is the frame's, and more:
//! - the page is served by its session as before (`sealed::respond`: its policy, no network, its
//!   own files and ranges alone, keys.js first);
//! - the view is not Tauri's: it has no IPC script, no invoke key and no `ipc` handler, and Tauri
//!   knows no label for it, so the app's calls refuse it (`refuse_in_pick_mode`) even if one came;
//! - it goes to its own session's pages alone, opens no window, downloads nothing, asks for no
//!   permission (camera, microphone, place, notifications), opens no file chooser, prints nothing,
//!   shows no dialog and no context menu, goes full screen never, and has WebRTC, DNS prefetching,
//!   media capture, the clipboard, storage and the inspector off, all set before it loads;
//! - its one way out is a script message (`coxswain`, which keys.js hands its posts to), sent on to
//!   the app's page as `plugin-page` events, at most `MOST_A_SECOND` a second and `MOST_BYTES`
//!   each; the app's page answers with `plugin_page_reply`.
//!
//! Keys (#1511): the page is inert until a click on it or the key that gives the preview the keys
//! (`focus_preview`, `plugin_page_focus`): until then it gets no click, wheel or pointer move, and
//! when its own script takes the focus, the app's page gets it back at once. Esc always leaves it,
//! taken here before WebKit hands it to the page. One page at a time: a new one ends the last.

use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};

/// Where the page goes, in the app's page's CSS pixels (GTK's logical ones), and whether it shows
/// (not while a menu or a dialog of the app's page lies over its place).
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub shown: bool,
}

/// The page shown now (its number), or 0: the self-check counts what is left after a stop.
static OPEN: AtomicU64 = AtomicU64::new(0);
static SEQ: AtomicU64 = AtomicU64::new(1);

/// How many plugin pages are open now (0 or 1).
pub fn open_pages() -> usize {
    usize::from(OPEN.load(Ordering::Relaxed) != 0)
}

/// Whether `url` is a page of the open session `token` (`sealed::open`): what the view may show.
fn of_session(url: &str, token: &str) -> bool {
    url.strip_prefix(crate::sealed::BASE).and_then(|r| r.strip_prefix('/')).and_then(|r| r.strip_prefix(token)).is_some_and(|r| r.starts_with("/web/")) && !token.is_empty() && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Shows the plugin's page `url` of its sealed session `token` at `place`: its number, which the
/// other calls name. The page shown before is ended.
#[tauri::command]
pub fn plugin_page_show(app: tauri::AppHandle, token: String, url: String, place: Place) -> Result<u64, String> {
    if !crate::sealed::PLUGIN_VIEWS && !crate::sealed_check::checking() {
        return Err("a plugin's web view is not available on this system".into());
    }
    if !of_session(&url, &token) || !crate::sealed::is_open(&format!("/{token}/")) {
        return Err("not a page of an open view".into());
    }
    let page = SEQ.fetch_add(1, Ordering::Relaxed);
    gtk_page::show(&app, page, token, url, place)?;
    Ok(page)
}

/// The page moves, takes another size, shows or hides.
#[tauri::command]
pub fn plugin_page_place(app: tauri::AppHandle, page: u64, place: Place) {
    gtk_page::on_main(&app, move |_| gtk_page::place(page, place));
}

/// The app's page answers the page (`{ reply }`): it gets it as a message from its parent.
#[tauri::command]
pub fn plugin_page_reply(app: tauri::AppHandle, page: u64, message: serde_json::Value) {
    gtk_page::on_main(&app, move |_| gtk_page::reply(page, &message));
}

/// The page gets the keys (`take`: Shift+F3, the `focus_preview` key), or gives them back to the
/// app's page.
#[tauri::command]
pub fn plugin_page_focus(app: tauri::AppHandle, page: u64, take: bool) {
    gtk_page::on_main(&app, move |main| gtk_page::focus(main, page, take));
}

/// The page goes: its process is ended first. The user left the file.
#[tauri::command]
pub fn plugin_page_stop(app: tauri::AppHandle, page: u64) {
    gtk_page::on_main(&app, move |main| gtk_page::stop(main, page));
}

/// What the app's page hears (`plugin-page`): a message, the keys taken or given back, the
/// page ended.
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "lowercase", tag = "kind")]
enum Said {
    /// What the page sent; `user`: while the user was in it (#1426), else it is only heard.
    Message { page: u64, data: serde_json::Value, user: bool },
    /// The page has the keys now, or not.
    Held { page: u64, held: bool },
    /// Esc left the page: the app's page has the keys.
    Left { page: u64 },
    /// The page stopped answering (or its process ended) and was closed.
    Stopped { page: u64 },
}

/// Whether the user is in the page (#1426): the app's window active, the pointer over the page or
/// the page holding the keys, and something done there in the last minute.
fn user_in(window_active: bool, over: bool, held: bool, since_act: Option<std::time::Duration>) -> bool {
    window_active && (over || held) && since_act.is_some_and(|d| d < IN_PAGE)
}

/// How long after the user last did something in the page its messages count as theirs.
const IN_PAGE: std::time::Duration = std::time::Duration::from_secs(60);
/// The seconds the page's process may go without an answer before it is ended: counted in ticks
/// of the app's own loop, so a busy app never ends a page that did answer.
const PATIENCE: u32 = 10;
/// The most messages a second the page may send to the app's page; more are dropped.
const MOST_A_SECOND: u32 = 256;
/// The largest message: a `message` of 1 MiB, as JSON, and room for its quotes.
const MOST_BYTES: usize = 2 * 1024 * 1024 + 64;

#[cfg(not(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
mod gtk_page {
    //! Plugins get no web view on macOS and Windows (`PLUGIN_VIEWS`): nothing to show.
    use super::Place;
    pub struct Main;
    pub fn show(_: &tauri::AppHandle, _: u64, _: String, _: String, _: Place) -> Result<(), String> {
        Err("a plugin's web view is not available on this system".into())
    }
    pub fn on_main(_: &tauri::AppHandle, _: impl FnOnce(&Main) + Send + 'static) {}
    pub fn place(_: u64, _: Place) {}
    pub fn reply(_: u64, _: &serde_json::Value) {}
    pub fn focus(_: &Main, _: u64, _: bool) {}
    pub fn stop(_: &Main, _: u64) {}
}

#[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
mod gtk_page {
    use super::{user_in, Place, Said, MOST_A_SECOND, MOST_BYTES, OPEN, PATIENCE};
    use gtk::glib;
    use gtk::prelude::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::Ordering;
    use std::time::Instant;
    use tauri::{Emitter, Manager};
    use webkit2gtk::{NavigationPolicyDecisionExt, PermissionRequestExt, PolicyDecisionExt, SettingsExt, URIRequestExt, UserContentManagerExt, WebViewExt};

    pub type Main = webkit2gtk::WebView;

    /// What the page's signals share.
    #[derive(Default)]
    struct State {
        /// The page has the keys (the GTK focus).
        held: Cell<bool>,
        /// The next focus the page takes is the user's: a click on it, or `focus_preview`. Kept
        /// while the app's window is away, so the page gets the keys back when it returns.
        allowed: Cell<bool>,
        over: Cell<bool>,
        acted: Cell<Option<Instant>>,
        /// Ticks the page's process has not answered the watchdog's question for.
        waiting: Cell<Option<u32>>,
        /// Messages sent this second.
        sent: Cell<u32>,
    }

    struct Page {
        page: u64,
        view: webkit2gtk::WebView,
        overlay: gtk::Overlay,
        state: Rc<State>,
        timer: Option<glib::SourceId>,
    }

    thread_local! {
        static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
        /// Where the page goes in the overlay (`get-child-position`).
        static RECT: Cell<(i32, i32, i32, i32)> = const { Cell::new((0, 0, 1, 1)) };
    }

    /// Runs `f` on GTK's thread with the app's own web view.
    pub fn on_main(app: &tauri::AppHandle, f: impl FnOnce(&Main) + Send + 'static) {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.with_webview(move |w| f(&w.inner()));
        }
    }

    fn emit(app: &tauri::AppHandle, said: Said) {
        let _ = app.emit_to("main", "plugin-page", said);
    }

    /// The overlay the app's web view is put in, so that the page can lie over it: made the first
    /// time, in the web view's place in its box.
    fn overlay(main: &Main) -> Option<gtk::Overlay> {
        let parent = main.parent()?;
        if let Ok(o) = parent.clone().downcast::<gtk::Overlay>() {
            return Some(o);
        }
        let parent = parent.downcast::<gtk::Box>().ok()?;
        let at = parent.children().iter().position(|c| c == main.upcast_ref::<gtk::Widget>())?;
        let (expand, fill, padding, pack) = parent.query_child_packing(main);
        let focused = main.has_focus();
        let overlay = gtk::Overlay::new();
        parent.remove(main);
        overlay.add(main);
        parent.add(&overlay);
        parent.set_child_packing(&overlay, expand, fill, padding, pack);
        parent.reorder_child(&overlay, at as i32);
        overlay.connect_get_child_position(|_, w| {
            w.is::<webkit2gtk::WebView>().then(|| {
                let (x, y, w, h) = RECT.with(Cell::get);
                gtk::Rectangle::new(x, y, w, h)
            })
        });
        overlay.show_all();
        if focused {
            main.grab_focus();
        }
        Some(overlay)
    }

    fn set_rect(place: Place) {
        RECT.with(|r| r.set((place.x.round() as i32, place.y.round() as i32, (place.w.round() as i32).max(1), (place.h.round() as i32).max(1))));
    }

    /// The page goes: the watchdog stops, its process is ended (a page in an endless loop stops at
    /// once), and the view leaves the overlay. The keys go back to the app's page if it had them.
    fn end(main: &Main, p: Page) {
        if let Some(t) = p.timer {
            t.remove();
        }
        let _ = OPEN.compare_exchange(p.page, 0, Ordering::Relaxed, Ordering::Relaxed);
        p.view.terminate_web_process();
        let held = p.view.has_focus();
        p.overlay.remove(&p.view);
        if held {
            main.grab_focus();
        }
    }

    /// The page `page`, taken out of its place, when it is the one shown.
    fn take(page: u64) -> Option<Page> {
        PAGE.with(|p| {
            let mut p = p.borrow_mut();
            if p.as_ref().is_some_and(|p| p.page == page) {
                p.take()
            } else {
                None
            }
        })
    }

    pub fn stop(main: &Main, page: u64) {
        if let Some(p) = take(page) {
            end(main, p);
        }
    }

    /// The page shown ended by the app: its process stopped answering, or ended by itself.
    fn stopped(app: &tauri::AppHandle, main: &Main, page: u64) {
        if let Some(p) = take(page) {
            end(main, p);
            emit(app, Said::Stopped { page });
        }
    }

    pub fn place(page: u64, place: Place) {
        PAGE.with(|p| {
            let p = p.borrow();
            let Some(p) = p.as_ref().filter(|p| p.page == page) else { return };
            set_rect(place);
            p.view.set_visible(place.shown);
            p.overlay.queue_resize();
        });
    }

    pub fn reply(page: u64, message: &serde_json::Value) {
        PAGE.with(|p| {
            let p = p.borrow();
            let Some(p) = p.as_ref().filter(|p| p.page == page) else { return };
            let Ok(data) = serde_json::to_string(message) else { return };
            // From its parent, as the frame had it: the parent of a page with no frame above it is
            // itself.
            let script = format!("dispatchEvent(new MessageEvent(\"message\", {{ data: {data}, origin: \"null\", source: window }}))");
            p.view.evaluate_javascript(&script, None, None, None::<&gtk::gio::Cancellable>, |_| {});
        });
    }

    pub fn focus(main: &Main, page: u64, take: bool) {
        PAGE.with(|p| {
            let p = p.borrow();
            let Some(p) = p.as_ref().filter(|p| p.page == page) else { return };
            if take {
                if p.view.is_visible() {
                    p.state.allowed.set(true);
                    p.state.acted.set(Some(Instant::now()));
                    p.view.grab_focus();
                }
            } else {
                p.state.allowed.set(false);
                main.grab_focus();
            }
        });
    }

    /// Whether the page may go to `uri`: its own session's pages alone.
    fn own(uri: &str, token: &str) -> bool {
        super::of_session(uri, token)
    }

    /// Whether the app's window is the active one.
    fn window_active(w: &impl IsA<gtk::Widget>) -> bool {
        w.toplevel().and_then(|t| t.downcast::<gtk::Window>().ok()).is_some_and(|t| t.is_active())
    }

    pub fn show(app: &tauri::AppHandle, page: u64, token: String, url: String, place: Place) -> Result<(), String> {
        let app = app.clone();
        let main_window = app.get_webview_window("main").ok_or("the app's window is gone")?;
        main_window
            .with_webview(move |w| {
                let main = w.inner();
                if let Some(old) = PAGE.with(|p| p.borrow_mut().take()) {
                    end(&main, old);
                }
                let Some(overlay) = overlay(&main) else { return };
                let Some(context) = main.web_context() else { return };
                let settings = webkit2gtk::Settings::new();
                settings.set_enable_webrtc(false);
                #[allow(deprecated)]
                settings.set_enable_dns_prefetching(false);
                settings.set_enable_media_stream(false);
                settings.set_javascript_can_access_clipboard(false);
                settings.set_javascript_can_open_windows_automatically(false);
                settings.set_enable_developer_extras(false);
                settings.set_enable_html5_local_storage(false);
                settings.set_enable_html5_database(false);
                settings.set_enable_page_cache(false);
                settings.set_enable_fullscreen(false);
                settings.set_enable_hyperlink_auditing(false);
                settings.set_enable_write_console_messages_to_stdout(false);
                let ucm = webkit2gtk::UserContentManager::new();
                ucm.register_script_message_handler("coxswain");
                // Not related to the app's view: a web process of its own.
                let view = webkit2gtk::WebView::builder().web_context(&context).user_content_manager(&ucm).settings(&settings).build();
                let state = Rc::new(State::default());

                // Where it may go, and nothing it may open.
                let t = token.clone();
                view.connect_decide_policy(move |_, d, kind| {
                    match kind {
                        webkit2gtk::PolicyDecisionType::NavigationAction => {
                            let to = d.downcast_ref::<webkit2gtk::NavigationPolicyDecision>().and_then(|n| n.navigation_action()).and_then(|a| a.request()).and_then(|r| r.uri().map(|u| u.to_string()));
                            if to.is_some_and(|u| own(&u, &t)) {
                                d.use_();
                            } else {
                                d.ignore();
                            }
                        }
                        // A page shows what the engine shows; anything else would be a download.
                        webkit2gtk::PolicyDecisionType::Response => match d.downcast_ref::<webkit2gtk::ResponsePolicyDecision>() {
                            Some(r) if webkit2gtk::ResponsePolicyDecisionExt::is_mime_type_supported(r) => d.use_(),
                            _ => d.ignore(),
                        },
                        _ => d.ignore(),
                    }
                    true
                });
                view.connect_create(|_, _| None);
                view.connect_permission_request(|_, r| {
                    r.deny();
                    true
                });
                view.connect_run_file_chooser(|_, r| {
                    webkit2gtk::FileChooserRequestExt::cancel(r);
                    true
                });
                view.connect_script_dialog(|_, _| true);
                view.connect_context_menu(|_, _, _, _| true);
                view.connect_print(|_, _| true);
                view.connect_enter_fullscreen(|_| true);
                view.connect_show_notification(|_, _| true);

                // Inert until the user gives it the keys: a click wakes it, and is not the page's.
                let s = state.clone();
                view.connect_button_press_event(move |v, _| {
                    s.acted.set(Some(Instant::now()));
                    if s.held.get() {
                        return glib::Propagation::Proceed;
                    }
                    s.allowed.set(true);
                    v.grab_focus();
                    glib::Propagation::Stop
                });
                let s = state.clone();
                view.connect_button_release_event(move |_, _| if s.held.get() { glib::Propagation::Proceed } else { glib::Propagation::Stop });
                let s = state.clone();
                view.connect_motion_notify_event(move |_, _| if s.held.get() { glib::Propagation::Proceed } else { glib::Propagation::Stop });
                let s = state.clone();
                view.connect_scroll_event(move |_, _| if s.held.get() { glib::Propagation::Proceed } else { glib::Propagation::Stop });
                let s = state.clone();
                view.connect_enter_notify_event(move |_, _| {
                    s.over.set(true);
                    s.acted.set(Some(Instant::now()));
                    glib::Propagation::Proceed
                });
                let s = state.clone();
                view.connect_leave_notify_event(move |_, _| {
                    s.over.set(false);
                    glib::Propagation::Proceed
                });
                // Esc always leaves it, before the page sees it.
                let (s, m, a) = (state.clone(), main.clone(), app.clone());
                view.connect_key_press_event(move |_, ev| {
                    if !s.held.get() {
                        return glib::Propagation::Stop;
                    }
                    let mods = gtk::gdk::ModifierType::MODIFIER_MASK - gtk::gdk::ModifierType::LOCK_MASK - gtk::gdk::ModifierType::MOD2_MASK;
                    if ev.keyval() == gtk::gdk::keys::constants::Escape && !ev.state().intersects(mods) {
                        s.allowed.set(false);
                        m.grab_focus();
                        emit(&a, Said::Left { page });
                        return glib::Propagation::Stop;
                    }
                    s.acted.set(Some(Instant::now()));
                    glib::Propagation::Proceed
                });
                // A focus it took by itself goes straight back.
                let (s, m, a) = (state.clone(), main.clone(), app.clone());
                view.connect_focus_in_event(move |_, _| {
                    if !s.allowed.get() {
                        let m = m.clone();
                        glib::idle_add_local_once(move || m.grab_focus());
                        return glib::Propagation::Stop;
                    }
                    s.held.set(true);
                    emit(&a, Said::Held { page, held: true });
                    glib::Propagation::Proceed
                });
                let (s, a) = (state.clone(), app.clone());
                view.connect_focus_out_event(move |v, _| {
                    if s.held.replace(false) {
                        emit(&a, Said::Held { page, held: false });
                    }
                    // Left within the app's window: a click elsewhere, Tab. Away from the window,
                    // the page gets the keys back when it returns.
                    let (s, v) = (s.clone(), v.clone());
                    glib::idle_add_local_once(move || {
                        if !v.has_focus() && window_active(&v) {
                            s.allowed.set(false);
                        }
                    });
                    glib::Propagation::Proceed
                });

                // Its one way out: messages, sent on to the app's page.
                let (s, a, v) = (state.clone(), app.clone(), view.clone());
                ucm.connect_script_message_received(Some("coxswain"), move |_, r| {
                    use javascriptcore::ValueExt;
                    let Some(value) = r.js_value() else { return };
                    if !value.is_string() || s.sent.get() >= MOST_A_SECOND {
                        return;
                    }
                    let text = value.to_str();
                    if text.len() > MOST_BYTES {
                        return;
                    }
                    let Ok(data) = serde_json::from_str::<serde_json::Value>(&text) else { return };
                    s.sent.set(s.sent.get() + 1);
                    let user = user_in(window_active(&v), s.over.get(), s.held.get(), s.acted.get().map(|t| t.elapsed()));
                    emit(&a, Said::Message { page, data, user });
                });

                // Its process ended by itself (a crash, too much memory): said as stopped.
                let (m, a) = (main.clone(), app.clone());
                view.connect_web_process_terminated(move |_, why| {
                    if why != webkit2gtk::WebProcessTerminationReason::TerminatedByApi {
                        let (m, a) = (m.clone(), a.clone());
                        glib::idle_add_local_once(move || stopped(&a, &m, page));
                    }
                });

                // The watchdog: one question a second; `PATIENCE` ticks without an answer end it.
                let (s, v, m, a) = (state.clone(), view.clone(), main.clone(), app.clone());
                let timer = glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
                    s.sent.set(0);
                    match s.waiting.get() {
                        // Ended once, from outside this tick: `end` removes the timer itself.
                        Some(n) if n >= PATIENCE => {}
                        Some(n) if n + 1 == PATIENCE => {
                            s.waiting.set(Some(PATIENCE));
                            let (m, a) = (m.clone(), a.clone());
                            glib::idle_add_local_once(move || stopped(&a, &m, page));
                        }
                        Some(n) => s.waiting.set(Some(n + 1)),
                        None => {
                            s.waiting.set(Some(0));
                            let s = s.clone();
                            v.evaluate_javascript("0", Some("coxswain-watchdog"), None, None::<&gtk::gio::Cancellable>, move |_| s.waiting.set(None));
                        }
                    }
                    glib::ControlFlow::Continue
                });

                set_rect(place);
                overlay.add_overlay(&view);
                view.set_visible(place.shown);
                view.load_uri(&url);
                OPEN.store(page, Ordering::Relaxed);
                PAGE.with(|p| *p.borrow_mut() = Some(Page { page, view, overlay, state, timer: Some(timer) }));
            })
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The view shows its own session's pages alone: not another session's, nor its files, nor
    /// the app's page, a `data:` document or the web.
    #[test]
    fn only_its_own_sessions_pages() {
        let t = "0a1b2c";
        let base = crate::sealed::BASE;
        for ok in [format!("{base}/{t}/web/index.html"), format!("{base}/{t}/web/a/b.html#x"), format!("{base}/{t}/web/index.html?q=1")] {
            assert!(of_session(&ok, t), "{ok}");
        }
        for no in [
            format!("{base}/{t}/file/0"),
            format!("{base}/{t}/keys.js"),
            format!("{base}/ffff/web/index.html"),
            format!("{base}/{t}x/web/index.html"),
            format!("{base}//web/index.html"),
            "tauri://localhost/index.html".to_string(),
            "data:text/html,<p>".to_string(),
            "about:blank".to_string(),
            "http://127.0.0.1:9/leak".to_string(),
        ] {
            assert!(!of_session(&no, t), "{no}");
        }
        assert!(!of_session(&format!("{base}//web/index.html"), ""), "no session");
        assert!(!of_session(&format!("{base}/../web/index.html"), ".."), "a token is hex");
    }

    /// A message is the user's only while they are in the page: the window active, the pointer
    /// over it or the keys in it, and something done there within the minute.
    #[test]
    fn a_message_is_the_users_only_while_they_are_in_the_page() {
        let now = Some(std::time::Duration::ZERO);
        assert!(user_in(true, true, false, now));
        assert!(user_in(true, false, true, now));
        assert!(!user_in(false, true, true, now), "another window");
        assert!(!user_in(true, false, false, now), "neither over it nor in it");
        assert!(!user_in(true, true, true, None), "nothing done there");
        assert!(!user_in(true, true, true, Some(IN_PAGE)), "too long ago");
    }
}
