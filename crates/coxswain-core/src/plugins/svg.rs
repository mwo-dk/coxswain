//! A plugin's SVG picture (#1289), drawn to a PNG in a child process that may use at most
//! [`MEMORY`] and is stopped, by its own PID, past [`DEADLINE`]: no SVG can hang the app or
//! exhaust its memory, whatever its `<use>` chains, markers, patterns, filters, masks or style
//! sheet make resvg do. The child is the app itself, started with [`ARG`], as the plugin compiler
//! is (`cache`).
//!
//! The child draws with resvg built without fonts (text is not drawn), raster images or gzip,
//! and with every `href` to a picture refused: nothing an SVG names, a file or an address, is
//! read. Its memory is its address space on Linux, the BSDs and illumos, a job on Windows; macOS
//! does not enforce an address space, so the parent watches the child's footprint there and stops
//! it past the same cap. A child that cannot set its limit draws nothing.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The hidden argument the apps start themselves with to draw one SVG: the SVG on stdin, the
/// size to draw it at as the two arguments after it; the PNG on stdout.
pub const ARG: &str = "--plugin-svg";
/// The largest SVG drawn.
pub const MAX_SVG: u64 = 8 * 1024 * 1024;
/// The child's memory at most.
pub const MEMORY: u64 = 1024 * 1024 * 1024;
/// How long the child may take: the terminal app waits for a picture's tile as for any call
/// (`session::CALL_TIME`).
pub const DEADLINE: Duration = Duration::from_secs(2);
/// The child's processor time at most, user time on Windows: against a child whose parent is gone.
const CPU: Duration = Duration::from_secs(10);
/// The largest picture drawn: a side, and pixels in all (64 MiB a layer). A larger block is
/// drawn smaller, its regions still in the block's pixels.
pub const MAX_SIDE: u32 = 4096;
pub const MAX_PIXELS: u64 = 16 * 1024 * 1024;
/// The PNG read back at most: a tile's cap.
const MAX_PNG: u64 = 32 * 1024 * 1024;

static DRAWER: OnceLock<PathBuf> = OnceLock::new();

/// At the start of each app's `main` (`plugins::start`): when started with `ARG`, draws and
/// exits; otherwise makes this program the one that draws.
pub(super) fn start() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == ARG) {
        let n = |a: Option<std::ffi::OsString>| a.and_then(|a| a.to_str()?.parse::<u32>().ok());
        std::process::exit(child(n(args.next()), n(args.next())));
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = DRAWER.set(exe);
    }
}

/// The size an SVG is drawn at for a block of `width` x `height`: the block's, or smaller to fit
/// `MAX_SIDE` and `MAX_PIXELS`, keeping its shape.
pub fn size(width: u32, height: u32) -> (u32, u32) {
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let s = (f64::from(MAX_SIDE) / w).min(f64::from(MAX_SIDE) / h).min((MAX_PIXELS as f64 / (w * h)).sqrt()).min(1.0);
    (((w * s) as u32).max(1), ((h * s) as u32).max(1))
}

/// Why an SVG was not drawn, as one plain line.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The child passed its deadline or its memory cap, or crashed: what a capped call is, which
    /// stops the plugin's session.
    Capped(String),
    /// The child refused the SVG (not one it can draw, too large): this picture only.
    Refused(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Capped(m) | Fail::Refused(m) => f.write_str(m),
        }
    }
}

/// Draws `svg` into a PNG for a block of `width` x `height`, in a child process.
pub fn draw(svg: &[u8], width: u32, height: u32) -> Result<Vec<u8>, Fail> {
    let Some(c) = command() else {
        return Err(Fail::Refused("SVG pictures from plugins are drawn only in the apps".into()));
    };
    run(c, svg, size(width, height), DEADLINE)
}

fn command() -> Option<Command> {
    #[cfg(test)]
    if DRAWER.get().is_none() {
        return Some(tests::child_command(tests::CHILD.with(std::cell::Cell::get)));
    }
    let mut c = Command::new(DRAWER.get()?);
    c.arg(ARG);
    Some(c)
}

/// `draw` with the child's command given and its deadline: the size goes after the command's
/// arguments. The environment is passed untouched, so an AppImage's child finds its libraries.
pub(super) fn run(mut c: Command, svg: &[u8], (w, h): (u32, u32), deadline: Duration) -> Result<Vec<u8>, Fail> {
    if svg.len() as u64 > MAX_SVG {
        return Err(Fail::Refused(format!("an SVG of more than {} MiB", MAX_SVG >> 20)));
    }
    c.args([w.to_string(), h.to_string()]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // CREATE_NO_WINDOW: the desktop app's child flashes no console.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let mut child = c.spawn().map_err(|e| Fail::Refused(super::content::plain_error(&format!("the SVG cannot be drawn: {e}"))))?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Fail::Refused("the SVG cannot be drawn".into()));
    };
    let svg = svg.to_vec();
    // A child that stops reading cannot hold the write, nor one that writes much the reads.
    let feeder = std::thread::spawn(move || {
        let _ = stdin.write_all(&svg);
    });
    let read = |mut r: Box<dyn Read + Send>, cap: u64| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = (&mut r).take(cap + 1).read_to_end(&mut b);
            let _ = std::io::copy(&mut r, &mut std::io::sink());
            b
        })
    };
    let (png, said) = (read(Box::new(stdout), MAX_PNG), read(Box::new(stderr), 4096));
    let started = Instant::now();
    let pid = child.id();
    let mut too_large;
    let status = loop {
        too_large = over(pid);
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if !too_large && started.elapsed() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let _ = feeder.join();
    let (png, said) = (png.join().unwrap_or_default(), said.join().unwrap_or_default());
    // The tests' child is the test binary, whose harness writes a line before the child's PNG.
    #[cfg(test)]
    let png = png.windows(8).position(|w| w == b"\x89PNG\r\n\x1a\n").map_or(png.clone(), |i| png[i..].to_vec());
    match status {
        None if too_large => Err(Fail::Capped(format!("drawing the SVG took more than {} MiB", MEMORY >> 20))),
        None => Err(Fail::Capped(format!("drawing the SVG took longer than {} s", deadline.as_secs_f32()))),
        Some(s) if s.success() && png.len() as u64 > MAX_PNG => Err(Fail::Refused(format!("the SVG's picture is larger than {} MiB", MAX_PNG >> 20))),
        Some(s) if s.success() && png.starts_with(b"\x89PNG\r\n\x1a\n") => Ok(png),
        Some(s) => {
            let said = String::from_utf8_lossy(&said);
            // What the child says, or that it ended without a word: out of memory or its stack.
            let why = super::content::plain_error(said.lines().next().filter(|l| !l.trim().is_empty()).unwrap_or("the SVG drawing stopped (out of memory?)"));
            // The child's own refusals exit 1 or 2; anything else (`NO_ROOM`, a signal, an abort at
            // its memory limit or on its stack) is a cap it ran into.
            Err(if matches!(s.code(), Some(1 | 2)) { Fail::Refused(why) } else { Fail::Capped(why) })
        }
    }
}

/// Whether the child is past `MEMORY`, where its own limit is not enforced (macOS).
fn over(_pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    return super::cache::past(super::cache::resident(_pid), MEMORY);
    #[cfg(not(target_os = "macos"))]
    false
}

/// The child: sets its limit, reads the SVG from stdin, writes the PNG to stdout. Exit 0 when
/// written; 1 with the reason on stderr.
pub(super) fn child(w: Option<u32>, h: Option<u32>) -> i32 {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        eprintln!("{ARG} is for Coxswain itself: it reads an SVG on its standard input");
        return 2;
    }
    // Its processor time too, should the parent that stops it at `DEADLINE` be gone.
    if !super::cache::limit_process(MEMORY, Some(CPU)) {
        eprintln!("the SVG is not drawn: its memory cannot be limited on this system");
        return 1;
    }
    let (Some(w), Some(h)) = (w, h) else {
        eprintln!("{ARG} needs a width and a height");
        return 2;
    };
    let mut svg = Vec::new();
    let got = std::io::stdin().take(MAX_SVG + 1).read_to_end(&mut svg).map_err(|e| Fail::Refused(e.to_string())).and_then(|_| render(&svg, (w, h)));
    exit_code(got.and_then(|png| std::io::stdout().write_all(&png).map_err(|e| Fail::Refused(e.to_string()))))
}

/// The child's exit: 0 when drawn, 1 with the reason on stderr when refused, and `NO_ROOM` when its
/// memory ran out at the cap where an allocation could say so (the picture's pixels): the parent
/// counts that as the cap, as it does an abort or a signal.
pub(super) fn exit_code(r: Result<(), Fail>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(Fail::Refused(e)) => {
            eprintln!("{e}");
            1
        }
        Err(Fail::Capped(e)) => {
            eprintln!("{e}");
            NO_ROOM
        }
    }
}

/// The child's exit when its memory ran out at the cap and it could still say so.
const NO_ROOM: i32 = 3;

/// The drawing itself, in the child: `svg` fitted into `w` x `h` (at most `MAX_SIDE` a side and
/// `MAX_PIXELS`), centred, as a PNG. Nothing the SVG names is read: no picture it links, no font.
pub(super) fn render(svg: &[u8], (w, h): (u32, u32)) -> Result<Vec<u8>, Fail> {
    use resvg::{tiny_skia, usvg};
    if svg.len() as u64 > MAX_SVG {
        return Err(Fail::Refused(format!("an SVG of more than {} MiB", MAX_SVG >> 20)));
    }
    let (w, h) = size(w, h);
    let opt = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) },
        resources_dir: None,
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(svg, &opt).map_err(|e| Fail::Refused(format!("not an SVG that can be drawn: {e}")))?;
    let (tw, th) = (tree.size().width(), tree.size().height());
    let s = (w as f32 / tw).min(h as f32 / th);
    if !s.is_finite() || s <= 0.0 {
        return Err(Fail::Refused("an SVG of no size".into()));
    }
    // Within MAX_PIXELS, so no room is the memory cap reached.
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or_else(|| Fail::Capped(format!("drawing the SVG took more than {} MiB", MEMORY >> 20)))?;
    let t = tiny_skia::Transform::from_scale(s, s).post_translate((w as f32 - tw * s) / 2.0, (h as f32 - th * s) / 2.0);
    resvg::render(&tree, t, &mut pm.as_mut());
    // tiny-skia keeps its colours premultiplied.
    let px: Vec<u8> = pm.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    let mut png = Vec::new();
    image::ImageEncoder::write_image(image::codecs::png::PngEncoder::new(&mut png), &px, w, h, image::ExtendedColorType::Rgba8).map_err(|e| Fail::Refused(e.to_string()))?;
    Ok(png)
}

#[cfg(test)]
pub(super) mod tests;
