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
//!   the app's page as `plugin-page` events, at most `MOST_A_SECOND` a second and `MOST_UNITS`
//!   long each (a page that sends more is ended); the app's page answers with `plugin_page_reply`;
//! - it goes when its sealed session closes, whatever the app's page does.
//!
//! Keys (#1511): the page is inert until a click on it or the key that gives the preview the keys
//! (`focus_preview`, `plugin_page_focus`): until then it gets no click, wheel or pointer move, and
//! when its own script takes the focus, the app's page gets it back at once; one that keeps taking
//! it is closed (`stealing`, #1639). Esc always leaves it, and the app's other keys (the function
//! keys, the menu key, Ctrl+Tab) go to the app's page, all taken here before WebKit hands them to
//! the page. One page at a time: a new one ends the last.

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

/// How many plugin pages' processes WebKit said were ended by the app (the self-check).
static KILLED: AtomicU64 = AtomicU64::new(0);

/// How many plugin pages' processes the app has ended so far, as WebKit says.
pub fn ended_processes() -> u64 {
    KILLED.load(Ordering::Relaxed)
}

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
    gtk_page::on_main(&app, move |main| gtk_page::place(main, page, place));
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

/// The self-check's keys (`sealed_check_keys`): "a", then F1 (one of the app's), pressed and let
/// go on the page `page`, as a page holding the keys gets them (`held`) or as one that does not.
pub fn check_keys(app: &tauri::AppHandle, page: u64, held: bool) {
    gtk_page::on_main(app, move |_| gtk_page::keys(page, held));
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
    /// The page stopped answering (or its process ended, or it sent too much) and was closed;
    /// `held`: it had the keys then; `stole`: closed for taking the keys by itself (`stealing`).
    Stopped { page: u64, held: bool, stole: bool },
    /// One of the app's keys (`sealed::app_key`), pressed in the page while it holds the keys:
    /// taken before the page sees it, for the app's page to press where the page sits.
    Key { page: u64, key: crate::sealed::AppKey },
}

/// A page that takes the keys by itself this many times within `STEAL_SPAN` is closed (#1639),
/// and so is one that takes them `STEALS_SINCE_GIVEN` times, however slowly, since the user last
/// gave it the keys. Each steal is given back at once, but takes the focus from where it was.
const STEALS: usize = 3;
const STEAL_SPAN: std::time::Duration = std::time::Duration::from_secs(5);
const STEALS_SINCE_GIVEN: u32 = 5;

/// One more steal at `now`: `times` keeps those within `STEAL_SPAN`, `given` counts those since the
/// user gave the page the keys. True when the page is closed for it.
fn stealing(times: &mut Vec<std::time::Instant>, given: &mut u32, now: std::time::Instant) -> bool {
    times.retain(|t| now.duration_since(*t) < STEAL_SPAN);
    times.push(now);
    *given += 1;
    times.len() >= STEALS || *given >= STEALS_SINCE_GIVEN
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
/// The most messages a second the page may send to the app's page: more are dropped, and a page
/// that sends more in `FLOOD_TICKS` seconds in a row is ended.
const MOST_A_SECOND: u32 = 256;
/// The seconds in a row a page may send more than `MOST_A_SECOND` before it is ended.
const FLOOD_TICKS: u32 = 3;
/// The longest message, in JavaScript's units (UTF-16): a `message` of 1 MiB, as JSON, and room
/// for its quotes and escapes.
const MOST_UNITS: f64 = (2 * 1024 * 1024 + 64) as f64;
/// The most a second the page's messages may hold together, in the same units: two of the longest
/// (about 4 MiB of text). A page that sends more is ended (the app's page reads every message).
const MOST_UNITS_A_SECOND: f64 = 2.0 * MOST_UNITS;

/// The units the page may send since the count was last reset `secs` whole seconds ago: a second's
/// worth for each, so a page is not ended for what it sent while the app's loop was held up.
fn budget(secs: u64) -> f64 {
    MOST_UNITS_A_SECOND * secs.max(1) as f64
}

/// What a message from the page does.
#[derive(Debug, PartialEq)]
enum Heard {
    /// Sent on to the app's page.
    Pass,
    /// Not a text, or one more than `MOST_A_SECOND` this second (its length not even asked):
    /// dropped.
    Drop,
    /// Longer than a message may be, or past the `budget`: the page is ended.
    End,
}

/// What the `sent`-th message since the count was reset (it counted) of `units` length (none: not
/// a text, or not asked) does, `before` units having come since, of `budget`.
fn heard(sent: u32, before: f64, budget: f64, units: Option<f64>) -> Heard {
    match units {
        _ if sent > MOST_A_SECOND => Heard::Drop,
        Some(n) if n.is_nan() || n > MOST_UNITS || before + n > budget => Heard::End,
        Some(_) => Heard::Pass,
        None => Heard::Drop,
    }
}

/// At the end of a second in which `sent` messages came, after `over` seconds in a row of too many:
/// the seconds in a row now, and whether the page is ended for it.
fn flooded(over: u32, sent: u32) -> (u32, bool) {
    let over = if sent > MOST_A_SECOND { over + 1 } else { 0 };
    (over, over >= FLOOD_TICKS)
}

/// What the watchdog does on a tick.
#[derive(Debug, PartialEq)]
enum Tick {
    /// Ask the page's process for an answer.
    Ask,
    /// Wait for the answer asked for.
    Nothing,
    /// No answer for `PATIENCE` ticks: the page is ended, and the app's page told.
    End,
    /// The page's sealed session closed: the page goes, quietly.
    Gone,
}

/// The watchdog's tick: the ticks waited (none: no question open; `PATIENCE`: ended) and what to
/// do, from those before and whether the page's session is still open.
fn tick(waiting: Option<u32>, open: bool) -> (Option<u32>, Tick) {
    match waiting {
        Some(n) if n >= PATIENCE => (waiting, Tick::Nothing),
        _ if !open => (Some(PATIENCE), Tick::Gone),
        None => (Some(0), Tick::Ask),
        Some(n) if n + 1 >= PATIENCE => (Some(PATIENCE), Tick::End),
        Some(n) => (Some(n + 1), Tick::Nothing),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
mod gtk_page {
    //! Plugins get a web view on FreeBSD, the other BSDs and Linux alone (`PLUGIN_VIEWS`): nothing
    //! to show elsewhere.
    use super::Place;
    pub struct Main;
    pub fn show(_: &tauri::AppHandle, _: u64, _: String, _: String, _: Place) -> Result<(), String> {
        Err("a plugin's web view is not available on this system".into())
    }
    pub fn on_main(_: &tauri::AppHandle, _: impl FnOnce(&Main) + Send + 'static) {}
    pub fn place(_: &Main, _: u64, _: Place) {}
    pub fn reply(_: u64, _: &serde_json::Value) {}
    pub fn focus(_: &Main, _: u64, _: bool) {}
    pub fn stop(_: &Main, _: u64) {}
    pub fn keys(_: u64, _: bool) {}
}

#[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
mod gtk_page {
    use super::{budget, flooded, heard, tick, user_in, Heard, Place, Said, Tick, OPEN, PATIENCE};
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
        /// Messages sent this second, and their length together (UTF-16 units).
        sent: Cell<u32>,
        units: Cell<f64>,
        /// When `sent` and `units` were last reset (none: not yet, the page just opened).
        since: Cell<Option<Instant>>,
        /// Seconds in a row with more than `MOST_A_SECOND` messages.
        flood: Cell<u32>,
        /// The focus taken by the page's own script (`stealing`): when, and how often since the
        /// user last gave it the keys.
        steals: RefCell<Vec<Instant>>,
        given: Cell<u32>,
        /// Keys held down now in the view, by their key code: a press of one is a repeat until its
        /// release. Cleared when the view loses the focus, which then hears no release.
        down: RefCell<std::collections::BTreeSet<u16>>,
    }

    thread_local! {
        /// Views whose process was ended, until WebKit says it is gone (`KILLED`).
        static DYING: RefCell<Vec<webkit2gtk::WebView>> = const { RefCell::new(Vec::new()) };
    }

    /// Runs `f` as soon as GTK's loop is free, before input and drawing (a page sending messages
    /// as fast as it can must not hold an end back).
    fn soon(f: impl FnOnce() + 'static) {
        let mut f = Some(f);
        glib::idle_add_local_full(glib::Priority::HIGH, move || {
            if let Some(f) = f.take() {
                f();
            }
            glib::ControlFlow::Break
        });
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
        // Kept until WebKit says its process is gone, so that it can say so.
        DYING.with(|d| d.borrow_mut().push(p.view.clone()));
        let v = p.view.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(10), move || DYING.with(|d| d.borrow_mut().retain(|x| x != &v)));
        // Nothing more it sends is heard: done here, not inside the handler's own signal.
        if let Some(ucm) = p.view.user_content_manager() {
            ucm.unregister_script_message_handler("coxswain");
        }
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
    fn stopped(app: &tauri::AppHandle, main: &Main, page: u64, stole: bool) {
        if let Some(p) = take(page) {
            // Read before it goes: its leaving says it no longer has them.
            let held = p.state.held.get();
            end(main, p);
            emit(app, Said::Stopped { page, held, stole });
        }
    }

    pub fn place(main: &Main, page: u64, place: Place) {
        PAGE.with(|p| {
            let p = p.borrow();
            let Some(p) = p.as_ref().filter(|p| p.page == page) else { return };
            set_rect(place);
            // Hidden: it may take no focus. With the keys (a dialog came over it), they go to the
            // app's page, not nowhere.
            if !place.shown {
                p.state.allowed.set(false);
                if p.view.has_focus() {
                    main.grab_focus();
                }
            }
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

    /// The self-check's keys (`check_keys`): a press and a release of "a", then of F1, sent to the
    /// view as GTK would, through the same gates.
    pub fn keys(page: u64, held: bool) {
        use gtk::glib::translate::{FromGlibPtrFull, ToGlibPtr};
        PAGE.with(|p| {
            let p = p.borrow();
            let Some(p) = p.as_ref().filter(|p| p.page == page) else { return };
            let Some(window) = p.view.window() else { return };
            if held {
                p.state.allowed.set(true);
                p.view.grab_focus();
            }
            let was = p.state.held.replace(held);
            for (keyval, code) in [(*gtk::gdk::keys::constants::a, 38), (*gtk::gdk::keys::constants::F1, 67)] {
                let code = gtk::gdk::Keymap::for_display(&window.display()).and_then(|k| k.entries_for_keyval(keyval).first().map(|e| e.keycode() as u16)).unwrap_or(code);
                for kind in [gtk::gdk::ffi::GDK_KEY_PRESS, gtk::gdk::ffi::GDK_KEY_RELEASE] {
                    // SAFETY: a key event made and filled here, owned by `event` from then on.
                    let event = unsafe {
                        let e = gtk::gdk::ffi::gdk_event_new(kind);
                        let k = &mut (*e).key;
                        k.window = window.to_glib_full();
                        k.send_event = 1;
                        k.time = 0;
                        k.keyval = keyval;
                        k.hardware_keycode = code;
                        let seat = gtk::gdk::ffi::gdk_display_get_default_seat(window.display().to_glib_none().0);
                        if !seat.is_null() {
                            gtk::gdk::ffi::gdk_event_set_device(e, gtk::gdk::ffi::gdk_seat_get_keyboard(seat));
                        }
                        gtk::gdk::Event::from_glib_full(e)
                    };
                    p.view.event(&event);
                }
            }
            p.state.held.set(was);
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
                // No place for it (the app's web view is not where Tauri puts it): said as stopped,
                // so the pane does not stay blank.
                let (Some(overlay), Some(context)) = (overlay(&main), main.web_context()) else {
                    return emit(&app, Said::Stopped { page, held: false, stole: false });
                };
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
                        // (A download it starts all the same, by `<a download>`, is cancelled by
                        // the web context's handler, which refuses every download: `main.rs`.)
                        webkit2gtk::PolicyDecisionType::Response => match d.downcast_ref::<webkit2gtk::ResponsePolicyDecision>() {
                            Some(r) if webkit2gtk::ResponsePolicyDecisionExt::is_mime_type_supported(r) => d.use_(),
                            _ => d.ignore(),
                        },
                        _ => d.ignore(),
                    }
                    true
                });
                view.connect_create(|_, _| None);
                // No file dragged onto the page reaches its script: it gets only what it is served.
                view.drag_dest_unset();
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
                view.connect_run_color_chooser(|_, r| {
                    webkit2gtk::ColorChooserRequestExt::cancel(r);
                    true
                });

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
                // A tap wakes it as a click does, and is not the page's either.
                view.connect_touch_event(move |v, ev| {
                    if s.held.get() {
                        return glib::Propagation::Proceed;
                    }
                    if ev.event_type() == gtk::gdk::EventType::TouchBegin {
                        s.acted.set(Some(Instant::now()));
                        s.allowed.set(true);
                        v.grab_focus();
                    }
                    glib::Propagation::Stop
                });
                // Nor a key let go: a page without the keys learns nothing of the user's typing.
                let s = state.clone();
                // Nor the release of one of the app's keys, whose press it never saw.
                view.connect_key_release_event(move |_, ev| {
                    use gtk::gdk::ModifierType as M;
                    let was_down = s.down.borrow_mut().remove(&ev.hardware_keycode());
                    let st = ev.state();
                    let apps = ev.keyval().name().is_some_and(|n| crate::sealed::app_key(&n, st.contains(M::CONTROL_MASK), st.contains(M::SHIFT_MASK), st.contains(M::MOD1_MASK), st.intersects(M::SUPER_MASK | M::META_MASK), false).is_some());
                    if s.held.get() && was_down && !apps { glib::Propagation::Proceed } else { glib::Propagation::Stop }
                });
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
                // Esc always leaves it, and the app's other keys (`sealed::app_key`: the function
                // keys, the menu key, Ctrl+Tab) are the app's: all taken before the page sees them.
                let (s, m, a) = (state.clone(), main.clone(), app.clone());
                view.connect_key_press_event(move |_, ev| {
                    use gtk::gdk::ModifierType as M;
                    // By the key, not its keyval: a release may carry another (Shift let go first).
                    let repeat = !s.down.borrow_mut().insert(ev.hardware_keycode());
                    if !s.held.get() {
                        return glib::Propagation::Stop;
                    }
                    // Esc alone, a mouse button held or not.
                    let mods = M::CONTROL_MASK | M::SHIFT_MASK | M::MOD1_MASK | M::SUPER_MASK | M::META_MASK | M::HYPER_MASK;
                    let st = ev.state();
                    if ev.keyval() == gtk::gdk::keys::constants::Escape && !st.intersects(mods) {
                        s.allowed.set(false);
                        m.grab_focus();
                        emit(&a, Said::Left { page });
                        return glib::Propagation::Stop;
                    }
                    s.acted.set(Some(Instant::now()));
                    if let Some(key) = ev.keyval().name().and_then(|n| crate::sealed::app_key(&n, st.contains(M::CONTROL_MASK), st.contains(M::SHIFT_MASK), st.contains(M::MOD1_MASK), st.intersects(M::SUPER_MASK | M::META_MASK), repeat)) {
                        emit(&a, Said::Key { page, key });
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
                // Tab from the app's page never moves into it: only the user gives it the keys (a
                // traversal that lands here would count as a steal).
                let s = state.clone();
                view.connect_focus(move |_, _| if s.allowed.get() { glib::Propagation::Proceed } else { glib::Propagation::Stop });
                // A focus it took by itself goes straight back.
                let (s, m, a) = (state.clone(), main.clone(), app.clone());
                view.connect_focus_in_event(move |_, _| {
                    if !s.allowed.get() {
                        let m = m.clone();
                        // One that keeps taking it is closed: each steal blurs where the focus was.
                        let mut given = s.given.get();
                        let closed = super::stealing(&mut s.steals.borrow_mut(), &mut given, Instant::now());
                        s.given.set(given);
                        if closed {
                            let a = a.clone();
                            soon(move || stopped(&a, &m, page, true));
                        } else {
                            soon(move || m.grab_focus());
                        }
                        return glib::Propagation::Stop;
                    }
                    // Given the keys by the user: its count of steals starts again.
                    s.given.set(0);
                    s.held.set(true);
                    emit(&a, Said::Held { page, held: true });
                    glib::Propagation::Proceed
                });
                let (s, a) = (state.clone(), app.clone());
                view.connect_focus_out_event(move |v, _| {
                    s.down.borrow_mut().clear();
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
                // The view holds its content manager: a weak hold here, or neither would go.
                let (s, a, v, m) = (state.clone(), app.clone(), view.downgrade(), main.clone());
                ucm.connect_script_message_received(Some("coxswain"), move |_, r| {
                    use javascriptcore::{ContextExt, ValueExt};
                    if s.waiting.get().is_some_and(|n| n >= PATIENCE) {
                        return;
                    }
                    // Counted before its text is copied out, a message dropped too.
                    s.sent.set(s.sent.get().saturating_add(1));
                    let value = r.js_value();
                    // Its length asked of JavaScriptCore, which holds it (WebKit has copied it here
                    // already): its text is copied out only when it is let through. Not asked of
                    // one that is dropped for too many.
                    let units = value.as_ref().filter(|v| v.is_string() && s.sent.get() <= super::MOST_A_SECOND).and_then(|v| {
                        let c = v.context()?;
                        c.set_value("coxswainMessage", v);
                        let n = c.evaluate("coxswainMessage.length").map(|n| n.to_double());
                        c.set_value("coxswainMessage", &javascriptcore::Value::new_undefined(&c));
                        n
                    });
                    let before = s.units.get();
                    s.units.set(before + units.unwrap_or(0.0));
                    let secs = s.since.get().map_or(0, |t| t.elapsed().as_secs());
                    match heard(s.sent.get(), before, budget(secs), units) {
                        Heard::Drop => {}
                        // A page that sends more than a message may hold, or than a second may,
                        // is ended now, as one that stopped answering is.
                        Heard::End => {
                            s.waiting.set(Some(PATIENCE));
                            if let Some(v) = v.upgrade() {
                                v.terminate_web_process();
                            }
                            let (m, a) = (m.clone(), a.clone());
                            soon(move || stopped(&a, &m, page, false));
                        }
                        Heard::Pass => {
                            let Some(text) = value.map(|v| v.to_str()) else { return };
                            let Ok(data) = serde_json::from_str::<serde_json::Value>(&text) else { return };
                            let Some(v) = v.upgrade() else { return };
                            let user = user_in(window_active(&v), s.over.get(), s.held.get(), s.acted.get().map(|t| t.elapsed()));
                            emit(&a, Said::Message { page, data, user });
                        }
                    }
                });

                // Its process ended by itself (a crash, too much memory): said as stopped.
                let (m, a) = (main.clone(), app.clone());
                view.connect_web_process_terminated(move |v, why| {
                    if why == webkit2gtk::WebProcessTerminationReason::TerminatedByApi {
                        // Ended by the app: gone now (the self-check counts them).
                        super::KILLED.fetch_add(1, Ordering::Relaxed);
                        DYING.with(|d| d.borrow_mut().retain(|x| x != v));
                    } else {
                        let (m, a) = (m.clone(), a.clone());
                        soon(move || stopped(&a, &m, page, false));
                    }
                });

                // The watchdog: one question a second; `PATIENCE` ticks without an answer end it.
                let (s, v, m, a) = (state.clone(), view.clone(), main.clone(), app.clone());
                let t = token.clone();
                let timer = glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
                    let (flood, too_many) = flooded(s.flood.get(), s.sent.get());
                    s.flood.set(flood);
                    s.sent.set(0);
                    s.units.set(0.0);
                    s.since.set(Some(Instant::now()));
                    let (waiting, act) = tick(s.waiting.get(), crate::sealed::is_open(&format!("/{t}/")));
                    s.waiting.set(waiting);
                    // Too many messages, second after second: ended as a silent page is.
                    let act = if too_many && waiting.is_some_and(|n| n < PATIENCE) {
                        s.waiting.set(Some(PATIENCE));
                        Tick::End
                    } else {
                        act
                    };
                    match act {
                        Tick::Nothing => {}
                        Tick::Ask => {
                            let s = s.clone();
                            v.evaluate_javascript("0", Some("coxswain-watchdog"), None, None::<&gtk::gio::Cancellable>, move |_| {
                                if s.waiting.get().is_some_and(|n| n < PATIENCE) {
                                    s.waiting.set(None);
                                }
                            });
                        }
                        Tick::End => {
                            v.terminate_web_process();
                            let (m, a) = (m.clone(), a.clone());
                            soon(move || stopped(&a, &m, page, false));
                        }
                        // Its session closed (its preview did): the page goes with it, whatever
                        // the app's page did.
                        Tick::Gone => {
                            let m = m.clone();
                            soon(move || stop(&m, page));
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

    /// A page that takes the focus by itself is closed after a few steals close together, or
    /// after a few since the user gave it the keys, however slow.
    #[test]
    fn a_page_that_keeps_taking_the_keys_is_closed() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let (mut times, mut given) = (Vec::new(), 0);
        for i in 1..STEALS {
            assert!(!stealing(&mut times, &mut given, t0 + Duration::from_millis(100 * i as u64)), "not yet");
        }
        assert!(stealing(&mut times, &mut given, t0 + Duration::from_millis(100 * STEALS as u64)), "one more within the span");
        // Far apart they never add up within the span, but a slow loop is closed all the same.
        let (mut times, mut given) = (Vec::new(), 0);
        for i in 1..STEALS_SINCE_GIVEN {
            assert!(!stealing(&mut times, &mut given, t0 + STEAL_SPAN * i), "steal {i}");
            assert_eq!(times.len(), 1);
        }
        assert!(stealing(&mut times, &mut given, t0 + STEAL_SPAN * STEALS_SINCE_GIVEN), "the slow loop");
    }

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

    /// Every message counts, a dropped one too; more than a second's worth, or one too long, ends
    /// the page.
    #[test]
    fn a_page_that_sends_too_much_is_ended() {
        let b = budget(0);
        assert_eq!(heard(1, 0.0, b, Some(10.0)), Heard::Pass);
        assert_eq!(heard(1, 0.0, b, None), Heard::Drop, "not a text");
        assert_eq!(heard(MOST_A_SECOND, 0.0, b, Some(MOST_UNITS)), Heard::Pass, "the last allowed");
        assert_eq!(heard(MOST_A_SECOND + 1, 0.0, b, Some(1.0)), Heard::Drop, "one too many this second");
        assert_eq!(heard(MOST_A_SECOND + 1, 0.0, b, Some(MOST_UNITS + 1.0)), Heard::Drop, "too many: dropped, never read");
        assert_eq!(heard(1, 0.0, b, Some(MOST_UNITS + 1.0)), Heard::End, "too long");
        assert_eq!(heard(1, 0.0, b, Some(f64::NAN)), Heard::End, "a length that is no number");
        // The budget: two of the longest a second fit, a third does not.
        assert_eq!(heard(2, MOST_UNITS, b, Some(MOST_UNITS)), Heard::Pass);
        assert_eq!(heard(3, 2.0 * MOST_UNITS, b, Some(MOST_UNITS)), Heard::End, "past the second's budget");
        // After the app's loop was held up for 3 seconds, 3 seconds' worth.
        assert_eq!(budget(1), b);
        assert_eq!(heard(5, 4.0 * MOST_UNITS, budget(3), Some(MOST_UNITS)), Heard::Pass, "after a stall");
        assert_eq!(heard(7, 6.0 * MOST_UNITS, budget(3), Some(MOST_UNITS)), Heard::End, "past even that");
        // Too many a second: dropped, then ended after `FLOOD_TICKS` seconds in a row.
        let mut over = 0;
        for i in 1..FLOOD_TICKS {
            let end;
            (over, end) = flooded(over, MOST_A_SECOND + 1);
            assert!(!end, "second {i}");
        }
        assert!(flooded(over, MOST_A_SECOND + 1).1, "the last second in a row");
        assert_eq!(flooded(over, MOST_A_SECOND), (0, false), "a quiet second starts the count again");
    }

    /// The watchdog asks, waits `PATIENCE` ticks, then ends the page once; a closed session ends
    /// it quietly, at once.
    #[test]
    fn the_watchdog_ends_a_silent_page_once_and_a_closed_sessions_at_once() {
        let mut w = None;
        let mut acts = Vec::new();
        for _ in 0..PATIENCE + 3 {
            let (n, act) = tick(w, true);
            w = n;
            acts.push(act);
        }
        assert_eq!(acts[0], Tick::Ask);
        assert_eq!(acts.iter().filter(|a| **a == Tick::End).count(), 1, "{acts:?}");
        assert_eq!(acts.iter().position(|a| *a == Tick::End), Some(PATIENCE as usize));
        assert_eq!(tick(None, true), (Some(0), Tick::Ask), "an answer came: ask again");
        assert_eq!(tick(Some(3), false), (Some(PATIENCE), Tick::Gone), "the preview closed");
        assert_eq!(tick(None, false).1, Tick::Gone);
        assert_eq!(tick(Some(PATIENCE), false).1, Tick::Nothing, "once");
    }
}
