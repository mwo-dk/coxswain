//! Previews made by external tools (moved from the desktop app, #1382): LaTeX, Typst,
//! LibreOffice, Ghostscript, PlantUML, the diagram programs of Kroki's image (D2, ditaa, svgbob
//! …), pandoc, DuckDB, calibre, and ffmpeg and ImageMagick (`media`: a video's frame, a song's
//! waveform, HEIC, GIMP and RAW photos), GDAL's maps, OpenSCAD's and KiCad's pictures.
//!
//! Each tool runs either from a local install or from a container image (podman or docker),
//! chosen per kind of file (`preview_tools`, `[preview.tools]`) and by the engine the user picks
//! in the preview. Results go to the cache folder, keyed by the file's path, size, modification
//! time and the engine, so a file renders once and shows immediately afterwards. Both apps'
//! previews run them through `preview::converted`; the desktop app's thumbnails and Settings
//! through its own commands.
//!
//! Containers get no network, the file's folder read-only at /src and an empty /out. Every run
//! has the time cap `[preview] timeout` (at least 10 s), and a program's output read from its
//! standard output is cut at 50 MB.

use crate::config::PreviewConfig;
use crate::t;
use serde::Serialize;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

type Res<T> = Result<T, String>;

/// The media previews, and what each makes.
fn media_op(tool: &str) -> Option<crate::media::Op> {
    use crate::media::Op;
    Some(match tool {
        "ffmpeg" => Op::Frame,
        "waveform" => Op::Waveform,
        "heif" | "imagemagick" | "raw" => Op::Picture,
        // GDAL's map of geodata (`crate::geo`).
        "gdal" => Op::Map,
        "openscad" => Op::Model,
        "kicad" => Op::Board,
        "kicad_thumb" => Op::BoardThumb,
        _ => return None,
    })
}

/// How each diagram program of Kroki's image draws its kind (`export::kroki`).
use crate::export::kroki;

use crate::tools::{container_runtime as runtime, image_size, which};

#[derive(Serialize, Clone)]
pub struct Engine {
    /// `local:<program>` or `container:<runtime>`.
    pub id: String,
    pub label: String,
    pub available: bool,
    /// Why it is unavailable, or what a first run will do (pull an image).
    pub note: String,
    /// A container whose image is not pulled yet: never run it without a click.
    pub needs_pull: bool,
    /// The line that installs this program here, when it is not installed and one is known.
    pub install: Option<String>,
    /// A container's image and how much it downloads ("126 MB"), when known.
    pub image: Option<String>,
    pub size: Option<String>,
}

/// The ways `tool` can run here, in the order of preference; the first available one is the
/// default.
pub fn engines(cfg: &PreviewConfig, tool: &str) -> Vec<Engine> {
    use crate::preview_tools;
    #[cfg(test)]
    ENGINES_CALLS.with(|n| n.set(n.get() + 1));
    let pref = preview_tools::choice(cfg, tool);
    // Off for this kind (Settings → Previews → Preview tools): nothing runs.
    if pref == "off" {
        return vec![Engine { id: "off:".into(), label: t!("ptools.choice.off"), available: false, note: t!("ptools.off_note"), needs_pull: false, install: None, image: None, size: None }];
    }
    let install = preview_tools::find(tool).map(|t| t.install).filter(|i| !i.is_empty()).and_then(crate::tools::install);
    let mut local: Vec<Engine> = preview_tools::programs(tool)
        .iter()
        .map(|p| {
            let found = which(p);
            Engine { id: format!("local:{p}"), label: p.to_string(), available: found.is_some(), note: if found.is_some() { String::new() } else { t!("convert.not_installed", "program" => p) }, needs_pull: false, install: if found.is_some() { None } else { install.clone() }, image: None, size: None }
        })
        .collect();
    // Only show missing local programs when none is installed, to keep the buttons few, and
    // one button per actual program (`libreoffice` is usually a link to `soffice`).
    if local.iter().any(|e| e.available) {
        let mut seen = std::collections::HashSet::new();
        local.retain(|e| {
            e.available && e.id.strip_prefix("local:").and_then(which).and_then(|p| std::fs::canonicalize(p).ok()).is_some_and(|p| seen.insert(p))
        });
    } else {
        local.truncate(1);
    }
    let key = crate::images::key(tool);
    let image = cfg.images.get(key).cloned().unwrap_or_default();
    let container = match (runtime(cfg), image.is_empty()) {
        (_, true) => Engine { id: "container:".into(), label: t!("convert.container"), available: false, note: t!("convert.no_image", "tool" => key), needs_pull: false, install: None, image: None, size: None },
        (None, false) => Engine { id: "container:".into(), label: t!("convert.container"), available: false, note: crate::tools::no_runtime(), needs_pull: false, install: None, size: crate::images::download(&image), image: Some(image.clone()) },
        (Some((rt, path)), false) => {
            let pulled = image_size(&path, &image).is_some();
            let short = crate::images::short(&image).rsplit('/').next().unwrap_or(&image).to_string();
            Engine {
                id: format!("container:{rt}"),
                label: format!("{rt} {short}"),
                available: true,
                note: if pulled {
                    t!("convert.runs_offline", "image" => crate::images::short(&image))
                } else if let Some(size) = crate::images::download(&image) {
                    t!("convert.first_run_pulls_large", "image" => crate::images::short(&image), "size" => size)
                } else {
                    t!("convert.first_run_pulls", "image" => crate::images::short(&image))
                },
                needs_pull: !pulled,
                install: None,
                size: crate::images::download(&image),
                image: Some(image.clone()),
            }
        }
    };
    // ImageMagick runs in its container first, once its image is there (`media::how`).
    let pref = if pref == "auto" && key == crate::media::MAGICK && container.available && !container.needs_pull { "container" } else { pref };
    let mut out = if pref == "container" { vec![container.clone()] } else { vec![] };
    out.extend(local);
    if pref != "container" {
        out.push(container);
    }
    if pref == "local" {
        // Still listed, but a container is never the default when local is preferred.
        out.sort_by_key(|e| e.id.starts_with("container:"));
    }
    out
}
#[derive(Serialize, Debug, Clone)]
pub struct Converted {
    /// "pdf", "svg", "html" or "json".
    pub kind: &'static str,
    /// The result file (pdf, svg, html) in the cache.
    pub file: Option<PathBuf>,
    /// The result text (html, json).
    pub text: Option<String>,
    /// What went wrong, when a result came all the same (LaTeX builds past its errors).
    pub note: Option<String>,
    /// Which engine made it, when the one picked could not.
    pub instead: Option<String>,
    /// An e-book's title, authors and first chapter (`file` is its cover).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book: Option<Book>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Book {
    pub title: String,
    pub authors: String,
    /// The first chapter with real text, as XHTML body content. The UI sanitizes it.
    pub html: Option<String>,
    /// calibre's EPUB of the book, for its whole text.
    #[serde(skip)]
    pub epub: Option<PathBuf>,
}
/// Where the result for `path` goes; `main` is the document it builds (`latex::main_file`).
/// Looked up means shown: its date moves, so the cache keeps it (`spill::prune_previews`).
pub fn cache_dir(path: &Path, main: &Path, tool: &str, engine: &str) -> Res<PathBuf> {
    let dir = previews_dir()?.join(cache_name(path, main, tool, engine)?);
    crate::spill::used(&dir);
    Ok(dir)
}

/// The result `file` in `out` is there and whole: no run making it was cut short.
pub fn made(out: &Path, file: &Path) -> bool {
    file.is_file() && !crate::spill::half_made(out)
}

/// The name of `cache_dir`'s folder: a hash of the file as it is now and how it is made.
pub fn cache_name(path: &Path, main: &Path, tool: &str, engine: &str) -> Res<String> {
    // A file inside an archive (an old picture read from memory) is as new as its archive.
    let on = crate::archive::split(path).filter(|_| !path.exists()).map_or_else(|| path.to_path_buf(), |(a, _)| a);
    let meta = std::fs::metadata(on).map_err(|e| e.to_string())?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok(), tool, engine).hash(&mut h);
    // A chapter, a picture or the bibliography changed: that is a new document too.
    match tool {
        "latex" => latex::newest(main, latex::READ).hash(&mut h),
        "typst" => latex::newest(main, TYPST_READ).hash(&mut h),
        _ => {}
    }
    Ok(format!("{:016x}", h.finish()))
}

/// What each tool produces, and where.
pub fn output(tool: &str, path: &Path, out: &Path) -> (&'static str, PathBuf) {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    match tool {
        "latex" => ("pdf", out.join(path.with_extension("pdf").file_name().unwrap_or_default())),
        "libreoffice" | "typst" | "ghostscript" | "gxps" => ("pdf", out.join(format!("{stem}.pdf"))),
        "plantuml" => ("svg", out.join("diagram.svg")),
        t if kroki(t).is_some() => ("svg", out.join("diagram.svg")),
        "pandoc" => ("html", out.join("doc.html")),
        "gdal" => ("svg", out.join("map.svg")),
        "openscad" => ("svg", out.join("model.svg")),
        "kicad" => ("pdf", out.join("kicad.pdf")),
        "kicad_thumb" => ("svg", out.join("thumb.svg")),
        t if media_op(t).is_some() => ("png", out.join("out.png")),
        "calibre" => ("ebook", out.join("out.epub")),
        _ => ("json", out.join("tables.json")),
    }
}

/// Render `path` with `tool` using `engine` (an id from `engines`). With `cached_only`,
/// returns the earlier result if there is one and does nothing otherwise. A file only in the
/// cloud is not read (`cloud::unasked`).
pub fn convert(cfg: &PreviewConfig, path: &Path, tool: &str, engine: &str, cached_only: bool) -> Res<Option<Converted>> {
    if crate::cloud::unasked(path) {
        return Err(format!("{}: {}", path.display(), t!("cloud.online_only")));
    }
    // Its kind *Off* (an engine picked before it was turned off): nothing runs.
    if crate::preview_tools::off(cfg, tool) {
        return Err(t!("ptools.off_note"));
    }
    let r = convert_in(cfg, path, tool, engine, cached_only);
    note_used();
    r
}

fn convert_in(cfg: &PreviewConfig, path: &Path, tool: &str, engine: &str, cached_only: bool) -> Res<Option<Converted>> {

    // A chapter builds its document, not itself.
    let main = if tool == "latex" { latex::main_file(path) } else { path.to_path_buf() };
    let out = cache_dir(path, &main, tool, engine)?;
    let (kind, file) = output(tool, &main, &out);
    // What the build said is kept next to its result, so the next look says it too.
    let said = |what: &str| std::fs::read_to_string(out.join(what)).ok().filter(|s| !s.is_empty());
    // Shown means whole: a build's `.making` mark goes only here, so one that failed or was
    // cut short is made again next time.
    let done = |file: PathBuf| -> Res<Option<Converted>> {
        let (note, instead) = (said("note.txt"), said("instead.txt"));
        let shown = Some(match kind {
            "pdf" | "svg" | "png" => Converted { kind, file: Some(file), text: None, note, instead, book: None },
            #[cfg(feature = "ebooks")]
            "ebook" => {
                let p = crate::ebook::shown(&out).ok_or_else(|| t!("convert.no_result"))?;
                let html = crate::extract::book::first_chapter(&p.epub).and_then(|(_, html)| html);
                Converted { kind, file: p.cover, text: None, note, instead, book: Some(Book { title: p.title, authors: p.authors, html, epub: Some(p.epub) }) }
            }
            // pandoc's page keeps its file too: the desktop app's documents viewer is served it.
            _ => {
                let text = Some(std::fs::read_to_string(&file).map_err(|e| e.to_string())?);
                Converted { kind, file: (kind == "html").then_some(file), text, note, instead, book: None }
            }
        });
        crate::spill::whole(&out);
        Ok(shown)
    };
    if made(&out, &file) {
        return done(file);
    }
    if cached_only {
        return Ok(None);
    }
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    // Until it is shown whole (`done`): a build cut short or failed is made again.
    crate::spill::begin(&out);
    match run(cfg, tool, engine, &main, &out, &file) {
        Ok(()) if file.is_file() => done(file),
        // A document with an error still makes a PDF: shown, with the error above it.
        Err(e) if file.is_file() => {
            let _ = std::fs::write(out.join("note.txt"), failure(tool, &main, &out, &e));
            done(file)
        }
        Ok(()) => Err(failure(tool, &main, &out, &t!("convert.no_result"))),
        Err(e) => {
            let why = failure(tool, &main, &out, &e);
            // A LaTeX build that one engine cannot make, another often can (tectonic is
            // XeTeX only, a TeX Live container has everything): the others are tried, and
            // what they make is kept as this engine's result, so the next look finds it.
            if tool == "latex" {
                let first = engines(cfg, tool).into_iter().find(|x| x.id == engine).map_or(engine.to_string(), |x| x.label);
                for other in engines(cfg, tool).into_iter().filter(|x| x.available && !x.needs_pull && x.id != engine) {
                    let _ = std::fs::remove_dir_all(&out);
                    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                    crate::spill::begin(&out);
                    if run(cfg, tool, &other.id, &main, &out, &file).is_ok() || file.is_file() {
                        let said = why.lines().next().unwrap_or_default().to_string();
                        let _ = std::fs::write(out.join("instead.txt"), t!("convert.built_instead", "engine" => other.label, "failed" => first, "why" => said));
                        return done(file);
                    }
                }
            }
            Err(why)
        }
    }
}

/// The images previews ran in since they were last written into the state.
pub static USED: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

/// The images run in since the last call, written into the state: what *Remove images not used
/// for 90 days* goes by. The apps read the state again before they write it.
pub fn note_used() {
    // Once a day an image at most: the state file is written seldom, not after each thumbnail.
    static NOTED: Mutex<Option<std::collections::HashMap<String, u64>>> = Mutex::new(None);
    let used = std::mem::take(&mut *USED.lock().unwrap_or_else(|e| e.into_inner()));
    let now = crate::fs::now();
    let due: Vec<String> = {
        let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
        let noted = noted.get_or_insert_default();
        let due: Vec<String> = used.into_iter().filter(|i| noted.get(i).is_none_or(|t| now.saturating_sub(*t) >= 24 * 3600)).collect();
        for i in &due {
            noted.insert(i.clone(), now);
        }
        due
    };
    if due.is_empty() {
        return;
    }
    let _ = crate::state::AppState::edit(|st| due.iter().for_each(|i| crate::images::used(st, i, now)));
}

/// A diagram of an AsciiDoc document as SVG, drawn by its program, installed or in an image
/// already pulled (`export::diagram_svg`), and kept in the previews cache.
pub fn adoc_diagram(cfg: &PreviewConfig, kind: &str, text: &str) -> Res<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ("adoc-diagram", kind, text).hash(&mut h);
    let dir = previews_dir()?.join(format!("{:016x}", h.finish()));
    let svg = dir.join("diagram.svg");
    crate::spill::used(&dir);
    if !crate::spill::half_made(&dir)
        && let Ok(kept) = std::fs::read_to_string(&svg)
    {
        return Ok(kept);
    }
    let drawn = crate::export::diagram_svg(cfg, kind, text)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    crate::spill::begin(&dir);
    std::fs::write(&svg, &drawn).map_err(|e| e.to_string())?;
    crate::spill::whole(&dir);
    Ok(drawn)
}

/// The folder previews made so far are kept in.
pub fn previews_dir() -> Res<PathBuf> {
    Ok(crate::dirs::cache_dir().ok_or_else(|| t!("err.no_cache_folder"))?.join("coxswain").join("previews"))
}


/// The error, plus the telling part of a LaTeX log.
fn failure(tool: &str, path: &Path, out: &Path, err: &str) -> String {
    if tool != "latex" {
        return err.to_string();
    }
    let log = out.join(path.with_extension("log").file_name().unwrap_or_default());
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    match lines.iter().position(|l| l.starts_with('!')) {
        Some(i) => lines[i..(i + 6).min(lines.len())].join("\n"),
        // No log (tectonic keeps none): what the program said, without its warnings, which
        // come first and are seldom why it stopped.
        None => {
            let said: Vec<&str> = err.lines().filter(|l| !l.starts_with("warning:") && !l.starts_with("note:") && !l.trim().is_empty()).collect();
            if said.is_empty() { err.to_string() } else { said.join("\n") }
        }
    }
}

/// LibreOffice allows one conversion per profile at a time.
static LIBREOFFICE: Mutex<()> = Mutex::new(());

fn run(cfg: &PreviewConfig, tool: &str, engine: &str, path: &Path, out: &Path, file: &Path) -> Res<()> {
    let first = build(cfg, tool, engine, path, out, file, None);
    // pdfLaTeX was picked, and a package the document loads needs XeTeX: once more with that.
    if tool == "latex" && first.is_err() && !file.is_file() && latex::engine_flag(path) == "-pdf" {
        let log = out.join(path.with_extension("log").file_name().unwrap_or_default());
        if std::fs::read_to_string(log).is_ok_and(|l| l.contains("requires either XeTeX or") || l.contains("requires either XeTeX or LuaTeX")) {
            let _ = std::fs::remove_dir_all(out);
            std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
            return build(cfg, tool, engine, path, out, file, Some("-pdfxe"));
        }
    }
    first
}

/// One run of `tool` on `path`, the document (for LaTeX its main file, not a chapter).
/// `flag`: latexmk's engine, when not the document's own.
fn build(cfg: &PreviewConfig, tool: &str, engine: &str, path: &Path, out: &Path, file: &Path, flag: Option<&'static str>) -> Res<()> {
    let dir = path.parent().ok_or_else(|| t!("err.no_folder"))?;
    let name = path.file_name().ok_or_else(|| t!("err.no_file_name"))?.to_string_lossy().into_owned();
    // The document as a path, never a bare name: TeX tools read a name starting with `-` as an
    // option, and latexmk runs `-pdflatex=COMMAND` through the shell.
    let doc = crate::tools::with_path("./", Path::new(path.file_name().unwrap_or_default()));
    // latexmk hands the name to the shell in double quotes: a name with `$`, a backquote and the
    // like is built by the engine itself, which uses no shell.
    let plain = latex::shell_safe(&name);
    let timeout = Duration::from_secs(cfg.timeout.max(10));
    let (kind, which_one) = engine.split_once(':').ok_or_else(|| t!("convert.unknown_engine"))?;
    if let Some(op) = media_op(tool) {
        let how = media_how(cfg, tool, kind, which_one)?;
        if let crate::media::How::Container { image, .. } = &how {
            USED.lock().unwrap().insert(image.clone());
        }
        return crate::media::preview(&how, &op, path, file, timeout);
    }

    if kind == "container" {
        let (rt, rt_path) = runtime(cfg).ok_or_else(crate::tools::no_runtime)?;
        if rt != which_one {
            return Err(t!("convert.not_available", "program" => which_one));
        }
        let key = crate::images::key(tool);
        let image = cfg.images.get(key).filter(|i| !i.is_empty()).ok_or_else(|| t!("convert.no_container_image", "tool" => key))?;
        if image_size(&rt_path, image).is_none() {
            crate::images::pulls::in_job(&rt_path, image, &std::sync::atomic::AtomicBool::new(false))?;
        }
        USED.lock().unwrap().insert(image.clone());
        #[cfg(not(feature = "ebooks"))]
        if tool == crate::ebook::TOOL {
            return Err(crate::modules::not_built("ebooks"));
        }
        #[cfg(feature = "ebooks")]
        if tool == crate::ebook::TOOL {
            let how = crate::ebook::How::Container { rt, path: rt_path, image: image.clone() };
            return crate::ebook::preview(&how, path, out, timeout, &mut |_| {}).map(drop);
        }
        let container_name = crate::images::name("preview");
        // LaTeX and Typst see their whole project, so `../figures/plot.pdf` is found; the rest only their folder.
        let mount = match tool {
            "latex" => latex::project(path),
            "typst" => typst_root(path),
            _ => dir.to_path_buf(),
        };
        let workdir = Path::new("/src").join(dir.strip_prefix(&mount).unwrap_or(Path::new("")));
        let at = |p: &Path| Path::new("/src").join(p.strip_prefix(&mount).unwrap_or(p)).to_string_lossy().replace('\\', "/");
        // These get the text piped in; the others are given the file's name.
        if !matches!(tool, "plantuml" | "pandoc") && kroki(tool).is_none() {
            crate::images::exact(path)?;
        }
        let doc = format!("./{name}");
        let mut c = crate::images::sealed(rt, &rt_path, &container_name, &mount, Some(out))?;
        c.arg("-w").arg(workdir.to_string_lossy().replace('\\', "/"));
        let stdin = match tool {
            "latex" if plain => {
                c.args([image.as_str(), "latexmk", flag.unwrap_or_else(|| latex::engine_flag(path)), "-interaction=nonstopmode", "-norc", "-outdir=/out", &doc]);
                None
            }
            "latex" => {
                c.args([image.as_str(), latex::engine(flag.unwrap_or_else(|| latex::engine_flag(path))), "-interaction=nonstopmode", "-halt-on-error", "-output-directory=/out", &doc]);
                None
            }
            "typst" => {
                let pdf = format!("/out/{}", file.file_name().unwrap_or_default().to_string_lossy());
                c.args([image.as_str(), "compile", "--root", "/src", &at(path), &pdf]);
                None
            }
            "libreoffice" => {
                // A profile in the container's /tmp, the one place it can write besides /out.
                c.args([image.as_str(), "soffice", "-env:UserInstallation=file:///tmp/lo", "--headless", "--convert-to", "pdf", "--outdir", "/out", &format!("/src/{name}")]);
                None
            }
            "ghostscript" => {
                let pdf = format!("-sOutputFile=/out/{}", file.file_name().unwrap_or_default().to_string_lossy());
                c.args(["--entrypoint", "gs", image.as_str()]).args(ghostscript(path)).args([&pdf, &format!("/src/{name}")]);
                None
            }
            "gxps" => {
                let pdf = format!("-sOutputFile=/out/{}", file.file_name().unwrap_or_default().to_string_lossy());
                c.args(["--entrypoint", "gxps", image.as_str()]).args(ghostscript(Path::new("x.xps"))).args([&pdf, &format!("/src/{name}")]);
                None
            }
            // The official images' entry points are the tools themselves.
            "plantuml" => {
                c.args(["-e", "PLANTUML_SECURITY_PROFILE=ALLOWLIST", "-e", "JAVA_TOOL_OPTIONS=-Dplantuml.allowlist.path=/src", image, "-tsvg", "-pipe"]);
                Some(path)
            }
            "pandoc" => {
                c.args([image, "--sandbox", "-f", "rst", "-t", "html5"]);
                Some(path)
            }
            t if kroki(t).is_some() => {
                let argv = kroki(t).unwrap_or_default();
                c.args(["--entrypoint", argv[0], image.as_str()]).args(&argv[1..]);
                Some(path)
            }
            _ => {
                c.args([image.as_str(), "-readonly", "-json", &format!("/src/{name}"), "-c", DUCKDB_SQL]);
                return capture(c, None, timeout, file, Some((&rt_path, &container_name)));
            }
        };
        return if stdin.is_some() { capture(c, stdin, timeout, file, Some((&rt_path, &container_name))) } else { wait(c, timeout, Some((&rt_path, &container_name))) };
    }

    // Only a program of this tool's own list: the page names it, and a name outside the list
    // would run whatever is on the PATH under that name.
    if !crate::preview_tools::programs(tool).contains(&which_one) {
        return Err(t!("convert.unknown_engine"));
    }
    let program = which(which_one).ok_or_else(|| t!("convert.not_installed", "program" => which_one))?;
    let mut c = crate::tools::command(&program);
    c.current_dir(dir);
    match (tool, which_one) {
        ("latex", "latexmk") if plain => {
            // No -halt-on-error: past a first error LaTeX usually still makes the PDF.
            c.args([flag.unwrap_or_else(|| latex::engine_flag(path)), "-interaction=nonstopmode"]).arg(crate::tools::with_path("-outdir=", out));
            latex::own_rc(&mut c);
            c.arg(&doc);
        }
        // Its cache, when this run makes it, is Coxswain's doing: Disk use lists it.
        ("latex", "tectonic") => {
            c.arg("--outdir").arg(out).arg(&doc);
            let absent = crate::disk::absent(&crate::disk::TECTONIC);
            let done = wait(c, timeout, None);
            crate::disk::note_made(&absent);
            return done;
        }
        ("latex", _) => {
            // A document that asks for XeLaTeX or LuaLaTeX gets it when TeX Live has it; latexmk
            // with a name it would hand to the shell gets the engine itself.
            let engine = latex::engine(flag.unwrap_or_else(|| latex::engine_flag(path)));
            let wanted = which(engine).or_else(|| if which_one == "latexmk" { which("pdflatex") } else { None });
            if let Some(other) = wanted {
                c = crate::tools::command(&other);
                c.current_dir(dir);
            } else if which_one == "latexmk" {
                return Err(t!("convert.not_installed", "program" => engine));
            }
            c.args(["-interaction=nonstopmode", "-halt-on-error"]).arg(crate::tools::with_path("-output-directory=", out)).arg(&doc);
        }
        ("libreoffice", _) => {
            // Its own profile, so a running LibreOffice does not swallow the conversion, with
            // macros and link updates off. It reads a path as text: one that is none would open
            // the file whose name it is shown as.
            for p in [path, out] {
                crate::images::text(p)?;
            }
            let url = crate::extract::installed::libreoffice_profile("libreoffice-profile")?;
            c.arg(format!("-env:UserInstallation={url}")).args(["--headless", "--convert-to", "pdf", "--outdir"]).arg(out).arg(path);
            let _one = LIBREOFFICE.lock().map_err(|e| e.to_string())?;
            return wait(c, timeout, None);
        }
        ("plantuml", _) => {
            // A diagram may include files from its own folder, and nothing from the web.
            let java = plantuml_java_options(std::env::var("JAVA_TOOL_OPTIONS").ok(), dir).ok_or_else(|| t!("convert.not_available", "program" => which_one))?;
            c.env("PLANTUML_SECURITY_PROFILE", "ALLOWLIST").env("JAVA_TOOL_OPTIONS", java);
            c.args(["-tsvg", "-pipe"]);
            return capture(c, Some(path), timeout, file, None);
        }
        #[cfg(not(feature = "ebooks"))]
        ("calibre", _) => return Err(crate::modules::not_built("ebooks")),
        #[cfg(feature = "ebooks")]
        ("calibre", _) => {
            let how = crate::ebook::How::Local { convert: program, meta: which("ebook-meta") };
            return crate::ebook::preview(&how, path, out, timeout, &mut |_| {}).map(drop);
        }
        // Its package cache, when this run makes it, is Coxswain's doing: Disk use lists it.
        ("typst", _) => {
            c.arg("compile").arg("--root").arg(typst_root(path)).arg(path).arg(file);
            let absent = crate::disk::absent(&crate::disk::TYPST);
            let done = wait(c, timeout, None);
            crate::disk::note_made(&absent);
            return done;
        }
        ("ghostscript" | "gxps", _) => {
            c.args(ghostscript(path)).arg(crate::tools::with_path("-sOutputFile=", file)).arg(path);
        }
        (t, _) if kroki(t).is_some() => {
            c.args(installed_kroki_args(t));
            return capture(c, Some(path), timeout, file, None);
        }
        ("pandoc", _) => {
            // --sandbox: no includes of files and nothing from the web.
            c.args(["--sandbox", "-f", "rst", "-t", "html5"]);
            return capture(c, Some(path), timeout, file, None);
        }
        _ => {
            c.args(["-readonly", "-json"]).arg(path).args(["-c", DUCKDB_SQL]);
            return capture(c, None, timeout, file, None);
        }
    }
    wait(c, timeout, None)
}

/// An installed program's arguments for one of Kroki's kinds. d2 bundles by default: it fetches
/// every icon and picture a diagram names from the web; the preview fetches none.
fn installed_kroki_args(kind: &str) -> Vec<&'static str> {
    let own: &[&str] = if kind == "d2" { &["--bundle=false"] } else { &[] };
    own.iter().chain(&kroki(kind).unwrap_or_default()[1..]).copied().collect()
}

/// The installed PlantUML's `JAVA_TOOL_OPTIONS`: the user's own, then the allowlist of the
/// diagram's folder in double quotes. The JVM has no escape inside quotes, so a folder whose name
/// holds a `"` (or a control character) would add options of its own (a `-javaagent:` from that
/// folder): `None`, and the installed program is not run there. A path-list separator (`:`, `;`
/// on Windows) would allow a second folder the name chooses, since PlantUML splits the allowlist
/// on it: such a folder gets no allowlist, so the diagram is drawn but includes nothing. So does
/// one whose path is no valid text: as text it would allow another folder.
fn plantuml_java_options(user: Option<String>, dir: &Path) -> Option<String> {
    // Not `env::join_paths`: on Windows it quotes a `;` instead of refusing it.
    let separator = if cfg!(windows) { ';' } else { ':' };
    let shown = dir.to_string_lossy();
    if shown.chars().any(|ch| ch == '"' || ch.is_control()) {
        return None;
    }
    let allow = dir.to_str().filter(|d| !d.contains(separator)).map(|d| format!("-Dplantuml.allowlist.path=\"{d}\""));
    Some(user.into_iter().chain(allow).collect::<Vec<_>>().join(" "))
}

/// How a media preview runs with the engine `kind:which_one` (`local:magick`,
/// `container:podman`): only a program of the tool's own list, or the runtime set.
fn media_how(cfg: &PreviewConfig, tool: &str, kind: &str, which_one: &str) -> Res<crate::media::How> {
    use crate::media::{How, Program};
    let key = crate::images::key(tool);
    if kind == "container" {
        let (rt, path) = runtime(cfg).ok_or_else(crate::tools::no_runtime)?;
        if rt != which_one {
            return Err(t!("convert.not_available", "program" => which_one));
        }
        let image = cfg.images.get(key).filter(|i| !i.is_empty()).ok_or_else(|| t!("convert.no_container_image", "tool" => key))?;
        let program = Program::ALL.into_iter().find(|p| p.tool() == key).unwrap_or(Program::Magick);
        return Ok(How::Container { program, rt, path, image: image.clone() });
    }
    if !crate::preview_tools::programs(tool).contains(&which_one) {
        return Err(t!("convert.unknown_engine"));
    }
    let path = which(which_one).ok_or_else(|| t!("convert.not_installed", "program" => which_one))?;
    let program = match which_one {
        "ffmpeg" => Program::Ffmpeg,
        "gdalinfo" => Program::Gdal,
        "openscad" => Program::Openscad,
        "kicad-cli" => Program::Kicad,
        _ => Program::Magick,
    };
    Ok(How::Local { program, path })
}

/// Ghostscript's options for a PostScript file into a PDF. `-dSAFER` above all: PostScript is a
/// programming language, and without it a file could read and write files of yours.
fn ghostscript(path: &Path) -> Vec<&'static str> {
    let mut v = vec!["-dSAFER", "-dBATCH", "-dNOPAUSE", "-dQUIET", "-sDEVICE=pdfwrite"];
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("eps")) {
        // A picture: the page is its bounding box, not a sheet of A4 around it.
        v.push("-dEPSCrop");
    }
    v
}

/// What a Typst build reads, for when its preview is made again: sources, data and pictures.
// ponytail: by extension, under the document's folder (as for LaTeX); `../` files and other
// kinds are not watched, Build again picks them up.
const TYPST_READ: &[&str] = &["typ", "bib", "yml", "yaml", "toml", "json", "csv", "xml", "txt", "png", "jpg", "jpeg", "gif", "svg", "webp", "pdf", "otf", "ttf"];

/// What a Typst document may read (`--root`): the git repository it is in, else its folder.
fn typst_root(path: &Path) -> PathBuf {
    let dir = path.parent().unwrap_or(Path::new("."));
    dir.ancestors().find(|d| d.join(".git").exists()).unwrap_or(dir).to_path_buf()
}

const DUCKDB_SQL: &str = "SELECT schema_name, table_name, estimated_size AS rows, column_count AS columns FROM duckdb_tables() ORDER BY 1, 2";
/// What a LaTeX editor works out before building: which file is the document, which folder
/// is the project, and which engine it asks for.
mod latex {
    use std::path::{Path, PathBuf};

    fn head(path: &Path) -> String {
        start(path, 64 * 1024)
    }

    /// The first `max` bytes of a file, as text: a file in Latin-1, or one cut in the middle of
    /// a character, keeps the rest of its text.
    fn start(path: &Path, max: u64) -> String {
        use std::io::Read;
        let mut b = vec![];
        if let Ok(f) = std::fs::File::open(path) {
            let _ = f.take(max).read_to_end(&mut b);
        }
        String::from_utf8_lossy(&b).into_owned()
    }

    /// `% !TEX key = value` in the first lines, as TeXShop, TeXstudio and LaTeX Workshop read it.
    fn magic(text: &str, key: &str) -> Option<String> {
        text.lines().take(20).find_map(|l| {
            let l = l.trim_start().strip_prefix('%')?.trim_start();
            let l = l.strip_prefix("!TEX").or_else(|| l.strip_prefix("!TeX"))?.trim_start();
            let (k, v) = l.split_once('=')?;
            (k.trim().eq_ignore_ascii_case(key) || k.trim().eq_ignore_ascii_case(&format!("TS-{key}"))).then(|| v.trim().to_string())
        })
    }

    /// Whether latexmk can be given this file name: it puts it in double quotes on a shell line.
    pub fn shell_safe(name: &str) -> bool {
        !name.chars().any(|c| c.is_control() || "$`\"\\'%;&|<>*?!#~{}".contains(c))
    }

    /// The engine latexmk's flag stands for.
    pub fn engine(flag: &str) -> &'static str {
        match flag {
            "-pdfxe" => "xelatex",
            "-pdflua" => "lualatex",
            _ => "pdflatex",
        }
    }

    /// The document `path` belongs to: itself, the file its `% !TEX root` names, or for a
    /// file without `\documentclass` the document nearby that includes it.
    pub fn main_file(path: &Path) -> PathBuf {
        let text = head(path);
        let dir = path.parent().unwrap_or(Path::new("."));
        // Only a root inside the project: `% !TEX root = /etc/x` or `../../..` builds nothing there.
        if let Some(root) = magic(&text, "root") {
            let within = std::fs::canonicalize(project(path));
            if let (Ok(p), Ok(within)) = (std::fs::canonicalize(dir.join(root)), within)
                && p.is_file()
                && p.starts_with(&within)
                && p.extension().is_some_and(|x| x == "tex" || x == "ltx")
            {
                return p;
            }
        }
        if text.contains("\\documentclass") {
            return path.to_path_buf();
        }
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // ponytail: its folder and two above, not the whole tree; `% !TEX root` covers the rest.
        dir.ancestors()
            .take(3)
            .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "tex" || x == "ltx") && p != path)
            .find(|p| {
                let t = start(p, 4 << 20);
                t.contains("\\documentclass") && t.contains(&stem)
            })
            .unwrap_or_else(|| path.to_path_buf())
    }

    /// The folder a build has to see: the git repository `main` is in, else as far up as the
    /// document's `../` paths reach (three folders at most, never the home folder or above).
    pub fn project(main: &Path) -> PathBuf {
        let dir = main.parent().unwrap_or(Path::new("."));
        if let Some(repo) = dir.ancestors().find(|d| d.join(".git").exists()) {
            return repo.to_path_buf();
        }
        let text = start(main, 4 << 20);
        let depth = text.split(|c: char| c == '{' || c == ',' || c.is_whitespace()).map(|arg| arg.matches("../").count()).max().unwrap_or(0).min(3);
        let home = crate::dirs::home_dir();
        dir.ancestors().take(depth + 1).take_while(|d| d.parent().is_some() && Some(*d) != home.as_deref()).last().unwrap_or(dir).to_path_buf()
    }

    /// What a build reads: sources, styles, bibliographies, pictures and data for plots.
    // ponytail: by extension; a document that inputs another kind is rebuilt with Build.
    pub const READ: &[&str] = &["tex", "ltx", "sty", "cls", "clo", "def", "cfg", "dtx", "bib", "bst", "bbx", "cbx", "png", "jpg", "jpeg", "pdf", "eps", "svg", "tikz", "pgf", "csv", "dat"];

    /// When anything a build reads in the document's folder last changed. Other files there
    /// (a database a preview opened, an editor's backup) are not part of it: with them, the
    /// preview was made again every time.
    pub fn newest(main: &Path, read: &[&str]) -> Option<std::time::SystemTime> {
        // ponytail: the document's folder and below, 5000 files at most; pictures in `../figures`
        // are not watched, press Build again after changing the opened file for those.
        let mut stack = vec![main.parent()?.to_path_buf()];
        let (mut newest, mut seen) = (None, 0);
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let (p, Ok(m)) = (e.path(), e.metadata()) else { continue };
                if e.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                seen += 1;
                if seen > 5000 {
                    return newest;
                }
                if m.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| read.iter().any(|r| x.eq_ignore_ascii_case(r))) {
                    newest = newest.max(m.modified().ok());
                }
            }
        }
        newest
    }

    /// latexmk reads a `latexmkrc` in the document's folder, which is Perl: a downloaded
    /// project could run anything while it is looked at. Only the user's own rc files count.
    pub fn own_rc(c: &mut std::process::Command) {
        c.arg("-norc");
        let home = crate::dirs::home_dir().unwrap_or_default();
        for rc in [home.join(".latexmkrc"), home.join("latexmkrc"), home.join(".config/latexmk/latexmkrc")] {
            if rc.is_file() {
                c.arg("-r").arg(rc);
            }
        }
    }

    /// latexmk's flag for `% !TEX program = xelatex` and friends; without one, the engine the
    /// packages ask for (fontspec: XeLaTeX, luacode: LuaLaTeX), in the document or in the style
    /// and class files next to it; pdfLaTeX otherwise.
    pub fn engine_flag(main: &Path) -> &'static str {
        let program = magic(&head(main), "program").unwrap_or_else(|| guess(main)).to_lowercase();
        match program.as_str() {
            "xelatex" => "-pdfxe",
            "lualatex" => "-pdflua",
            _ => "-pdf",
        }
    }

    /// "lualatex", "xelatex" or "" by the packages loaded.
    fn guess(main: &Path) -> String {
        let dir = main.parent().unwrap_or(Path::new("."));
        let own: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "sty" || e == "cls")).take(20).collect();
        // Without comments: `% \usepackage{fontspec}` asks for nothing. A file that asks which
        // engine runs (`\ifxetex`, `iftex`) works with each and tells nothing either.
        let uncommented = |t: String| t.lines().map(|l| l.split('%').next().unwrap_or("")).collect::<Vec<_>>().join("\n");
        let branches = |t: &str| ["\\ifxetex", "\\ifluatex", "\\ifpdftex", "\\iftutex", "{iftex}", "{ifxetex}", "{ifluatex}"].iter().any(|w| t.to_lowercase().contains(w));
        let text: String = [main.to_path_buf()].iter().chain(&own).map(|p| uncommented(head(p))).filter(|t| !branches(t)).collect::<Vec<_>>().join("\n");
        let any = |words: &[&str]| words.iter().any(|w| text.contains(w));
        if any(&["luacode", "luatexja", "luaotfload", "\\directlua", "luatexbase"]) {
            "lualatex".into()
        } else if any(&["fontspec", "unicode-math", "polyglossia", "xeCJK", "xltxtra", "mathspec", "\\setmainfont"]) {
            "xelatex".into()
        } else {
            String::new()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn latex_errors_say_why_it_stopped() {
            let d = std::env::temp_dir().join(format!("coxswain-latex-why-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            let main = d.join("main.tex");
            std::fs::write(&main, "\\documentclass{book}\n").unwrap();
            let said = "warning: accessing absolute path `/usr/share/fonts/a.ttf`; build may not be reproducible\nnote: downloading x\ncalled `Result::unwrap()` on an `Err` value: NulError";
            assert_eq!(super::super::failure("latex", &main, &d, said), "called `Result::unwrap()` on an `Err` value: NulError", "tectonic keeps no log: its warnings are not why");
            std::fs::write(d.join("main.log"), "This is XeTeX\n! Undefined control sequence.\nl.3 \\foo\n").unwrap();
            assert!(super::super::failure("latex", &main, &d, said).starts_with("! Undefined control sequence."));
            std::fs::remove_dir_all(d).unwrap();
        }

        #[test]
        fn latex_finds_the_document_the_project_and_the_engine() {
            let d = std::env::temp_dir().join(format!("coxswain-latex-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("paper/chapters")).unwrap();
            std::fs::create_dir_all(d.join("figures")).unwrap();
            let main = d.join("paper/main.tex");
            std::fs::write(&main, "% !TEX program = xelatex\n\\documentclass{article}\n\\begin{document}\n\\includegraphics{../figures/plot}\n\\input{chapters/intro}\n\\end{document}\n").unwrap();
            std::fs::write(d.join("paper/chapters/intro.tex"), "\\section{Intro}\n").unwrap();
            std::fs::write(d.join("paper/chapters/method.tex"), "%!TEX root = ../main.tex\n\\section{Method}\n").unwrap();

            assert_eq!(main_file(&main), main);
            // A document of its own in Latin-1 (its name in main.tex too): not taken for a part.
            let latin = d.join("paper/plot.tex");
            std::fs::write(&latin, [&b"% K\xf8benhavn\n"[..], b"\\documentclass{article}\n"].concat()).unwrap();
            assert_eq!(main_file(&latin), latin);
            assert_eq!(main_file(&d.join("paper/chapters/intro.tex")), main, "found by who includes it");
            assert_eq!(main_file(&d.join("paper/chapters/method.tex")), std::fs::canonicalize(&main).unwrap(), "found by its magic comment");
            let outside = std::env::temp_dir().join(format!("coxswain-latex-outside-{}.tex", std::process::id()));
            std::fs::write(&outside, "\\documentclass{article}\n").unwrap();
            std::fs::write(d.join("paper/chapters/evil.tex"), format!("%!TEX root = {}\n", outside.display())).unwrap();
            assert_eq!(main_file(&d.join("paper/chapters/evil.tex")), d.join("paper/chapters/evil.tex"), "a root outside the project is not taken");
            std::fs::remove_file(&outside).unwrap();
            assert_eq!(project(&main), d, "one `../` up");
            assert!(shell_safe("Kapitel 2 (udkast).tex"));
            for bad in ["$(id).tex", "`id`.tex", "a\"b.tex", "a\\b.tex", "50%.tex"] {
                assert!(!shell_safe(bad), "{bad}");
            }
            assert_eq!(engine_flag(&main), "-pdfxe");
            assert_eq!(engine_flag(&d.join("paper/chapters/intro.tex")), "-pdf");
            // No magic comment: the packages tell, also from the document's own style file.
            std::fs::create_dir_all(d.join("book")).unwrap();
            std::fs::write(d.join("book/main.tex"), "\\documentclass{book}\n% \\usepackage{luacode}\n\\usepackage{mybook}\n").unwrap();
            std::fs::write(d.join("book/mybook.sty"), "\\RequirePackage{fontspec}\n\\setmainfont{Libertinus Serif}\n").unwrap();
            assert_eq!(engine_flag(&d.join("book/main.tex")), "-pdfxe", "fontspec in mybook.sty; luacode only in a comment");
            std::fs::write(d.join("book/mybook.cls"), "\\RequirePackage{iftex}\n\\ifXeTeX\\RequirePackage{fontspec}\\fi\n").unwrap();
            std::fs::write(d.join("book/mybook.sty"), "").unwrap();
            assert_eq!(engine_flag(&d.join("book/main.tex")), "-pdf", "a class that works with each engine asks for none");
            std::fs::write(d.join("book/mybook.sty"), "\\usepackage{luacode}\n").unwrap();
            assert_eq!(engine_flag(&d.join("book/main.tex")), "-pdflua");
            std::fs::remove_file(d.join("book/mybook.sty")).unwrap();
            assert_eq!(engine_flag(&d.join("book/main.tex")), "-pdf");
            let before = newest(&main, READ).unwrap();
            let later = before + std::time::Duration::from_secs(60);
            std::fs::File::options().write(true).open(d.join("paper/chapters/intro.tex")).unwrap().set_modified(later).unwrap();
            assert_eq!(newest(&main, READ), Some(later), "a chapter changed");
            std::fs::write(d.join("paper/data.db-shm"), "").unwrap();
            std::fs::File::options().write(true).open(d.join("paper/data.db-shm")).unwrap().set_modified(later + std::time::Duration::from_secs(60)).unwrap();
            assert_eq!(newest(&main, READ), Some(later), "a file the build does not read changes nothing");

            std::fs::create_dir_all(d.join(".git")).unwrap();
            assert_eq!(project(&d.join("paper/chapters/intro.tex")), d, "the repository");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// Run to completion within `timeout`; on timeout kill it (and its container).
fn wait(c: Command, timeout: Duration, container: Option<(&Path, &str)>) -> Res<()> {
    let f = finish(crate::tools::Run::hosted(c).tail_err(), timeout, container)?;
    let status = f.status().expect("ended by itself");
    if status.success() { Ok(()) } else { Err(last_lines(&String::from_utf8_lossy(&f.err), 12).unwrap_or_else(|| t!("convert.failed", "status" => status))) }
}

/// Run with `input` on stdin and its stdout saved as `file`.
fn capture(c: Command, input: Option<&Path>, timeout: Duration, file: &Path, container: Option<(&Path, &str)>) -> Res<()> {
    let mut run = crate::tools::Run::hosted(c).keep(50 << 20).tail_err();
    // The file itself is the program's input: opened before anything starts, never in memory.
    if let Some(p) = input {
        run = run.stdin(std::fs::File::open(p).map_err(|e| e.to_string())?);
    }
    let f = finish(run, timeout, container)?;
    let status = f.status().expect("ended by itself");
    if status.success() && f.more {
        return Err(t!("render.too_large"));
    }
    if !status.success() || f.out.is_empty() {
        return Err(last_lines(&String::from_utf8_lossy(&f.err), 12).unwrap_or_else(|| t!("convert.failed", "status" => status)));
    }
    std::fs::write(file, f.out).map_err(|e| e.to_string())
}

/// `run` within `timeout`, its container (named `container`) ended with it when it runs past.
fn finish(mut run: crate::tools::Run, timeout: Duration, container: Option<(&Path, &str)>) -> Res<crate::tools::Finished> {
    run = run.within(timeout);
    if let Some((rt, name)) = container {
        run = run.container(rt, name);
    }
    let f = run.run().map_err(|e| e.to_string())?;
    match f.end {
        crate::tools::End::Exited(_) => Ok(f),
        _ => {
            crate::tools::note_too_long();
            Err(t!("convert.timed_out", "seconds" => timeout.as_secs()))
        }
    }
}

/// The last `n` lines of `s` that are not blank.
pub fn last_lines(s: &str, n: usize) -> Option<String> {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    (!lines.is_empty()).then(|| lines[lines.len().saturating_sub(n)..].join("\n"))
}

#[cfg(test)]
thread_local! {
    /// How many times this thread called `engines`.
    static ENGINES_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The engines `thumbnail` chose, by tool (`None`: none runs without a pull), for this config
/// and as long as no image was pulled or removed (`images::changes`). `engines` asks the
/// runtime whether the image is there, a process for every tile of a grid otherwise.
struct Chosen {
    changes: u64,
    cfg: Option<PreviewConfig>,
    /// The engine, and when it was chosen: a `None` is believed `NONE_KEPT` only, so a runtime
    /// or program that comes later (a podman machine starting, ffmpeg installed) is seen.
    by_tool: std::collections::BTreeMap<String, (Option<String>, std::time::Instant)>,
}

const NONE_KEPT: std::time::Duration = std::time::Duration::from_secs(60);

static CHOSEN: Mutex<Chosen> = Mutex::new(Chosen { changes: 0, cfg: None, by_tool: std::collections::BTreeMap::new() });

/// The first engine that runs `tool` without a pull, from `CHOSEN` when it is still good.
fn thumbnail_engine(cfg: &PreviewConfig, tool: &str) -> Option<String> {
    {
        let kept = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
        if kept.changes == crate::images::changes()
            && kept.cfg.as_ref() == Some(cfg)
            && let Some((id, at)) = kept.by_tool.get(tool)
            && (id.is_some() || at.elapsed() < NONE_KEPT)
        {
            return id.clone();
        }
    }
    fresh_engine(cfg, tool)
}

/// `thumbnail_engine` asked of the runtime now, and kept.
fn fresh_engine(cfg: &PreviewConfig, tool: &str) -> Option<String> {
    let changes = crate::images::changes();
    let id = engines(cfg, tool).into_iter().find(|e| e.available && !e.needs_pull).map(|e| e.id);
    let mut kept = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    if kept.changes != changes || kept.cfg.as_ref() != Some(cfg) {
        // Kept under the changes counted before `engines` looked: a pull meanwhile is seen
        // next time.
        *kept = Chosen { changes, cfg: Some(cfg.clone()), by_tool: std::collections::BTreeMap::new() };
    }
    kept.by_tool.insert(tool.to_string(), (id.clone(), std::time::Instant::now()));
    id
}

/// A media preview made without asking (`tool` as in `preview_tools::KINDS`): with the first
/// engine that runs without a pull, else none; the preview's own picture when that was made
/// with it. For the thumbnails, a video's poster and a song's waveform beside its player. One at
/// a time.
pub fn thumbnail(cfg: &PreviewConfig, path: &Path, tool: &str) -> Res<Option<PathBuf>> {
    thumbnail_while(cfg, path, tool, &|| true)
}

/// What `thumbnail_while` says of a thumbnail no longer `wanted` when its turn came: none made,
/// to be asked for again when it is.
pub const SUPERSEDED: &str = "superseded";

/// `thumbnail`, made only if still `wanted` once its turn comes (a tile scrolled out of view
/// meanwhile is not): else `SUPERSEDED`, and no program started.
pub fn thumbnail_while(cfg: &PreviewConfig, path: &Path, tool: &str, wanted: &dyn Fn() -> bool) -> Res<Option<PathBuf>> {
    static ONE: Mutex<()> = Mutex::new(());
    if media_op(tool).is_none() || crate::cloud::unasked(path) {
        return Ok(None);
    }
    // The engine kept serves only to find what it made already: one is made only with an
    // engine asked afresh, so an image removed outside Coxswain since is never pulled by a run.
    if let Some(eng) = thumbnail_engine(cfg, tool) {
        let out = cache_dir(path, path, tool, &eng)?;
        let (_, file) = output(tool, path, &out);
        if made(&out, &file) {
            return Ok(Some(file));
        }
    }
    let Some(eng) = fresh_engine(cfg, tool) else { return Ok(None) };
    let out = cache_dir(path, path, tool, &eng)?;
    let (_, file) = output(tool, path, &out);
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if made(&out, &file) {
        return Ok(Some(file));
    }
    if !wanted() {
        return Err(SUPERSEDED.into());
    }
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    crate::spill::begin(&out);
    let r = build(cfg, tool, &eng, path, &out, &file, None).map(|_| {
        file.is_file().then(|| {
            crate::spill::whole(&out);
            file
        })
    });
    note_used();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::pull;

    #[test]
    fn installed_plantuml_keeps_the_folder_quoted() {
        let plain = plantuml_java_options(Some("-Xmx1g".into()), Path::new("/home/u/my diagrams")).unwrap();
        assert_eq!(plain, "-Xmx1g -Dplantuml.allowlist.path=\"/home/u/my diagrams\"");
        assert_eq!(plantuml_java_options(None, Path::new("/d/it's")).unwrap(), "-Dplantuml.allowlist.path=\"/d/it's\"");
        // A quote in the name would end the value and add a Java agent from the folder.
        assert_eq!(plantuml_java_options(None, Path::new("/d/x\" -javaagent:a.jar -Dz=\"y")), None);
        assert_eq!(plantuml_java_options(Some("-Xmx1g".into()), Path::new("/d/a\nb")), None);
        // A separator in the name would allow a second folder (the allowlist is a path list):
        // drawn with no allowlist, so nothing is included, rather than refused.
        let other = if cfg!(windows) { "C:\\d\\x;C:\\Users" } else { "/d/x:/home" };
        assert_eq!(plantuml_java_options(None, Path::new(other)).unwrap(), "");
        assert_eq!(plantuml_java_options(Some("-Xmx1g".into()), Path::new(other)).unwrap(), "-Xmx1g");
        // A path that is no valid text would allow the folder it is shown as (#2000).
        #[cfg(unix)]
        assert_eq!(plantuml_java_options(Some("-Xmx1g".into()), Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"/d/a\xff"))).unwrap(), "-Xmx1g");
    }

    /// LibreOffice reads a path as text, and would convert the file a broken name is shown as.
    // (macOS refuses such a file name.)
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn libreoffice_never_converts_a_look_alike() {
        if which("soffice").is_none() {
            return;
        }
        let d = crate::fs::Scratch::new().unwrap();
        let bad = d.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"a\xffb.txt"));
        std::fs::write(&bad, "asked for").unwrap();
        std::fs::write(d.join("a\u{fffd}b.txt"), "the other").unwrap();
        let out = d.join("out");
        std::fs::create_dir(&out).unwrap();
        let e = run(&PreviewConfig::default(), "libreoffice", "local:soffice", &bad, &out, &out.join("a.pdf")).unwrap_err();
        assert!(e.ends_with(&t!("err.odd_path")), "{e}");
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        assert_eq!(crate::extract::installed::office(&bad, 1 << 20), None);
    }

    #[test]
    fn thumbnail_made_before_asks_no_engines() {
        let dir = std::env::temp_dir().join(format!("coxswain-thumb-engines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        std::fs::write(&clip, b"not really a video").unwrap();
        // A config of this test's own, so another test's thumbnails never share its choice.
        let cfg = PreviewConfig { timeout: 12_345, ..Default::default() };
        let out = cache_dir(&clip, &clip, "ffmpeg", "local:ffmpeg").unwrap();
        let (_, poster) = output("ffmpeg", &clip, &out);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(&poster, b"poster").unwrap();
        let calls = || ENGINES_CALLS.with(|n| n.get());
        let seed = || {
            let changes = crate::images::changes();
            let mut kept = CHOSEN.lock().unwrap();
            *kept = Chosen { changes, cfg: Some(cfg.clone()), by_tool: [("ffmpeg".to_string(), (Some("local:ffmpeg".to_string()), std::time::Instant::now()))].into() };
            changes
        };
        // Another test may pull or remove an image meanwhile, which rightly forgets the choice:
        // then again.
        let seen = (0..100).find_map(|_| {
            let changes = seed();
            let before = calls();
            let got = thumbnail(&cfg, &clip, "ffmpeg").unwrap();
            let after = calls();
            (crate::images::changes() == changes).then_some((got, after - before))
        });
        assert_eq!(seen, Some((Some(poster.clone()), 0)), "the made poster, and engines not asked");
        // An image pulled or removed: the runtime is asked again (the choice only, so nothing runs).
        let before = calls();
        seed();
        crate::images::changed();
        let _ = thumbnail_engine(&cfg, "ffmpeg");
        assert_eq!(calls() - before, 1);
        let _ = std::fs::remove_dir_all(&out);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installed_d2_does_not_bundle() {
        assert_eq!(installed_kroki_args("d2"), ["--bundle=false", "-", "-"]);
        assert_eq!(installed_kroki_args("ditaa"), ["--svg", "-", "-"]);
    }

    #[test]
    fn engines_follow_preferences() {
        let mut cfg = PreviewConfig { container: "off".into(), ..Default::default() };
        let e = engines(&cfg, "latex");
        assert!(e.iter().all(|e| !e.id.starts_with("container:") || !e.available), "containers off");
        cfg.prefer = "container".into();
        assert!(engines(&cfg, "latex")[0].id.starts_with("container:"), "container listed first when preferred");
        cfg.prefer = "auto".into();
        cfg.tools.insert("latex".into(), "container".into());
        assert!(engines(&cfg, "latex")[0].id.starts_with("container:"), "the kind's choice wins");
        cfg.tools.insert("diagrams".into(), "off".into());
        assert_eq!(engines(&cfg, "d2").iter().map(|e| (e.id.as_str(), e.available)).collect::<Vec<_>>(), [("off:", false)], "off: nothing runs");
        assert!(engines(&cfg, "nonsense").iter().all(|e| !e.available));
    }

    #[test]
    fn typst_previews_are_made_again_when_an_included_file_changes() {
        let d = std::env::temp_dir().join(format!("coxswain-typst-cache-{}", std::process::id()));
        std::fs::create_dir_all(d.join("chapters")).unwrap();
        let main = d.join("main.typ");
        std::fs::write(&main, "#include \"chapters/one.typ\"\n").unwrap();
        std::fs::write(d.join("chapters/one.typ"), "= One\n").unwrap();
        let before = cache_dir(&main, &main, "typst", "local:typst").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options().write(true).open(d.join("chapters/one.typ")).unwrap().set_modified(later).unwrap();
        assert_ne!(cache_dir(&main, &main, "typst", "local:typst").unwrap(), before, "a chapter changed");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn outputs_and_errors() {
        let out = Path::new("/tmp/x");
        assert_eq!(output("latex", Path::new("/a/paper.tex"), out), ("pdf", out.join("paper.pdf")));
        assert_eq!(output("plantuml", Path::new("/a/seq.puml"), out).0, "svg");
        assert_eq!(last_lines("a\n\nb\nc\n", 2).unwrap(), "b\nc");
        assert!(last_lines("\n \n", 3).is_none());
    }


    /// Needs podman and the network: `cargo test -- --ignored real_pull`.
    #[test]
    #[ignore]
    fn real_pull_streams_progress() {
        let rt = which("podman").unwrap();
        let image = "docker.io/library/alpine:latest";
        pull(&rt, image).unwrap();
        assert!(image_size(&rt, image).is_some());
        assert!(crate::images::pulling().is_empty());
        assert!(pull(&rt, "docker.io/library/no-such-image-coxswain:1").is_err());
    }

    /// Needs podman with the texlive image: `cargo test -- --ignored real_latex_project`.
    /// A chapter of a document whose picture is in a folder next to the document's own.
    #[test]
    #[ignore]
    fn real_latex_project_in_a_container() {
        let d = std::env::temp_dir().join(format!("coxswain-test-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["paper/chapters", "figures", "out-project"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        // A one-pixel PNG.
        let png: [u8; 67] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0, 1, 0, 0, 5, 0, 1, 0x0d, 0x0a, 0x2d, 0xb4, 0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82];
        std::fs::write(d.join("figures/dot.png"), png).unwrap();
        std::fs::write(d.join("paper/main.tex"), "\\documentclass{article}\\usepackage{graphicx}\\begin{document}\\includegraphics{../figures/dot.png}\\input{chapters/method}\\end{document}\n").unwrap();
        let chapter = d.join("paper/chapters/method.tex");
        std::fs::write(&chapter, "% !TEX root = ../main.tex\n\\section{Method}\n").unwrap();
        let chapter = latex::main_file(&chapter);
        let (_, pdf) = output("latex", &chapter, &d.join("out-project"));
        assert!(pdf.ends_with("out-project/main.pdf"), "{pdf:?}");
        if let Err(e) = run(&PreviewConfig::default(), "latex", "container:podman", &chapter, &d.join("out-project"), &pdf) {
            panic!("{}", failure("latex", &chapter, &d.join("out-project"), &e));
        }
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Needs podman with the texlive image and LibreOffice: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn real_latex_container_and_libreoffice() {
        let d = std::env::temp_dir().join(format!("coxswain-test-convert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        std::fs::write(d.join("paper.tex"), "\\documentclass{article}\\begin{document}Hello $E=mc^2$\\end{document}\n").unwrap();
        let cfg = PreviewConfig::default();
        let (_, pdf) = output("latex", &d.join("paper.tex"), &d.join("out"));
        run(&cfg, "latex", "container:podman", &d.join("paper.tex"), &d.join("out"), &pdf).unwrap();
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));

        std::fs::write(d.join("broken.tex"), "\\documentclass{article}\\begin{document}\\undefinedmacro\\end{document}\n").unwrap();
        std::fs::create_dir_all(d.join("out2")).unwrap();
        let (_, pdf2) = output("latex", &d.join("broken.tex"), &d.join("out2"));
        let err = run(&cfg, "latex", "container:podman", &d.join("broken.tex"), &d.join("out2"), &pdf2).unwrap_err();
        let msg = failure("latex", &d.join("broken.tex"), &d.join("out2"), &err);
        assert!(msg.contains("Undefined control sequence"), "{msg}");

        std::fs::write(d.join("note.rtf"), "{\\rtf1\\ansi Hello from RTF}").unwrap();
        std::fs::create_dir_all(d.join("out3")).unwrap();
        let (_, pdf3) = output("libreoffice", &d.join("note.rtf"), &d.join("out3"));
        run(&cfg, "libreoffice", "local:soffice", &d.join("note.rtf"), &d.join("out3"), &pdf3).unwrap();
        assert!(std::fs::read(&pdf3).unwrap().starts_with(b"%PDF"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Needs podman (a `podman` first on PATH may add a store of its own) and the network:
    /// `COXSWAIN_FILES=<folder> cargo test -p coxswain-gui -- --ignored real_new_images --nocapture`.
    /// The folder holds a.d2, a.ditaa, a.bob, a.pikchr, a.nomnoml, a.wavedrom, a.vl, a.dbml,
    /// a.vg, a.er, a.bytefield, report.doc, notes.ps, patch.eps, plan.typ, clip.wmf, clip.emf,
    /// report.fodt, a.puml and a.rst; each is made in its
    /// container as the preview would, and the time and size of each result printed.
    #[test]
    #[ignore]
    fn real_new_images() {
        let src = PathBuf::from(std::env::var("COXSWAIN_FILES").expect("COXSWAIN_FILES"));
        let mut cfg = PreviewConfig { prefer: "container".into(), ..Default::default() };
        cfg.container = "podman".into();
        let files = [
            ("a.d2", "d2"), ("a.ditaa", "ditaa"), ("a.bob", "svgbob"), ("a.pikchr", "pikchr"), ("a.nomnoml", "nomnoml"),
            ("a.wavedrom", "wavedrom"), ("a.vl", "vegalite"), ("a.vg", "vega"), ("a.dbml", "dbml"), ("a.er", "erd"), ("a.bytefield", "bytefield"),
            ("report.doc", "libreoffice"), ("notes.ps", "ghostscript"), ("patch.eps", "ghostscript"), ("plan.typ", "typst"),
            ("clip.wmf", "libreoffice"), ("clip.emf", "libreoffice"), ("report.fodt", "libreoffice"), ("a.puml", "plantuml"), ("a.rst", "pandoc"),
        ];
        for (name, tool) in files {
            let path = src.join(name);
            let out = std::env::temp_dir().join(format!("coxswain-real-new-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&out);
            std::fs::create_dir_all(&out).unwrap();
            let (kind, file) = output(tool, &path, &out);
            let start = std::time::Instant::now();
            run(&cfg, tool, "container:podman", &path, &out, &file).unwrap_or_else(|e| panic!("{name}: {e}"));
            let bytes = std::fs::read(&file).unwrap();
            assert!(match kind { "pdf" => bytes.starts_with(b"%PDF"), "svg" => String::from_utf8_lossy(&bytes).contains("<svg"), _ => !bytes.is_empty() }, "{name}");
            eprintln!("{name:12} {tool:12} {kind} {:>7} bytes {:>6} ms", bytes.len(), start.elapsed().as_millis());
            std::fs::remove_dir_all(out).unwrap();
        }
    }

    /// Fills the preview cache for screenshots, as a click on Build would:
    /// `COXSWAIN_WARM="path|tool|engine" test-binary warm_cache --ignored`.
    #[test]
    #[ignore]
    fn warm_cache() {
        let spec = std::env::var("COXSWAIN_WARM").expect("COXSWAIN_WARM=path|tool|engine");
        let [path, tool, engine]: [&str; 3] = spec.split('|').collect::<Vec<_>>().try_into().unwrap();
        let path = PathBuf::from(path);
        let main = if tool == "latex" { latex::main_file(&path) } else { path.clone() };
        let out = cache_dir(&path, &main, tool, engine).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let (_, file) = output(tool, &main, &out);
        let path = main;
        // COXSWAIN_WARM_COPY: a result made outside (where the container runtime is), copied in.
        match std::env::var("COXSWAIN_WARM_COPY") {
            Ok(src) => drop(std::fs::copy(src, &file).unwrap()),
            Err(_) => run(&PreviewConfig::default(), tool, engine, &path, &out, &file).unwrap(),
        }
        assert!(file.is_file());
    }
}
