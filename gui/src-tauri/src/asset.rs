//! The `asset:` protocol the page loads files from (pictures, PDFs, fonts, media, Office files,
//! a page's own CSS), in place of Tauri's own: the same, except that it refuses a file only in
//! the cloud that the user has not asked for, so no preview downloads one by itself, whatever
//! the page asks.

use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use tauri::http::{header, response::Builder, Request, Response, StatusCode};

/// The page's origin, which may read what this protocol serves.
const ORIGIN: &str = if cfg!(windows) { "http://tauri.localhost" } else { "tauri://localhost" };

/// The origin the answer lets read it: the page's own, or under `npx tauri dev` (a debug build)
/// the dev server's, `http://localhost:<port>`. Never a preview frame's (`null`) or `*`.
fn allowed_origin(req: &Request<Vec<u8>>) -> String {
    let asked = req.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()).unwrap_or_default();
    let dev = || tauri::Url::parse(asked).is_ok_and(|u| u.scheme() == "http" && u.host_str() == Some("localhost") && u.path() == "/" && asked == u.origin().ascii_serialization());
    if asked == "tauri://localhost" || asked == "http://tauri.localhost" || (cfg!(debug_assertions) && dev()) { asked.to_string() } else { ORIGIN.to_string() }
}
/// The most one range answer holds, as Tauri's own protocol: a video is read piece by piece.
const MAX_RANGE: u64 = 1000 * 1024;
/// The most a whole-file answer holds (the largest preview reads 500 MiB); a bigger file is
/// read in ranges or not at all, so no request fills the memory.
const MAX_WHOLE: u64 = 512 * 1024 * 1024;

/// The most a file inside an archive is served: it is unpacked into memory whole.
pub(crate) const MAX_INSIDE: u64 = coxswain_core::viewers::MAX_WHOLE;

/// The archive's size and time when a file of it was unpacked.
type Stamp = (u64, Option<std::time::SystemTime>);

/// The last file served from inside an archive, unpacked, with its archive as it was then: a
/// player asks for its song or video a range at a time, and each would unpack it again. One
/// file, at most `MAX_INSIDE`; the next one served from an archive takes its place.
fn kept() -> &'static Kept {
    #[cfg(not(test))]
    {
        static INSIDE: Kept = Kept::new(None);
        &INSIDE
    }
    // A test thread has a kept file of its own: another test's file never takes its place.
    #[cfg(test)]
    {
        thread_local!(static INSIDE: &'static Kept = Box::leak(Box::new(Kept::new(None))));
        INSIDE.with(|k| *k)
    }
}
type Kept = std::sync::Mutex<Option<(PathBuf, Stamp, std::sync::Arc<Vec<u8>>)>>;

/// The file inside an archive the preview showed last, from memory: what its facts are read
/// from (`preview::file_facts`), from the same unpacking. `None` for a file on disk.
#[cfg(feature = "media")]
pub fn inside_file(path: &Path) -> Option<std::sync::Arc<Vec<u8>>> {
    let (archive, _) = coxswain_core::archive::split(path).filter(|_| !path.exists())?;
    inside(path, &archive, true, false).ok().flatten()
}

/// The preview has left the files inside archives: the one kept unpacked goes.
#[tauri::command]
pub fn inside_forget() {
    let mut kept = kept().lock().unwrap_or_else(|e| e.into_inner());
    FORGOTTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    *kept = None;
}

/// Times `inside_forget` was called: an unpacking under way when it is called is not kept after.
static FORGOTTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The bytes of `path`, a file inside `archive`, from memory (`archive::head`): the kept ones
/// while the archive has not changed. `None` when it is larger than `MAX_INSIDE`. `keep`: kept
/// for the next request (a player's ranges, a picture's facts); a comic's page or a grid's tile
/// is not. `fresh`: unpacked again even when kept, so a locked file's password is proved.
pub(crate) fn inside(path: &Path, archive: &Path, keep: bool, fresh: bool) -> std::io::Result<Option<std::sync::Arc<Vec<u8>>>> {
    let m = std::fs::metadata(archive)?;
    let stamp = (m.len(), m.modified().ok());
    // The kept file is locked only to look at it or fill it, never while unpacking: the preview's own
    // file does not wait behind a grid's tiles.
    let hit = || {
        let kept = kept().lock().unwrap_or_else(|e| e.into_inner());
        kept.as_ref().filter(|(p, s, _)| p == path && *s == stamp && !fresh).map(|(.., bytes)| bytes.clone())
    };
    if let Some(bytes) = hit() {
        return Ok(Some(bytes));
    }
    // One kept file unpacked at a time: a player's next range waits for these bytes, not for its own.
    static KEEPING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = keep.then(|| KEEPING.lock().unwrap_or_else(|e| e.into_inner()));
    if keep && let Some(bytes) = hit() {
        return Ok(Some(bytes));
    }
    let forgotten = FORGOTTEN.load(std::sync::atomic::Ordering::Relaxed);
    let (bytes, more) = coxswain_core::archive::head(path, MAX_INSIDE)?;
    if more {
        return Ok(None);
    }
    let bytes = std::sync::Arc::new(bytes);
    if keep {
        let mut kept = kept().lock().unwrap_or_else(|e| e.into_inner());
        if FORGOTTEN.load(std::sync::atomic::Ordering::Relaxed) == forgotten {
            *kept = Some((path.to_path_buf(), stamp, bytes.clone()));
        }
    }
    Ok(Some(bytes))
}

/// The side of a grid's tile, in pixels: what `GridView.svelte` draws, twice for a sharp screen.
const THUMB_SIDE: u32 = 256;
/// A picture the web view decodes itself (an AVIF, an SVG) is served as it is up to this size.
const THUMB_AS_IS: usize = 8 << 20;

/// A grid's tile of `path`, a picture inside `archive`: its type and bytes, a PNG of at most
/// `THUMB_SIDE` made in memory (`pictures::thumbnail`), or a small picture the web view reads
/// itself as it is (an SVG, an AVIF). `None` for one that is neither, larger than `MAX_INSIDE`,
/// or not reached alone (`archive::reached_alone`: further into a solid 7z's block, a
/// compressed tar's), which would unpack all before it for each tile: an icon instead. One at
/// a time: a grid asks for many at once, and each holds its picture in memory.
fn thumb(path: &Path, archive: &Path) -> std::io::Result<Option<(String, Vec<u8>)>> {
    if !coxswain_core::archive::reached_alone(path) {
        return Ok(None);
    }
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(bytes) = inside(path, archive, false, false)? else { return Ok(None) };
    if let Some(png) = coxswain_core::pictures::thumbnail(&bytes, THUMB_SIDE) {
        return Ok(Some(("image/png".into(), png)));
    }
    // Only what `image` cannot read: a picture it refused (too many pixels) is not handed on.
    let mime = content_type(&bytes[..bytes.len().min(8192)], path);
    Ok((["image/svg+xml", "image/avif"].contains(&mime.as_str()) && bytes.len() <= THUMB_AS_IS).then(|| (mime, bytes.to_vec())))
}

/// The type a file is served as, from its first bytes and its name. A document type that could
/// run script (HTML, XHTML, XML) is served as plain text, so a `.pdf` that holds a web page shows
/// as text, never as a page; an unknown type is plain bytes, not HTML as Tauri's default.
/// `application/pdf` only for bytes that start as a PDF does; any other `.pdf` is plain text, so
/// its frame shows it rather than download it.
fn content_type(magic: &[u8], path: &Path) -> String {
    use tauri::utils::mime_type::MimeType;
    let mime = MimeType::parse_with_fallback(magic, &path.to_string_lossy(), MimeType::OctetStream);
    let pdf = mime == "application/pdf" || path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    match mime.as_str() {
        _ if pdf && !magic.starts_with(b"%PDF-") => "text/plain".into(),
        "text/html" | "application/xhtml+xml" | "text/xml" | "application/xml" => "text/plain".into(),
        _ => mime,
    }
}

/// The file a request names: `asset://localhost/%2Fhome%2Fme%2Fa.pdf` (Windows:
/// `http://asset.localhost/C%3A%2Fa.pdf`). Only an absolute path without `..`.
fn path_of(req: &Request<Vec<u8>>) -> Option<PathBuf> {
    let raw = req.uri().path().strip_prefix('/')?.as_bytes();
    let path = PathBuf::from(String::from_utf8(coxswain_core::fs::percent_decode(raw)).ok()?);
    (path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)).then_some(path)
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` against a file of `len` bytes: the first range only,
/// at most `max` long. `None` when it cannot be met.
pub(crate) fn range(header: &str, len: u64, max: u64) -> Option<(u64, u64)> {
    let first = header.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = first.split_once('-')?;
    let (start, end) = match (a.trim(), b.trim()) {
        ("", n) => (len.checked_sub(n.parse::<u64>().ok()?.min(len))?, len.checked_sub(1)?),
        (a, "") => (a.parse().ok()?, len.checked_sub(1)?),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.min(len.checked_sub(1)?)),
    };
    (start <= end && start < len).then(|| (start, end.min(start + max - 1)))
}

/// What a request for the `len` bytes of a file is answered: the status and headers, and the
/// bytes to send, if any (none for `HEAD`, a range that cannot be met, or a whole file over
/// `whole`). A range is at most `max` long.
pub(crate) fn ranged(req: &Request<Vec<u8>>, resp: Builder, len: u64, max: u64, whole: u64) -> (Builder, Option<Range<u64>>) {
    let head = req.method() == tauri::http::Method::HEAD;
    match req.headers().get(header::RANGE).and_then(|r| r.to_str().ok()).map(|r| range(r, len, max)) {
        Some(None) => (resp.status(StatusCode::RANGE_NOT_SATISFIABLE).header(header::CONTENT_RANGE, format!("bytes */{len}")), None),
        Some(Some((start, end))) => {
            let resp = resp.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
            if head { (resp.header(header::CONTENT_LENGTH, end + 1 - start), None) } else { (resp, Some(start..end + 1)) }
        }
        None if head => (resp.header(header::CONTENT_LENGTH, len), None),
        None if len > whole => (resp.status(StatusCode::PAYLOAD_TOO_LARGE), None),
        None => (resp, Some(0..len)),
    }
}

/// The answer to one request. `unasked` tells a file only in the cloud that the user has not
/// asked for (`coxswain_core::cloud::unasked`; a test passes its own).
pub fn respond(req: &Request<Vec<u8>>, unasked: impl Fn(&Path) -> bool) -> Response<Vec<u8>> {
    let origin = allowed_origin(req);
    let answer = || Response::builder().header(header::ACCESS_CONTROL_ALLOW_ORIGIN, &origin).header(header::VARY, "Origin");
    let status = |s: StatusCode| answer().status(s).body(Vec::new()).expect("a plain answer");
    let Some(path) = path_of(req) else { return status(StatusCode::FORBIDDEN) };
    if unasked(&path) {
        return status(StatusCode::FORBIDDEN);
    }
    let read = || -> std::io::Result<Response<Vec<u8>>> {
        // A file inside an archive (a picture in a zip): unpacked into memory, never copied to
        // the disk, served whole; one larger than `MAX_INSIDE` is not.
        // Only the preview asks so (`?inside`); a grid's tiles ask for `?thumb`, above.
        let has = |w: &str| req.uri().query().is_some_and(|q| q.split('&').any(|p| p == w));
        // A grid's tile of a picture inside an archive (`?thumb`): a small PNG made in memory.
        if has("thumb")
            && !path.exists()
            && let Some((archive, _)) = coxswain_core::archive::split(&path)
        {
            return Ok(thumb(&path, &archive)?.map_or_else(
                || status(StatusCode::UNSUPPORTED_MEDIA_TYPE),
                |(mime, body)| answer().header(header::CONTENT_TYPE, mime).header(header::CACHE_CONTROL, "private, max-age=600").header(header::X_CONTENT_TYPE_OPTIONS, "nosniff").header(header::CONTENT_SECURITY_POLICY, "sandbox").body(body).expect("a tile's answer"),
            ));
        }
        if has("inside")
            && !path.exists()
            && let Some((archive, _)) = coxswain_core::archive::split(&path)
        {
            let Some(bytes) = inside(&path, &archive, !has("once"), false)? else {
                return Ok(status(StatusCode::PAYLOAD_TOO_LARGE));
            };
            if !crate::sealed_check::without("movies") && coxswain_core::movie_refs::names_another(&mut std::io::Cursor::new(&bytes[..]))? {
                return Ok(status(StatusCode::FORBIDDEN));
            }
            let len = bytes.len() as u64;
            let mime = content_type(&bytes[..bytes.len().min(8192)], &path);
            let mut resp = answer().header(header::CONTENT_TYPE, &mime).header(header::X_CONTENT_TYPE_OPTIONS, "nosniff").header(header::ACCEPT_RANGES, "bytes").header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "content-range");
            if mime != "application/pdf" {
                resp = resp.header(header::CONTENT_SECURITY_POLICY, "sandbox");
            }
            let (mut resp, part) = ranged(req, resp, len, MAX_RANGE, MAX_INSIDE);
            let body = match part {
                None => Vec::new(),
                // Not copied when it is not kept for the next request.
                Some(p) if p == (0..len) => {
                    resp = resp.header(header::CONTENT_LENGTH, len);
                    std::sync::Arc::try_unwrap(bytes).unwrap_or_else(|kept| kept.to_vec())
                }
                Some(p) => bytes[p.start as usize..p.end as usize].to_vec(),
            };
            return Ok(resp.body(body).expect("a file's answer"));
        }
        // A plain file only: a FIFO under the cursor would park a thread for ever, a link to a
        // device be read without end (#1817).
        let mut file = coxswain_core::fs::open_regular(&path)?;
        let len = file.metadata()?.len();
        // A movie that names another address to play is not played: the player would open it
        // with its own means, which no page's policy covers.
        if !crate::sealed_check::without("movies") && coxswain_core::movie_refs::file_names_another(&path, &mut file, 0..len)? {
            return Ok(status(StatusCode::FORBIDDEN));
        }
        file.seek(SeekFrom::Start(0))?;
        let mut magic = Vec::with_capacity(len.min(8192) as usize);
        (&mut file).take(8192).read_to_end(&mut magic)?;
        let mime = content_type(&magic, &path);
        let mut resp = answer().header(header::CONTENT_TYPE, &mime).header(header::X_CONTENT_TYPE_OPTIONS, "nosniff").header(header::ACCEPT_RANGES, "bytes").header(header::ACCESS_CONTROL_EXPOSE_HEADERS, "content-range");
        // Whatever is shown in a frame of its own runs no script and reaches no origin. Not on a
        // PDF: the browsers' PDF viewers do not open under a sandbox (WebView2 blocks them).
        if mime != "application/pdf" {
            resp = resp.header(header::CONTENT_SECURITY_POLICY, "sandbox");
        }
        let (resp, part) = ranged(req, resp, len, MAX_RANGE, MAX_WHOLE);
        let body = match part {
            None => Vec::new(),
            Some(p) if p == (0..len) => {
                if len > magic.len() as u64 {
                    let rest = len - magic.len() as u64;
                    magic.reserve(rest as usize);
                    file.take(rest).read_to_end(&mut magic)?;
                }
                magic
            }
            Some(p) => {
                let mut buf = Vec::with_capacity((p.end - p.start) as usize);
                file.seek(SeekFrom::Start(p.start))?;
                file.take(p.end - p.start).read_to_end(&mut buf)?;
                buf
            }
        };
        Ok(resp.body(body).expect("a file's answer"))
    };
    match read() {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => status(StatusCode::NOT_FOUND),
        // Locked, its password not known (or wrong): told apart, so the preview asks for it.
        Err(e) if e.to_string() == coxswain_core::archive::LOCKED => status(StatusCode::UNAUTHORIZED),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => status(StatusCode::FORBIDDEN),
        // No plain file (a FIFO, a device): never served (`open_regular`).
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => status(StatusCode::FORBIDDEN),
        Err(_) => status(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn get(path: &Path, range: Option<&str>) -> Request<Vec<u8>> {
        let enc: String = path.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let mut r = Request::builder().uri(format!("asset://localhost/{enc}"));
        if let Some(v) = range {
            r = r.header("range", v);
        }
        r.body(Vec::new()).unwrap()
    }

    /// Linux and the BSDs (Tauri builds those with `tauri.linux.conf.json`) let the app's page
    /// play a `blob:`, for a WebKitGTK that plays nothing from `asset:` (`Media.svelte`); that
    /// policy is the one for every system with only that added, and no other system gets it.
    /// With WebKitGTK 2.54 or newer the app takes it out again at start
    /// (`media_limits::page_plays_blobs`).
    #[test]
    fn only_linux_and_the_bsds_play_media_from_a_blob() {
        let csp = |file: &str| {
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap()).unwrap();
            v["app"]["security"]["csp"].as_str().unwrap().to_string()
        };
        let (all, linux) = (csp("tauri.conf.json"), csp("tauri.linux.conf.json"));
        let media = "media-src 'self' asset: http://asset.localhost;";
        assert!(all.contains(media) && !all.contains("media-src 'self' asset: http://asset.localhost blob:"));
        assert_eq!(linux, all.replace(media, "media-src 'self' asset: http://asset.localhost blob:;"));
    }

    #[test]
    fn only_the_apps_own_origins_are_let_read() {
        let from = |o: &str| allowed_origin(&Request::builder().uri("asset://localhost/x").header("origin", o).body(Vec::new()).unwrap());
        assert_eq!(from("tauri://localhost"), "tauri://localhost");
        assert_eq!(from("http://tauri.localhost"), "http://tauri.localhost");
        assert_eq!(from("http://localhost:1420"), if cfg!(debug_assertions) { "http://localhost:1420" } else { ORIGIN });
        for other in ["null", "*", "asset://localhost", "http://asset.localhost", "http://localhost:1420/x", "http://evil.example", ""] {
            assert_eq!(from(other), ORIGIN, "{other}");
        }
    }

    #[test]
    fn a_file_only_in_the_cloud_is_refused_until_asked_for() {
        let dir = std::env::temp_dir().join(format!("coxswain-test-asset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (photo, online) = (dir.join("photo.png"), dir.join("cloud.pdf"));
        std::fs::write(&photo, b"\x89PNG\r\n\x1a\nrest").unwrap();
        std::fs::write(&online, b"%PDF-1.4 secret").unwrap();
        let mut asked = false;
        let cloud = |asked: bool| move |p: &Path| p.ends_with("cloud.pdf") && !asked;
        let r = respond(&get(&photo, None), cloud(asked));
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::OK, &b"\x89PNG\r\n\x1a\nrest"[..]));
        assert_eq!(r.headers()[header::CONTENT_TYPE], "image/png");
        let r = respond(&get(&online, None), cloud(asked));
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert!(r.body().is_empty());
        assert_eq!(respond(&get(&online, Some("bytes=0-3")), cloud(asked)).status(), StatusCode::FORBIDDEN);
        // The user pressed "Download and preview".
        asked = true;
        let r = respond(&get(&online, None), cloud(asked));
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::OK, &b"%PDF-1.4 secret"[..]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A song or a PDF inside a zip is served from memory a range at a time, from one unpacking,
    /// and anew once the zip has changed.
    #[test]
    fn inside_an_archive_in_ranges() {
        let dir = std::env::temp_dir().join(format!("coxswain-test-inside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (song, zip) = (dir.join("song.mp3"), dir.join("music.zip"));
        let none = |_: &Path| false;
        let ask = |range: Option<&str>| {
            let mut r = get(&zip.join("song.mp3"), range);
            *r.uri_mut() = format!("{}?inside", r.uri()).parse().unwrap();
            respond(&r, none)
        };
        std::fs::write(&song, b"0123456789").unwrap();
        coxswain_core::archive::create(&zip, std::slice::from_ref(&song)).unwrap();
        let r = ask(Some("bytes=2-4"));
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::PARTIAL_CONTENT, &b"234"[..]));
        assert_eq!(r.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(ask(Some("bytes=-3")).body().as_slice(), b"789");
        assert_eq!(ask(Some("bytes=10-")).status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(ask(None).body().as_slice(), b"0123456789");
        assert!(!dir.join("music.zip").join("song.mp3").exists(), "no copy made");
        std::fs::remove_file(&zip).unwrap();
        std::fs::write(&song, b"abcdefghijklmnop").unwrap();
        coxswain_core::archive::create(&zip, std::slice::from_ref(&song)).unwrap();
        assert_eq!(ask(Some("bytes=0-2")).headers()[header::CONTENT_RANGE], "bytes 0-2/16", "the changed zip read anew");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A locked file inside an archive: refused as locked (401, which the preview asks the
    /// password for) until the right password is known, then served from memory: the wrong one
    /// is told by the checksum before a byte is served. The preview's retry (`&try=n`) is the
    /// same request.
    #[test]
    fn a_locked_file_inside_is_served_once_its_password_is_known() {
        let dir = std::env::temp_dir().join(format!("coxswain-test-inside-locked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pic, zip) = (dir.join("photo.png"), dir.join("locked.zip"));
        let none = |_: &Path| false;
        let ask = |q: &str| {
            let mut r = get(&zip.join("photo.png"), None);
            *r.uri_mut() = format!("{}?{q}", r.uri()).parse().unwrap();
            respond(&r, none)
        };
        std::fs::write(&pic, b"\x89PNG\r\n\x1a\nnot much of a picture").unwrap();
        coxswain_core::archive::create_locked(&zip, std::slice::from_ref(&pic), Some("hunter2"), false).unwrap();
        // Packing it kept its password for this run, as for the user: not here.
        coxswain_core::archive::forget(&zip);
        assert_eq!(ask("inside").status(), StatusCode::UNAUTHORIZED, "locked, no password");
        coxswain_core::archive::remember(&zip, "wrong");
        assert_eq!(ask("inside&try=1").status(), StatusCode::UNAUTHORIZED, "a wrong password");
        coxswain_core::archive::remember(&zip, "hunter2");
        let r = ask("inside&try=2");
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::OK, &b"\x89PNG\r\n\x1a\nnot much of a picture"[..]));
        coxswain_core::archive::forget(&zip);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A grid's tile of a picture inside a zip is a small PNG made in memory, and neither it nor
    /// a comic's page (`once`) is kept unpacked; text is no tile.
    #[test]
    fn a_tile_of_a_picture_inside_an_archive() {
        let dir = std::env::temp_dir().join(format!("coxswain-test-inside-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pic, note, zip) = (dir.join("wide.ppm"), dir.join("note.txt"), dir.join("pics.zip"));
        let mut png = b"P6\n600 300\n255\n".to_vec();
        png.resize(png.len() + 600 * 300 * 3, 0x80);
        std::fs::write(&pic, &png).unwrap();
        std::fs::write(&note, "no picture").unwrap();
        coxswain_core::archive::create(&zip, &[pic, note]).unwrap();
        let none = |_: &Path| false;
        let ask = |name: &str, q: &str| {
            let mut r = get(&zip.join(name), None);
            *r.uri_mut() = format!("{}?{q}", r.uri()).parse().unwrap();
            respond(&r, none)
        };
        let r = ask("wide.ppm", "thumb");
        assert_eq!((r.status(), r.headers()[header::CONTENT_TYPE].to_str().unwrap()), (StatusCode::OK, "image/png"));
        assert!(r.body().len() < png.len() / 10 && r.body().starts_with(b"\x89PNG"), "a much smaller PNG");
        assert_eq!(ask("note.txt", "thumb").status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(ask("wide.ppm", "inside&once").body().as_slice(), png.as_slice());
        let kept = kept().lock().unwrap().as_ref().is_some_and(|(p, ..)| p.starts_with(&zip));
        assert!(!kept, "neither is kept unpacked");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// In a solid 7z every file but the first of its block is reached only by unpacking those
    /// before it: a grid's tile of one is an icon (415), unpacked not at all, so a grid of many
    /// pictures does not unpack the block once for each; the first is a tile as in a zip.
    #[test]
    fn no_tile_further_into_a_solid_block() {
        let dir = std::env::temp_dir().join(format!("coxswain-test-inside-solid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let seven = dir.join("pics.7z");
        let mut pic = b"P6\n40 20\n255\n".to_vec();
        pic.resize(pic.len() + 40 * 20 * 3, 0x80);
        let names = ["a.ppm", "b.ppm", "c.ppm"];
        let mut w = sevenz_rust2::ArchiveWriter::create(&seven).unwrap();
        let entries = names.iter().map(|n| {
            let mut e = sevenz_rust2::ArchiveEntry::new_file(n);
            e.size = pic.len() as u64;
            e
        });
        let readers = names.iter().map(|_| sevenz_rust2::SourceReader::new(std::io::Cursor::new(pic.clone()))).collect();
        w.push_archive_entries(entries.collect(), readers).unwrap();
        w.finish().unwrap();
        let ask = |name: &str| {
            let mut r = get(&seven.join(name), None);
            *r.uri_mut() = format!("{}?thumb", r.uri()).parse().unwrap();
            respond(&r, |_: &Path| false)
        };
        assert_eq!(ask("b.ppm").status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(ask("c.ppm").status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let r = ask("a.ppm");
        assert_eq!((r.status(), r.headers()[header::CONTENT_TYPE].to_str().unwrap()), (StatusCode::OK, "image/png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ranges_and_bad_paths() {
        let dir = std::env::temp_dir().join(format!("coxswain-test-range-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("clip.bin");
        std::fs::write(&f, b"0123456789").unwrap();
        let none = |_: &Path| false;
        let r = respond(&get(&f, Some("bytes=2-4")), none);
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::PARTIAL_CONTENT, &b"234"[..]));
        assert_eq!(r.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(respond(&get(&f, Some("bytes=7-")), none).body().as_slice(), b"789");
        assert_eq!(respond(&get(&f, Some("bytes=-3")), none).body().as_slice(), b"789");
        assert_eq!(respond(&get(&f, Some("bytes=8-99")), none).body().as_slice(), b"89");
        assert_eq!(respond(&get(&f, Some("bytes=10-")), none).status(), StatusCode::RANGE_NOT_SATISFIABLE);
        // `HEAD` says how long the answer would be and sends none of it.
        let head = |range| {
            let mut req = get(&f, range);
            *req.method_mut() = tauri::http::Method::HEAD;
            let r = respond(&req, none);
            (r.status(), r.headers()[header::CONTENT_LENGTH].to_str().unwrap().to_string(), r.body().len())
        };
        assert_eq!(head(Some("bytes=2-4")), (StatusCode::PARTIAL_CONTENT, "3".into(), 0));
        assert_eq!(head(None), (StatusCode::OK, "10".into(), 0));
        assert_eq!(respond(&get(&f, None), none).headers()[header::CONTENT_SECURITY_POLICY], "sandbox");
        assert_eq!(respond(&get(&dir.join("gone"), None), none).status(), StatusCode::NOT_FOUND);
        // `..` and relative paths never reach the disk.
        let up = Request::builder().uri(format!("asset://localhost/{}%2F..%2Fclip.bin", dir.display().to_string().replace('/', "%2F"))).body(Vec::new()).unwrap();
        assert_eq!(respond(&up, none).status(), StatusCode::FORBIDDEN);
        let rel = Request::builder().uri("asset://localhost/clip.bin").body(Vec::new()).unwrap();
        assert_eq!(respond(&rel, none).status(), StatusCode::FORBIDDEN);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_web_page_is_never_served_as_one() {
        let ty = |bytes: &[u8], name: &str| content_type(bytes, Path::new(name));
        let page = b"<!DOCTYPE html><html><script>fetch('asset://localhost/%2Fetc%2Fpasswd')</script>";
        assert_eq!(ty(page, "/home/me/invoice.pdf"), "text/plain");
        assert_eq!(ty(page, "/home/me/page.html"), "text/plain");
        assert_eq!(ty(b"<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"/>", "/home/me/a.xhtml"), "text/plain");
        assert_eq!(ty(b"not a pdf at all", "/home/me/a.PDF"), "text/plain");
        assert_eq!(ty(b"%PDFnot", "/home/me/a.bin"), "text/plain");
        assert_eq!(ty(b"\0\x01\x02 unknown", "/home/me/a.weird"), "application/octet-stream");
        assert_eq!(ty(b"%PDF-1.7\n%\xe2\xe3", "/home/me/a.pdf"), "application/pdf");
        assert_eq!(ty(b"\x89PNG\r\n\x1a\nrest", "/home/me/a.png"), "image/png");
        assert_eq!(ty(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", "/home/me/a.svg"), "image/svg+xml");
        assert_eq!(ty(b"body { color: red }", "/home/me/a.css"), "text/css");
        // A real PDF opens in the viewer; anything else may not run script in its frame.
        let dir = std::env::temp_dir().join(format!("coxswain-test-type-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (fake, real) = (dir.join("fake.pdf"), dir.join("real.pdf"));
        std::fs::write(&fake, page).unwrap();
        std::fs::write(&real, b"%PDF-1.4 body").unwrap();
        let r = respond(&get(&fake, None), |_: &Path| false);
        assert_eq!((r.headers()[header::CONTENT_TYPE].to_str().unwrap(), r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap()), ("text/plain", "sandbox"));
        assert_eq!(r.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        let r = respond(&get(&real, None), |_: &Path| false);
        assert_eq!(r.headers()[header::CONTENT_TYPE], "application/pdf");
        assert!(r.headers().get(header::CONTENT_SECURITY_POLICY).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
