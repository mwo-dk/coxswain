//! What the web views' video and sound may reach, on Linux and the BSDs, where WebKitGTK plays
//! them with GStreamer in its web processes. GStreamer can be asked, by a file it plays, to
//! open another address with its own elements, and those are bound by no page's policy and by
//! no proxy. So before WebKit starts, two limits are set for every web process it starts:
//!
//! - GStreamer loads only plugins whose elements read nothing by address but what WebKit hands
//!   them (`GST_PLUGIN_LOADING_WHITELIST`, each plugin by its name and folder): none that reads
//!   from the network, a device or a file by its address, and none of those that fetch or talk
//!   over the network through other elements (`REFUSED`). Only `coreelements`, which WebKit
//!   cannot play without, keeps its file source; the files the app serves are checked for
//!   movies that name another address (`coxswain_core::movie_refs`).
//! - WebKit's own sandbox (bubblewrap), which gives a web process no network of its own: only
//!   where a trial run of bubblewrap works, and not in an AppImage, a Flatpak or a Snap, where
//!   WebKit could not start a web process with it.
//!
//! The app's own look at the registry and the web processes' each keep a registry file of
//! their own (`GST_REGISTRY`), so neither rewrites the other's, nor the one other GStreamer
//! programs use, at every start.
//!
//! Call early in `main`, before WebKit starts and before any thread of ours reads the
//! environment.

use std::ffi::{CStr, c_char, c_int, c_void};

/// Protocols a plugin's sources may take and still be loaded: what WebKit feeds them itself, a
/// `data:` address, and test pictures.
const ALLOWED: [&str; 3] = ["appsrc", "data", "testbin"];
/// Never loaded, whether or not they have a source of their own: the camera (`v4l2://`, which a
/// file could switch on; the stateless decoders of `v4l2codecs` stay), plugins that fetch, stream
/// or talk over the network through other elements (playlists' demuxers, RTP, WebRTC, sockets),
/// and those of gst-plugins-rs that reach a server.
const REFUSED: [&str; 38] = [
    "video4linux2",
    "adaptivedemux2", "hls", "dash", "smoothstreaming", "mse", "webrtc", "webrtcdsp", "sdpelem", "rtp", "rtpmanager", "rtpmanagerbad", "rtponvif", "rtsp", "rtspclientsink", "srt", "srtp",
    "rist", "nice", "dtls", "sctp", "tcp", "udp", "soup", "curl", "neonhttpsrc", "rtmp", "rtmp2", "gio", "rsrtsp", "rsrtp", "rswebrtc", "webrtchttp", "reqwest", "quinn", "aws", "ndi", "spotify",
];
/// Loaded whatever its sources take: WebKit plays nothing without it.
const KEPT: [&str; 1] = ["coreelements"];
/// Plugins that must be left out wherever they are installed: the sealed check fails if one is
/// kept (`left_out`).
pub const MUST_LEAVE_OUT: [&str; 4] = ["rtsp", "soup", "udp", "video4linux2"];
/// The whitelist when GStreamer cannot be read: it names no plugin, so none loads.
const NONE: &str = "coxswain-none";

/// A plugin as the registry has it: its name, its file, and the protocols its sources take.
#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    pub name: String,
    pub file: Option<String>,
    pub sources: Vec<String>,
}

/// The plugins installed and those left out, as `limit` found them: none when it did not look.
static FOUND: std::sync::OnceLock<(Vec<String>, Vec<String>)> = std::sync::OnceLock::new();

/// The plugins of `MUST_LEAVE_OUT` that are installed and were loaded all the same, for the
/// sealed check; none when GStreamer was not looked at (`without("plugins")`).
pub fn left_out() -> Option<Vec<String>> {
    let (installed, refused) = FOUND.get()?;
    Some(MUST_LEAVE_OUT.iter().filter(|n| installed.iter().any(|i| i == *n) && !refused.iter().any(|r| r == *n)).map(|n| n.to_string()).collect())
}

/// Said only to someone looking into GStreamer, who sets GST_DEBUG.
fn debug(what: &str) {
    if std::env::var_os("GST_DEBUG").is_some() {
        eprintln!("coxswain-gui: {what}");
    }
}

pub fn limit() {
    // Safety, for each `set_var` here: called early in main, when no other thread reads the
    // environment.
    if std::env::var_os("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS").is_none() && !crate::sealed_check::without("sandbox") {
        match sandbox_runs() {
            Ok(()) => unsafe { std::env::set_var("WEBKIT_FORCE_SANDBOX", "1") },
            Err(why) => debug(&format!("web processes run without WebKit's sandbox: {why}")),
        }
    }
    if crate::sealed_check::without("plugins") {
        return;
    }
    // The registry files: the user's own when set, else one for this look and one for the web
    // processes, in GStreamer's cache folder (which WebKit's sandbox lets them write).
    let own = std::env::var_os("GST_REGISTRY").is_some();
    let cache = gtk::glib::user_cache_dir().join("gstreamer-1.0");
    let file = |kind: &str| cache.join(format!("registry.coxswain-{kind}{}.bin", std::env::consts::ARCH));
    if !own {
        let _ = std::fs::create_dir_all(&cache);
        unsafe { std::env::set_var("GST_REGISTRY", file("scan-")) };
    }
    let plugins = registry();
    let (list, refused) = match &plugins {
        Some(p) => whitelist(p),
        None => (NONE.to_string(), vec!["all: GStreamer's registry could not be read".to_string()]),
    };
    let _ = FOUND.set((plugins.iter().flatten().map(|p| p.name.clone()).collect(), refused.clone()));
    if !refused.is_empty() {
        debug(&format!("GStreamer plugins the web views do not load: {}", refused.join(", ")));
    }
    unsafe { std::env::set_var("GST_PLUGIN_LOADING_WHITELIST", list) };
    if !own {
        unsafe { std::env::set_var("GST_REGISTRY", file("")) };
    }
}

/// Whether the app's page may play a `blob:`: only with a WebKitGTK older than 2.54, which plays
/// nothing from the app's own addresses, so `Media.svelte` reads a file into memory there,
/// through the file protocol and its `movie_refs` check. WebKit plays every `blob:` with
/// playbin3, whose uridecodebin3 follows a movie's redirect by itself, from the demuxer's
/// thread, while WebKit takes the pipeline down on the same redirect: each waits for the other
/// and the web process hangs, the app's page with it (#1702). Where this is false the page's
/// policy refuses a `blob:` as media: a video's `src` makes no player, and a `srcObject` Blob
/// makes one that is refused every byte. The sealed views and pages with scripts refuse a
/// `blob:` as media everywhere (`sealed::policy`). Older WebKitGTK still plays the page's own
/// blobs, of bytes `movie_refs` has checked.
pub fn page_plays_blobs() -> bool {
    // Safety: plain getters of the WebKitGTK the app has loaded, which need no set-up.
    let version = unsafe { (webkit2gtk::ffi::webkit_get_major_version(), webkit2gtk::ffi::webkit_get_minor_version()) };
    version < (2, 54) || crate::sealed_check::without("blob")
}

/// The policy `csp` without `blob:` among its media's sources.
pub fn without_blob_media(csp: &str) -> String {
    csp.split(';')
        .map(|d| match d.trim_start().strip_prefix("media-src ") {
            Some(sources) => {
                let lead = &d[..d.len() - d.trim_start().len()];
                format!("{lead}media-src {}", sources.split_whitespace().filter(|s| *s != "blob:").collect::<Vec<_>>().join(" "))
            }
            None => d.to_string(),
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Whether WebKit's sandbox can start a web process here: not in an AppImage, a Flatpak or a
/// Snap, and only where bubblewrap and the D-Bus proxy are installed and a trial run of
/// bubblewrap, with the namespaces WebKit asks for, works. Why not, when not.
fn sandbox_runs() -> Result<(), String> {
    // WebKit has its sandbox on Linux only.
    if !cfg!(target_os = "linux") {
        return Err("not Linux".into());
    }
    if let Some(v) = ["APPIMAGE", "APPDIR", "SNAP", "FLATPAK_ID"].into_iter().find(|v| std::env::var_os(v).is_some()) {
        return Err(format!("{v} is set"));
    }
    if std::path::Path::new("/.flatpak-info").exists() {
        return Err("in a Flatpak".into());
    }
    // Where most systems' WebKit looks; only when a tool is not there is the library read for
    // the paths it was built with.
    let usual = |tool: &str| Some(std::path::Path::new("/usr/bin").join(tool)).filter(|p| p.is_file());
    let mut built_in = None;
    let mut bwrap = None;
    for tool in ["bwrap", "xdg-dbus-proxy"] {
        let path = usual(tool)
            .or_else(|| tool_path(tool, built_in.get_or_insert_with(webkit_tools)))
            .ok_or_else(|| format!("no {tool}"))?;
        if tool == "bwrap" {
            bwrap = Some(path);
        }
    }
    // WebKit's own namespaces and mounts, so a container that masks /proc fails here too.
    let mut trial = std::process::Command::new(bwrap.expect("found above"))
        .args(["--unshare-user", "--unshare-net", "--unshare-pid", "--unshare-uts", "--unshare-ipc"])
        .args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("bwrap: {e}"))?;
    // A trial that hangs counts as one that fails; its own process alone is stopped.
    for _ in 0..1000 {
        if let Some(status) = trial.try_wait().map_err(|e| e.to_string())? {
            return if status.success() { Ok(()) } else { Err(format!("bwrap's trial: {status}")) };
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = trial.kill();
    let _ = trial.wait();
    Err("bwrap's trial did not end".into())
}

/// Where a tool is: the path WebKit was built with when it names one that is there, else the
/// first on `PATH`.
fn tool_path(tool: &str, built_in: &[String]) -> Option<std::path::PathBuf> {
    let own = built_in.iter().map(std::path::PathBuf::from).find(|p| p.file_name().is_some_and(|n| n == tool) && p.is_file());
    own.or_else(|| std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(tool)).find(|f| f.is_file())))
}

/// The absolute paths of bwrap and xdg-dbus-proxy built into the WebKit library this app has
/// loaded, which it runs by those paths rather than by `PATH`.
fn webkit_tools() -> Vec<String> {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"webkit_web_view_new".as_ptr()) };
    if sym.is_null() || unsafe { libc::dladdr(sym, &mut info) } == 0 || info.dli_fname.is_null() {
        return Vec::new();
    }
    let file = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) };
    use std::os::unix::ffi::OsStrExt;
    let Ok(lib) = std::fs::File::open(std::ffi::OsStr::from_bytes(file.to_bytes())) else { return Vec::new() };
    // Mapped, not read: the pages are those already loaded.
    match unsafe { memmap2::Mmap::map(&lib) } {
        Ok(map) => tool_strings(&map),
        Err(_) => Vec::new(),
    }
}

/// The strings in `bytes` (each ended by a NUL) that are absolute paths ending in `/bwrap` or
/// `/xdg-dbus-proxy`.
pub fn tool_strings(bytes: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    for tail in [&b"/bwrap\0"[..], b"/xdg-dbus-proxy\0"] {
        for i in memchr::memmem::find_iter(bytes, tail) {
            let end = i + tail.len() - 1;
            let start = bytes[..end].iter().rposition(|&b| b == 0).map_or(0, |z| z + 1);
            if let Ok(s) = std::str::from_utf8(&bytes[start..end])
                && s.starts_with('/')
                && !s.contains(char::is_whitespace)
                && !found.iter().any(|f| f == s)
            {
                found.push(s.to_string());
            }
        }
    }
    found
}

/// The whitelist for `plugins`, and the names of those left out. Each plugin is named with its
/// folder, so the list is never wider than one the user set (which limits what the registry
/// holds here): only the plugins loaded now, from where they are loaded now.
pub fn whitelist(plugins: &[Plugin]) -> (String, Vec<String>) {
    let mut kept = Vec::new();
    let mut refused = Vec::new();
    for p in plugins {
        let Some(dir) = p.file.as_deref().and_then(|f| std::path::Path::new(f).parent()).and_then(|d| d.to_str()) else { continue };
        // Characters the list uses for itself cannot be named in it.
        let named = |s: &str| !s.is_empty() && !s.contains([':', ',', '@']);
        if !named(&p.name) || !named(dir) {
            continue;
        }
        if KEPT.contains(&p.name.as_str()) || (!REFUSED.contains(&p.name.as_str()) && p.sources.iter().all(|s| ALLOWED.contains(&s.to_ascii_lowercase().as_str()))) {
            // `name,name@dir/`: a list (the comma) names plugins, not a package, and the slash
            // keeps out a folder whose name only starts the same.
            kept.push(format!("{0},{0}@{dir}/", p.name));
        } else {
            refused.push(p.name.clone());
        }
    }
    let list = if kept.is_empty() { NONE.to_string() } else { kept.join(":") };
    (list, refused)
}

/// The plugins GStreamer's registry holds, read through the library WebKitGTK loads; none when
/// it is not loaded or does not start.
fn registry() -> Option<Vec<Plugin>> {
    #[repr(C)]
    struct GList {
        data: *mut c_void,
        next: *mut GList,
        prev: *mut GList,
    }
    unsafe fn sym<T>(name: &CStr) -> Option<T> {
        // Safety: the caller names a symbol of the type `T` it asks for.
        let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        (!p.is_null()).then(|| unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
    }
    // Safety: each symbol is GStreamer's or GObject's own, with the signature they document;
    // lists and strings are read as GStreamer hands them and freed with its own calls.
    unsafe {
        let init: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char, *mut *mut c_void) -> c_int = sym(c"gst_init_check")?;
        let get: unsafe extern "C" fn() -> *mut c_void = sym(c"gst_registry_get")?;
        let plugins: unsafe extern "C" fn(*mut c_void) -> *mut GList = sym(c"gst_registry_get_plugin_list")?;
        let free_plugins: unsafe extern "C" fn(*mut GList) = sym(c"gst_plugin_list_free")?;
        let name_of: unsafe extern "C" fn(*mut c_void) -> *const c_char = sym(c"gst_plugin_get_name")?;
        let file_of: unsafe extern "C" fn(*mut c_void) -> *const c_char = sym(c"gst_plugin_get_filename")?;
        let features: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut GList = sym(c"gst_registry_get_feature_list_by_plugin")?;
        let free_features: unsafe extern "C" fn(*mut GList) = sym(c"gst_plugin_feature_list_free")?;
        let factory_type: unsafe extern "C" fn() -> usize = sym(c"gst_element_factory_get_type")?;
        let is_a: unsafe extern "C" fn(*mut c_void, usize) -> c_int = sym(c"g_type_check_instance_is_a")?;
        let uri_type: unsafe extern "C" fn(*mut c_void) -> c_int = sym(c"gst_element_factory_get_uri_type")?;
        let protocols: unsafe extern "C" fn(*mut c_void) -> *const *const c_char = sym(c"gst_element_factory_get_uri_protocols")?;
        const URI_SRC: c_int = 2;
        if init(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
            return None;
        }
        let registry = get();
        let factory = factory_type();
        let text = |p: *const c_char| (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned());
        let list = plugins(registry);
        let mut found = Vec::new();
        let mut at = list;
        while !at.is_null() {
            let plugin = (*at).data;
            at = (*at).next;
            let name_ptr = name_of(plugin);
            let Some(name) = text(name_ptr) else { continue };
            let mut sources = Vec::new();
            let feats = features(registry, name_ptr);
            let mut f = feats;
            while !f.is_null() {
                let feature = (*f).data;
                f = (*f).next;
                if is_a(feature, factory) == 0 || uri_type(feature) != URI_SRC {
                    continue;
                }
                let mut p = protocols(feature);
                // A source that names no protocol is refused as one that takes any.
                if p.is_null() || (*p).is_null() {
                    sources.push(String::new());
                }
                while !p.is_null() && !(*p).is_null() {
                    sources.extend(text(*p));
                    p = p.add(1);
                }
            }
            free_features(feats);
            found.push(Plugin { name, file: text(file_of(plugin)), sources });
        }
        free_plugins(list);
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn webkit_s_own_tool_paths_are_found() {
        let lib = b"\x7fELF\0--unshare-pid\0/usr/bin/bwrap\0bwrap\0x /bin/bwrap\0/nix/store/abc-xdg-dbus-proxy/bin/xdg-dbus-proxy\0/usr/bin/bwrap\0";
        assert_eq!(super::tool_strings(lib), ["/usr/bin/bwrap", "/nix/store/abc-xdg-dbus-proxy/bin/xdg-dbus-proxy"]);
        let dir = std::env::temp_dir().join(format!("coxswain-tool-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bwrap = dir.join("bwrap");
        std::fs::write(&bwrap, b"").unwrap();
        let built = [bwrap.to_string_lossy().into_owned()];
        assert_eq!(super::tool_path("bwrap", &built), Some(bwrap.clone()));
        // A built-in path that is not there is passed over for PATH.
        let gone = [dir.join("gone/bwrap").to_string_lossy().into_owned()];
        assert_ne!(super::tool_path("bwrap", &gone).as_deref(), Some(dir.join("gone/bwrap").as_path()));
        std::fs::remove_file(&bwrap).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    use super::*;

    fn plugin(name: &str, sources: &[&str]) -> Plugin {
        Plugin { name: name.into(), file: Some(format!("/usr/lib/gstreamer-1.0/libgst{name}.so")), sources: sources.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn plugins_that_read_by_address_are_left_out() {
        let (list, refused) = whitelist(&[
            plugin("isomp4", &[]),
            plugin("coreelements", &["file", "fd", "data"]),
            plugin("app", &["appsrc"]),
            plugin("rtsp", &["rtsp", "rtspu"]),
            plugin("soup", &["http", "https"]),
            plugin("udp", &["udp"]),
            plugin("gio", &["file", "resource"]),
            plugin("odd", &[""]),
            plugin("upper", &["DATA"]),
            plugin("hls", &[]),
            plugin("webrtc", &[]),
            plugin("video4linux2", &["v4l2"]),
            plugin("v4l2codecs", &[]),
        ]);
        let d = "/usr/lib/gstreamer-1.0/";
        assert_eq!(list, format!("isomp4,isomp4@{d}:coreelements,coreelements@{d}:app,app@{d}:upper,upper@{d}:v4l2codecs,v4l2codecs@{d}"));
        assert_eq!(refused, ["rtsp", "soup", "udp", "gio", "odd", "hls", "webrtc", "video4linux2"]);
    }

    /// Where the app's page plays no `blob:`, its policy is the one every other system has.
    #[test]
    fn a_page_that_plays_no_blob_has_the_policy_of_every_other_system() {
        let csp = |file: &str| {
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap()).unwrap();
            v["app"]["security"]["csp"].as_str().unwrap().to_string()
        };
        let (all, linux) = (csp("tauri.conf.json"), csp("tauri.linux.conf.json"));
        assert_ne!(all, linux);
        assert_eq!(without_blob_media(&linux), all);
        // Pictures and workers keep theirs.
        assert!(without_blob_media(&linux).contains("img-src 'self' asset: http://asset.localhost data: blob:;") && without_blob_media(&linux).contains("worker-src 'self' blob:;"));
    }

    #[test]
    fn a_plugin_that_cannot_be_named_is_not_loaded() {
        let mut odd = plugin("isomp4", &[]);
        odd.file = Some("/opt/a:b/libgstisomp4.so".into());
        let static_one = Plugin { name: "staticelements".into(), file: None, sources: vec![] };
        let (list, _) = whitelist(&[odd, static_one, plugin("we,ird", &[])]);
        assert_eq!(list, NONE);
    }
}
