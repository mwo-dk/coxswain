//! Text that only an installed program can get, when it is installed:
//! - words in pictures, screenshots and scans: `tesseract` (OCR);
//! - scanned PDFs, which have pictures of pages instead of text: `pdftoppm` makes the pictures;
//! - older Office formats and drawings (.doc, .ppt, .pub, Visio …): LibreOffice makes a PDF,
//!   read as any PDF;
//! - PostScript (.ps, .eps): Ghostscript writes out its text, with `-dSAFER`, as PostScript is
//!   a programming language. Without Ghostscript it is read as the plain text it is.
//!
//! The programs run at the lowest priority, with a time limit, into a folder of their own that
//! is removed afterwards. Photos from a camera are not read: they seldom have words, and there
//! are thousands of them.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::tools;

/// The programs, each with what it reads, for Settings.
pub const PROGRAMS: &[&str] = &["tesseract", "pdftoppm", "soffice", "gs"];
/// What Ghostscript reads.
pub const POSTSCRIPT: &[&str] = &["ps", "eps"];

/// Pictures tesseract reads.
pub const PICTURES: &[&str] = &["png", "jpg", "jpeg", "jpe", "tif", "tiff", "webp", "bmp"];
/// Formats LibreOffice turns into a PDF and the built-in readers do not know.
pub const OFFICE: &[&str] = &[
    "doc", "dot", "wps", "wpd", "pub", "ppt", "pps", "pot", "vsd", "vsdx", "odg", "sxw", "sxi",
    "sxd", "lwp", "pages", "key", "wri", "wk1", "wks", "123", "sxc", "abw", "cwk", "numbers",
];
/// Pages of a scanned PDF read, at most.
const MAX_PAGES: u32 = 30;
const TIMEOUT: Duration = Duration::from_secs(120);
/// Time a scanned PDF gets in all, its pictures made and every page read: half a minute a page
/// on a slow machine. A PDF of noise stops sooner, at its first page that takes `TIMEOUT`.
const PDF_TIMEOUT: Duration = Duration::from_secs(900);

/// Which of `PROGRAMS` are installed, looked for now: one installed while the helper runs is
/// used from the next scan, a few stats per file read.
pub fn found() -> Vec<(&'static str, Option<PathBuf>)> {
    PROGRAMS.iter().map(|p| (*p, program(p))).collect()
}

/// `name` installed; Ghostscript is `gswin64c` on Windows.
fn program(name: &str) -> Option<PathBuf> {
    tools::which(name).or_else(|| (name == "gs").then(|| tools::which("gswin64c")).flatten())
}

/// Every kind `extensions` can name, whatever is installed.
pub fn kinds() -> Vec<&'static str> {
    [PICTURES, &["pdf"], OFFICE, POSTSCRIPT].concat()
}

/// The extensions installed programs read now: they are read again when that changes.
pub fn extensions() -> Vec<&'static str> {
    let mut v = vec![];
    if program("tesseract").is_some() {
        v.extend(PICTURES);
        if program("pdftoppm").is_some() {
            v.push("pdf");
        }
    }
    if program("soffice").is_some() {
        v.extend(OFFICE);
    }
    if program("gs").is_some() {
        v.extend(POSTSCRIPT);
    }
    v
}

/// The text of a PostScript file, as Ghostscript draws it, without the PostScript itself; as
/// plain text when Ghostscript is not installed.
pub fn postscript(path: &Path, max: u64) -> Option<String> {
    let Some(gs) = program("gs") else {
        return super::plain::text(path, max);
    };
    let eps = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("eps"));
    let mut args = vec![
        OsStr::new("-dSAFER"),
        OsStr::new("-dBATCH"),
        OsStr::new("-dNOPAUSE"),
        OsStr::new("-dQUIET"),
        OsStr::new("-sDEVICE=txtwrite"),
        OsStr::new("-sOutputFile=-"),
    ];
    if eps {
        args.push(OsStr::new("-dEPSCrop"));
    }
    args.push(path.as_os_str());
    let out = tools::output(&gs, &args, TIMEOUT, super::MAX_TEXT as u64)?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// tesseract's languages: English and the language Coxswain is set to (the system's, when it
/// is set to "auto") when installed, else what is. Read once: the search helper reads no
/// catalogue, so the setting is read from config.toml here.
pub(crate) fn languages(tesseract: &Path) -> &'static str {
    static LANGS: OnceLock<String> = OnceLock::new();
    LANGS.get_or_init(|| {
        let out = tools::output(
            tesseract,
            &[OsStr::new("--list-langs")],
            Duration::from_secs(10),
            64 * 1024,
        )
        .unwrap_or_default();
        let installed: Vec<String> = String::from_utf8_lossy(&out)
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != "osd")
            .map(str::to_string)
            .collect();
        let code = own_language();
        let chosen: Vec<&str> = ["eng", code]
            .into_iter()
            .filter(|c| installed.iter().any(|i| i == c))
            .collect();
        if chosen.is_empty() {
            installed.first().cloned().unwrap_or_else(|| "eng".into())
        } else {
            chosen.join("+")
        }
    })
}

/// Tesseract's ISO 639-2 name of the language Coxswain is set to (the system's, when it is set
/// to "auto"), for the languages Coxswain speaks and a few more; "" for another.
pub(crate) fn own_language() -> &'static str {
    // BCP 47 to tesseract's ISO 639-2 names, for the languages Coxswain speaks and a few more.
    let set = crate::config::Config::load()
        .map(|c| c.language)
        .unwrap_or_default();
    let own = if set.is_empty() || set == "auto" {
        sys_locale::get_locale().unwrap_or_default()
    } else {
        set
    }
    .to_ascii_lowercase();
    match own.split(['-', '_']).next().unwrap_or("") {
        "da" => "dan",
        "sv" => "swe",
        "nb" | "nn" | "no" => "nor",
        "fi" => "fin",
        "et" => "est",
        "lv" => "lav",
        "lt" => "lit",
        "de" => "deu",
        "fr" => "fra",
        "it" => "ita",
        "nl" => "nld",
        "es" => "spa",
        "ca" => "cat",
        "eu" => "eus",
        "he" | "iw" => "heb",
        "pl" => "pol",
        "pt" => "por",
        _ => "",
    }
}

/// The words tesseract finds in a picture, given `limit`.
fn ocr(tesseract: &Path, picture: &Path, limit: Duration) -> Option<String> {
    let args = [
        picture.as_os_str(),
        OsStr::new("stdout"),
        OsStr::new("-l"),
        OsStr::new(languages(tesseract)),
        OsStr::new("--psm"),
        OsStr::new("3"),
    ];
    let out = tools::output(tesseract, &args, limit, super::MAX_TEXT as u64)?;
    let text = String::from_utf8_lossy(&out).into_owned();
    // A picture without words gives a few stray letters.
    (text
        .split_whitespace()
        .filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 3)
        .count()
        >= 3)
        .then_some(text)
}

/// The words in a picture, unless it is a photo from a camera. Nothing is read of it when
/// tesseract is not installed.
pub fn picture(path: &Path, _max: u64) -> Option<String> {
    let tesseract = program("tesseract")?;
    if camera_photo(path) {
        return None;
    }
    ocr(&tesseract, path, TIMEOUT)
}

/// The words on the pages of a PDF that has pictures of pages instead of text, all of it read
/// within `PDF_TIMEOUT`.
pub fn scanned_pdf(path: &Path) -> Option<String> {
    let (pdftoppm, tesseract) = (program("pdftoppm")?, program("tesseract")?);
    let deadline = std::time::Instant::now() + PDF_TIMEOUT;
    let left = || deadline.saturating_duration_since(std::time::Instant::now());
    let scratch = crate::fs::Scratch::new().ok()?;
    let last = MAX_PAGES.to_string();
    let prefix = scratch.join("page");
    let args = [
        OsStr::new("-r"),
        OsStr::new("200"),
        OsStr::new("-gray"),
        OsStr::new("-png"),
        OsStr::new("-l"),
        OsStr::new(&last),
        path.as_os_str(),
        prefix.as_os_str(),
    ];
    tools::output(&pdftoppm, &args, left().min(TIMEOUT), 1024)?;
    let mut pages: Vec<PathBuf> = std::fs::read_dir(&*scratch)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    pages.sort();
    let text = read_pages(&pages, left, |page, limit| {
        let start = std::time::Instant::now();
        match ocr(&tesseract, page, limit) {
            Some(text) => Page::Words(text),
            None if start.elapsed() >= limit => Page::TimedOut,
            None => Page::NoWords,
        }
    });
    (!text.is_empty()).then(|| text.join("\n"))
}

/// What reading one page gave.
enum Page {
    Words(String),
    NoWords,
    TimedOut,
}

/// The words of each of `pages` by `read`, given the time `left`: none read once it is gone,
/// and none after the first page that runs out of time (a PDF of noise would take each page's
/// limit in turn).
fn read_pages(pages: &[PathBuf], left: impl Fn() -> Duration, mut read: impl FnMut(&Path, Duration) -> Page) -> Vec<String> {
    let mut text = vec![];
    for page in pages {
        let limit = left().min(TIMEOUT);
        if limit.is_zero() {
            break;
        }
        match read(page, limit) {
            Page::Words(t) => text.push(t),
            Page::NoWords => {}
            Page::TimedOut => break,
        }
    }
    text
}

/// An older Office file or a drawing, made into a PDF by LibreOffice and read as one.
pub fn office(path: &Path, max: u64) -> Option<String> {
    let soffice = program("soffice")?;
    let scratch = crate::fs::Scratch::new().ok()?;
    // LibreOffice reads a path as text: one that is none would open another file.
    for p in [path, &scratch] {
        crate::images::text(p).ok()?;
    }
    // A profile of its own, so neither a running LibreOffice nor a preview being made holds it.
    let url = format!(
        "-env:UserInstallation={}",
        libreoffice_profile("libreoffice-index-profile").ok()?
    );
    let args = [
        OsStr::new(&url),
        OsStr::new("--headless"),
        OsStr::new("--norestore"),
        OsStr::new("--convert-to"),
        OsStr::new("pdf"),
        OsStr::new("--outdir"),
        scratch.as_os_str(),
        path.as_os_str(),
    ];
    tools::output(&soffice, &args, TIMEOUT, 64 * 1024)?;
    let pdf = std::fs::read_dir(&*scratch)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "pdf"))?;
    super::pdf::text(&pdf, max.max(std::fs::metadata(&pdf).ok()?.len()))
}

/// What LibreOffice must never do with a document it only converts: run its macros (all macro
/// execution off, and security level 3, "very high", behind it), or fetch what it links: no
/// trusted folder (a document there may update its links itself), no link from an untrusted
/// document, Writer links 0 (never), Calc links 1 (never), and no recalculation on load (1,
/// never), which would run a `WEBSERVICE` formula. Not `DisableActiveContent`: it draws an
/// embedded formula or chart as an empty box. One item per line, as LibreOffice writes them.
const LIBREOFFICE_SETTINGS: [&str; 8] = [
    r#"<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop></item>"#,
    r#"<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>"#,
    r#"<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="SecureURL" oor:op="fuse"><value></value></prop></item>"#,
    r#"<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="BlockUntrustedRefererLinks" oor:op="fuse"><value>true</value></prop></item>"#,
    r#"<item oor:path="/org.openoffice.Office.Calc/Formula/Load"><prop oor:name="ODFRecalcMode" oor:op="fuse"><value>1</value></prop></item>"#,
    r#"<item oor:path="/org.openoffice.Office.Calc/Formula/Load"><prop oor:name="OOXMLRecalcMode" oor:op="fuse"><value>1</value></prop></item>"#,
    r#"<item oor:path="/org.openoffice.Office.Writer/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>0</value></prop></item>"#,
    r#"<item oor:path="/org.openoffice.Office.Calc/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>1</value></prop></item>"#,
];

/// A LibreOffice profile folder named `name` in the cache, as the `file:` URL its
/// `-env:UserInstallation` wants, with `LIBREOFFICE_SETTINGS` in place. Refused where the
/// cache's path is no valid text: LibreOffice would make a new profile elsewhere, without them.
pub fn libreoffice_profile(name: &str) -> Result<String, String> {
    profile_in(&crate::dirs::cache_dir().ok_or_else(|| crate::t!("err.no_cache_folder"))?, name)
}

fn profile_in(cache: &Path, name: &str) -> Result<String, String> {
    let profile = cache.join("coxswain").join(name);
    let url = file_url(crate::images::text(&profile)?);
    lock_profile(&profile).ok_or_else(|| crate::t!("err.no_cache_folder"))?;
    Ok(url)
}

/// A folder as a `file:` URL: a space, `#`, `%` or a letter beyond ASCII in it percent-encoded,
/// as in `C:\Users\John Doe`, which LibreOffice would not take as it is.
pub(crate) fn file_url(path: &str) -> String {
    let mut url = String::from("file:///");
    for b in path.replace('\\', "/").trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/:".contains(&b) {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

/// Puts `LIBREOFFICE_SETTINGS` into the profile at `profile`. LibreOffice rewrites the file as
/// it ends, keeping what is there, so it is written again only when one of them is missing.
fn lock_profile(profile: &Path) -> Option<()> {
    let settings = profile.join("user").join("registrymodifications.xcu");
    if std::fs::read_to_string(&settings)
        .is_ok_and(|s| LIBREOFFICE_SETTINGS.iter().all(|i| s.contains(i)))
    {
        return Some(());
    }
    std::fs::create_dir_all(settings.parent()?).ok()?;
    let head = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">"#;
    std::fs::write(
        &settings,
        format!(
            "{head}\n{}\n</oor:items>\n",
            LIBREOFFICE_SETTINGS.join("\n")
        ),
    )
    .ok()
}

/// A JPEG whose EXIF names the camera that took it.
fn camera_photo(path: &Path) -> bool {
    use std::io::Read;
    let mut head = vec![];
    if std::fs::File::open(path)
        .and_then(|f| f.take(128 * 1024).read_to_end(&mut head))
        .is_err()
        || !head.starts_with(&[0xFF, 0xD8])
    {
        return false;
    }
    let Some(at) = head.windows(6).position(|w| w == b"Exif\0\0") else {
        return false;
    };
    has_make(&head[at + 6..])
}

/// Whether the TIFF structure in EXIF has the Make tag (0x010F) in its first directory.
fn has_make(tiff: &[u8]) -> bool {
    let big = match tiff.get(..2) {
        Some(b"MM") => true,
        Some(b"II") => false,
        _ => return false,
    };
    let u16_at = |i: usize| {
        tiff.get(i..i + 2).map(|b| {
            if big {
                u16::from_be_bytes([b[0], b[1]])
            } else {
                u16::from_le_bytes([b[0], b[1]])
            }
        })
    };
    let u32_at = |i: usize| {
        tiff.get(i..i + 4).map(|b| {
            if big {
                u32::from_be_bytes([b[0], b[1], b[2], b[3]])
            } else {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            }
        })
    };
    let Some(ifd) = u32_at(4).map(|o| o as usize) else {
        return false;
    };
    let Some(n) = u16_at(ifd) else { return false };
    (0..n as usize)
        .filter_map(|i| u16_at(ifd + 2 + i * 12))
        .any(|tag| tag == 0x010F)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scanned PDF of noise: reading stops at the first page that runs out of time, and
    /// none starts once the file's time is gone. The pages read are counted.
    #[test]
    fn a_scanned_pdf_stops_at_its_first_page_out_of_time_and_at_its_deadline() {
        let pages: Vec<PathBuf> = (0..30).map(|i| PathBuf::from(format!("page-{i:02}.png"))).collect();
        let read = std::cell::Cell::new(0);
        let text = read_pages(&pages, || PDF_TIMEOUT, |_, _| {
            read.set(read.get() + 1);
            if read.get() == 3 { Page::TimedOut } else { Page::Words("a page of words".into()) }
        });
        assert_eq!((read.get(), text.len()), (3, 2));
        // Each page takes 100 s of a file's 900: nine are started, each given what is left.
        let (spent, limits) = (std::cell::Cell::new(Duration::ZERO), std::cell::RefCell::new(vec![]));
        let text = read_pages(&pages, || PDF_TIMEOUT.saturating_sub(spent.get()), |_, limit| {
            limits.borrow_mut().push(limit);
            spent.set(spent.get() + Duration::from_secs(100));
            Page::NoWords
        });
        assert!(text.is_empty());
        assert_eq!(*limits.borrow(), [[TIMEOUT; 8].as_slice(), &[Duration::from_secs(100)]].concat());
    }

    /// A cache whose path is no valid text gets no profile: LibreOffice would use another one,
    /// without the lock on macros and links (#2000).
    #[cfg(unix)]
    #[test]
    fn no_libreoffice_profile_in_a_look_alike_cache() {
        let cache = Path::new("/c").join(<OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"a\xff"));
        assert!(profile_in(&cache, "p").is_err_and(|e| e.ends_with(&crate::t!("err.odd_path"))));
    }

    /// A converting LibreOffice runs no macro and fetches no link, also once a profile it
    /// rewrote lost the settings, or with a setting turned back on.
    #[test]
    fn libreoffice_profile_turns_macros_and_links_off() {
        let d = std::env::temp_dir().join(format!("coxswain-lo-profile-{}", std::process::id()));
        let file = d.join("user").join("registrymodifications.xcu");
        let all = |s: &str| LIBREOFFICE_SETTINGS.iter().all(|i| s.contains(i));
        lock_profile(&d).unwrap();
        assert!(all(&std::fs::read_to_string(&file).unwrap()));
        std::fs::write(
            &file,
            std::fs::read_to_string(&file)
                .unwrap()
                .replace("<value>true</value>", "<value>false</value>"),
        )
        .unwrap();
        lock_profile(&d).unwrap();
        assert!(all(&std::fs::read_to_string(&file).unwrap()));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// With LibreOffice installed (it is not on CI): a document whose picture, section and OLE
    /// object are linked to a listener on 127.0.0.1. A profile that trusts the document's folder
    /// and always updates links makes LibreOffice fetch them; the same profile once Coxswain has
    /// put its settings in fetches nothing. It guards the settings as a whole: emptying the
    /// trusted folders and never updating links each close it, the rest are defence in depth.
    #[test]
    fn a_converting_libreoffice_fetches_no_linked_content() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let Some(soffice) = program("soffice") else {
            return;
        };
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        // Ends with the test process: accept blocks until then.
        std::thread::spawn(move || {
            for mut c in server.incoming().flatten() {
                seen.fetch_add(1, Ordering::SeqCst);
                // A connection that sends nothing must not keep the next one out.
                let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(1)));
                let _ = c.read(&mut [0; 4096]);
                let _ = c.write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let d = std::env::temp_dir().join(format!("coxswain-lo-links-{}", std::process::id()));
        let docs = d.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let doc = docs.join("linked.fodt");
        let link = |what: &str| {
            format!(
                r#"xlink:href="http://127.0.0.1:{port}/{what}" xlink:type="simple" xlink:show="embed""#
            )
        };
        std::fs::write(&doc, format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text"><office:body><office:text>
<text:p>Linked<draw:frame draw:name="p" text:anchor-type="as-char" svg:width="2cm" svg:height="2cm"><draw:image {} xlink:actuate="onLoad"/></draw:frame></text:p>
<text:section text:name="s"><text:section-source {}/><text:p>old</text:p></text:section>
<text:p><draw:frame draw:name="o" text:anchor-type="as-char" svg:width="2cm" svg:height="2cm"><draw:object {} xlink:actuate="onLoad"/></draw:frame></text:p>
</office:text></office:body></office:document>"#,
            link("picture.png"), link("section.odt"), link("object.ods")
        )).unwrap();
        let profile = d.join("profile");
        let settings = profile.join("user").join("registrymodifications.xcu");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="SecureURL" oor:op="fuse"><value><it>{}</it></value></prop></item>
<item oor:path="/org.openoffice.Office.Writer/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>2</value></prop></item>
</oor:items>
"#,
            file_url(&docs.to_string_lossy())
        )).unwrap();
        let convert = || {
            let url = format!(
                "-env:UserInstallation={}",
                file_url(&profile.to_string_lossy())
            );
            let out = d.join("out");
            let args = [
                OsStr::new(&url),
                OsStr::new("--headless"),
                OsStr::new("--norestore"),
                OsStr::new("--convert-to"),
                OsStr::new("pdf"),
                OsStr::new("--outdir"),
                out.as_os_str(),
                doc.as_os_str(),
            ];
            tools::output(&soffice, &args, crate::test_limit(TIMEOUT), 64 * 1024).is_some()
                && out.join("linked.pdf").exists()
        };
        // A LibreOffice that cannot convert here (a sandboxed package) proves nothing either way.
        if !convert() {
            return;
        }
        assert!(
            hits.load(Ordering::SeqCst) > 0,
            "without Coxswain's settings LibreOffice fetches the links"
        );
        hits.store(0, Ordering::SeqCst);
        lock_profile(&profile).unwrap();
        assert!(convert());
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "with them it fetches nothing"
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_profile_folder_is_a_url_with_its_odd_letters_encoded() {
        assert_eq!(
            file_url(r"C:\Users\John Doe\AppData\Local\coxswain\p"),
            "file:///C:/Users/John%20Doe/AppData/Local/coxswain/p"
        );
        assert_eq!(file_url("/home/a#b%cø"), "file:///home/a%23b%25c%C3%B8");
    }

    /// A JPEG start with an EXIF block whose first directory has these tags.
    fn jpeg(tags: &[u16], big: bool) -> Vec<u8> {
        let (w16, w32): (fn(u16) -> [u8; 2], fn(u32) -> [u8; 4]) = if big {
            (u16::to_be_bytes, u32::to_be_bytes)
        } else {
            (u16::to_le_bytes, u32::to_le_bytes)
        };
        let mut tiff = if big { b"MM".to_vec() } else { b"II".to_vec() };
        tiff.extend(w16(42));
        tiff.extend(w32(8));
        tiff.extend(w16(tags.len() as u16));
        for t in tags {
            tiff.extend(w16(*t));
            tiff.extend([0u8; 10]);
        }
        [&[0xFF, 0xD8, 0xFF, 0xE1, 0, 0][..], b"Exif\0\0", &tiff].concat()
    }

    #[test]
    fn installed_programs_skip_camera_photos_only() {
        assert!(has_make(&jpeg(&[0x0100, 0x010F], false)[12..]));
        assert!(has_make(&jpeg(&[0x010F], true)[12..]));
        assert!(
            !has_make(&jpeg(&[0x0100, 0x0112], false)[12..]),
            "no Make: a screenshot or a scan"
        );
        assert!(
            !has_make(b"II*\0\xff\xff\xff\xff"),
            "a directory past the end"
        );
        assert!(!has_make(b""));
        let d = std::env::temp_dir().join(format!("coxswain-installed-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("photo.jpg"), jpeg(&[0x010F], false)).unwrap();
        std::fs::write(d.join("scan.jpg"), jpeg(&[0x0100], false)).unwrap();
        std::fs::write(d.join("shot.png"), b"\x89PNG").unwrap();
        assert!(camera_photo(&d.join("photo.jpg")));
        assert!(!camera_photo(&d.join("scan.jpg")) && !camera_photo(&d.join("shot.png")));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// With the programs installed (they are not on CI): a picture of words, a PDF that is only
    /// a picture of a page, and a Word 97 file. `magick` draws the picture.
    #[test]
    fn installed_programs_read_pictures_scans_and_old_office_files() {
        let (Some(magick), Some(fc), Some(_)) = (
            tools::which("magick"),
            tools::which("fc-match"),
            program("tesseract"),
        ) else {
            return;
        };
        // ImageMagick's own default font may lack the letters: a font of the system's.
        let font = String::from_utf8(
            std::process::Command::new(fc)
                .args(["-f", "%{file}", "sans"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let d =
            std::env::temp_dir().join(format!("coxswain-installed-read-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let draw = |out: &str| {
            let ok = std::process::Command::new(&magick)
                .args([
                    "-size",
                    "1400x300",
                    "xc:white",
                    "-font",
                    &font,
                    "-fill",
                    "black",
                    "-pointsize",
                    "64",
                    "-annotate",
                    "+40+160",
                    "Rocket launch window opens",
                ])
                .arg(d.join(out))
                .status()
                .unwrap();
            assert!(ok.success());
        };
        draw("shot.png");
        let text = picture(&d.join("shot.png"), u64::MAX).unwrap_or_default();
        assert!(
            text.contains("Rocket") && text.contains("window"),
            "{text:?}"
        );

        if program("pdftoppm").is_some() {
            draw("scan.pdf");
            assert_eq!(
                super::super::pdf::text(&d.join("scan.pdf"), u64::MAX),
                None,
                "a picture, no text of its own"
            );
            let text = super::super::text_of(&d.join("scan.pdf"), 1, u64::MAX).unwrap_or_default();
            assert!(text.contains("launch"), "{text:?}");
        }
        if program("soffice").is_some() {
            std::fs::write(d.join("memo.txt"), "Fuel budget for flight seven\n").unwrap();
            // A profile of the test's own, never the developer's.
            let s = std::process::Command::new(program("soffice").unwrap())
                .arg(format!(
                    "-env:UserInstallation={}",
                    file_url(&d.join("lo").to_string_lossy())
                ))
                .args(["--headless", "--convert-to", "doc", "--outdir"])
                .arg(&d)
                .arg(d.join("memo.txt"))
                .output()
                .unwrap();
            if s.status.success() && d.join("memo.doc").exists() {
                let text =
                    super::super::text_of(&d.join("memo.doc"), 1, u64::MAX).unwrap_or_default();
                assert!(text.contains("Fuel budget"), "{text:?}");
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}
