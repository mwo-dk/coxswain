//! A plugin's SVG drawn in a child process: hostile SVGs are refused or drawn within the caps,
//! the child stopped at its deadline and its memory cap, and nothing an SVG names is read.

use super::*;
use std::net::TcpListener;

/// Not a test on its own: the child the tests below start, this test binary run on this test
/// alone, told by `COXSWAIN_TEST_SVG_CHILD` what to be. The size is its last two arguments.
#[test]
fn child_entry() {
    let args: Vec<String> = std::env::args().collect();
    let n = |i: usize| args.len().checked_sub(i).and_then(|i| args[i].parse::<u32>().ok());
    match std::env::var("COXSWAIN_TEST_SVG_CHILD").as_deref() {
        Ok("draw") => std::process::exit(child(n(2), n(1), DEBUG_TIME)),
        // A draw that takes its time.
        Ok("slow") => {
            std::thread::sleep(SLOW);
            std::process::exit(child(n(2), n(1), DEBUG_TIME))
        }
        // A plain picture on a machine too busy to draw it within `TIME`: it uses next to none
        // of the processor itself.
        Ok("starved") => {
            std::thread::sleep(TIME + Duration::from_secs(1));
            std::process::exit(child(n(2), n(1), DEBUG_TIME))
        }
        // An SVG that never ends its work: its own limit ends it.
        Ok("spin") => {
            assert!(super::super::process::limit_process(MEMORY, Some(TIME)));
            loop {
                std::hint::black_box(0);
            }
        }
        Ok("hang") => loop {
            std::thread::sleep(Duration::from_secs(1));
        },
        // Past the memory cap: the child's own limit ends it (macOS: the parent's watch).
        Ok("eat") => {
            assert!(super::super::process::limit_process(MEMORY, None));
            let mut keep: Vec<Vec<u8>> = Vec::new();
            loop {
                keep.push(std::hint::black_box(vec![1u8; 64 * 1024 * 1024]));
            }
        }
        _ => {}
    }
}

// What `draw` starts as its child in a test, on this thread: a name `child_entry` knows.
thread_local! {
    pub(crate) static CHILD: std::cell::Cell<&'static str> = const { std::cell::Cell::new("draw") };
}

/// The processor time a test's child gets: it is a debug build, many times slower than the apps',
/// and a virtual machine on a busy host counts the host's other work as its own.
const DEBUG_TIME: Duration = Duration::from_secs(30);

/// How long the `slow` child waits before it draws.
pub(crate) const SLOW: Duration = Duration::from_millis(600);

pub(super) fn child_command(what: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "plugins::svg::tests::child_entry", "--test-threads=1", "--nocapture"]).env("COXSWAIN_TEST_SVG_CHILD", what);
    c
}

/// Drawn in the child as the apps draw, its deadline `DEADLINE` through `test_limit`, so a slow
/// machine is given its time; what must be stopped is stopped by a cap all the same.
fn drawn(svg: &str, w: u32, h: u32) -> Result<image::RgbaImage, String> {
    drawn_in(child_command("draw"), svg, w, h, crate::test_limit(DEADLINE))
}

fn drawn_in(c: Command, svg: &str, w: u32, h: u32, deadline: Duration) -> Result<image::RgbaImage, String> {
    let png = run(c, svg.as_bytes(), size(w, h), deadline).map_err(|e| e.to_string())?;
    Ok(image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("a PNG").to_rgba8())
}

fn red(p: &image::Rgba<u8>) -> bool {
    p.0[0] > 200 && p.0[1] < 50 && p.0[2] < 50 && p.0[3] > 200
}

#[test]
fn an_svg_is_drawn_at_its_blocks_size_centred() {
    let img = drawn(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#, 40, 20).unwrap();
    assert_eq!(img.dimensions(), (40, 20));
    assert!(red(img.get_pixel(20, 10)), "the middle is drawn");
    assert!(!red(img.get_pixel(2, 10)), "a square in a wide block is centred, not stretched");
}

#[test]
fn a_block_past_the_caps_is_drawn_smaller_keeping_its_shape() {
    assert_eq!(size(40, 20), (40, 20));
    for (w, h) in [(16_384, 16_384), (16_384, 1), (1, 16_384), (4096, 4096), (0, 0)] {
        let (sw, sh) = size(w, h);
        assert!(sw <= MAX_SIDE && sh <= MAX_SIDE && u64::from(sw) * u64::from(sh) <= MAX_PIXELS, "{w}x{h} drawn at {sw}x{sh}");
        assert!(sw >= 1 && sh >= 1);
    }
    assert_eq!(size(16_384, 8192), (4096, 2048));
}

#[test]
fn a_huge_canvas_is_drawn_within_the_caps() {
    let img = drawn(r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000000000" height="1000000000"><rect width="1000000000" height="1000000000" fill="red"/></svg>"#, 16_384, 16_384).unwrap();
    let (w, h) = img.dimensions();
    assert!(w <= MAX_SIDE && h <= MAX_SIDE && u64::from(w) * u64::from(h) <= MAX_PIXELS, "{w}x{h}");
    assert!(red(img.get_pixel(w / 2, h / 2)));
}

#[test]
fn deep_nesting_is_refused() {
    let n = 100_000;
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}{}</svg>"#, "<g>".repeat(n), "</g>".repeat(n));
    assert!(drawn(&svg, 10, 10).is_err());
}

#[test]
fn entities_are_refused() {
    // A billion laughs: each entity ten of the one before.
    let mut ents = String::from(r#"<!ENTITY a0 "lol">"#);
    for i in 1..10 {
        ents += &format!(r#"<!ENTITY a{i} "{}">"#, format!("&a{};", i - 1).repeat(10));
    }
    let svg = format!(r#"<?xml version="1.0"?><!DOCTYPE svg [{ents}]><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text>&a9;</text></svg>"#);
    assert!(drawn(&svg, 10, 10).is_err());
}

/// `<use>` ten deep, ten of the one before each: ten billion rectangles. Refused, or stopped at
/// the deadline or the memory cap; never drawn, and the app goes on.
#[test]
fn a_use_bomb_is_stopped() {
    let mut defs = String::from(r#"<rect id="u0" width="1" height="1" fill="red"/>"#);
    for i in 1..10 {
        defs += &format!(r#"<g id="u{i}">{}</g>"#, format!(r##"<use href="#u{}"/>"##, i - 1).repeat(10));
    }
    let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{defs}</defs><use href="#u9"/></svg>"##);
    // usvg's limit of 1,000,000 elements, `<use>` copies counted, refuses it; a test build takes
    // about 2 to 3 seconds to get there.
    let got = run(child_command("draw"), svg.as_bytes(), (100, 100), crate::test_limit(DEADLINE));
    assert!(matches!(&got, Err(Fail::Capped(_))) || matches!(&got, Err(Fail::Refused(m)) if m.contains("nodes limit")), "{got:?}");
}

/// A marker on each of a long path's vertices, and filters and masks layered deep: drawn within
/// the caps or stopped, the answer always a PNG no larger than the caps or an error.
#[test]
fn markers_filters_and_masks_stay_within_the_caps() {
    let path: String = (0..100_000).map(|i| format!("L{} {} ", i % 100, i / 1000)).collect();
    let markers = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><marker id="m" markerWidth="10" markerHeight="10"><circle r="5" fill="red" filter="url(#f)"/></marker><filter id="f"><feGaussianBlur stdDeviation="50"/></filter></defs><path d="M0 0 {path}" marker-mid="url(#m)" stroke="red"/></svg>"#);
    let mut masks = String::from(r#"<rect id="r" width="100" height="100" fill="red"/>"#);
    for i in 0..200 {
        masks = format!(r#"<g opacity="0.99" mask="url(#k)" clip-path="url(#c)" style="filter: blur(3px)">{masks}</g>"#);
        if i == 0 {
            masks += r#"<mask id="k"><rect width="100" height="100" fill="white"/></mask><clipPath id="c"><rect width="100" height="100"/></clipPath>"#;
        }
    }
    let layered = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{masks}</svg>"#);
    for svg in [markers, layered] {
        if let Ok(img) = drawn(&svg, 4096, 4096) {
            assert!(img.width() <= MAX_SIDE && img.height() <= MAX_SIDE);
        }
    }
}

/// Every way an SVG can name something outside itself: a picture by absolute path, by relative
/// path, by `file:` and by `http:`, through `feImage`, `xml:base`, `<use>` of another file and a
/// style sheet's `@import` and `url()`. None is read: the red picture they name is not drawn, and
/// the server they name is never called.
#[test]
fn nothing_an_svg_names_is_read() {
    let dir = std::env::temp_dir().join(format!("coxswain-svg-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pic = dir.join("red.png");
    image::RgbaImage::from_pixel(10, 10, image::Rgba([255, 0, 0, 255])).save(&pic).unwrap();
    std::fs::write(dir.join("other.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="a" width="100" height="100" fill="red"/></svg>"#).unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let web = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
    let abs = pic.display().to_string().replace('\\', "/");
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100">
<style>@import url({web}/a.css); rect.b {{ fill: url({web}/p.svg#p) }} g {{ background: \75 rl({web}/e.png) }}</style>
<image href="{abs}" width="100" height="100"/>
<image xlink:href="red.png" width="100" height="100"/>
<image href="file://{abs}" width="100" height="100"/>
<image href="{web}/red.png" width="100" height="100"/>
<g xml:base="{web}/"><image href="red.png" width="100" height="100"/></g>
<filter id="f"><feImage href="{web}/red.png"/></filter><rect width="100" height="100" filter="url(#f)" fill="none"/>
<use href="other.svg#a"/><use href="{web}/other.svg#a"/>
<rect class="b" width="100" height="100"/>
</svg>"##
    );
    let mut c = child_command("draw");
    c.current_dir(&dir);
    let got = drawn_in(c, &svg, 100, 100, crate::test_limit(DEADLINE));
    let calls = std::iter::from_fn(|| server.accept().ok()).count();
    std::fs::remove_dir_all(&dir).unwrap();
    let img = got.unwrap();
    assert_eq!(img.pixels().filter(|p| red(p)).count(), 0, "a picture named outside the SVG was drawn");
    assert_eq!(calls, 0, "the server an SVG names was called");
}

#[test]
fn a_child_that_hangs_is_stopped_at_its_deadline() {
    // The deadline is what is tested here, not a guard: the child never ends by itself.
    let got = run(child_command("hang"), b"<svg/>", (10, 10), Duration::from_secs(1));
    assert!(matches!(&got, Err(Fail::Capped(m)) if m.contains("longer")), "{got:?}");
}

#[test]
fn a_child_that_works_on_and_on_is_ended_at_its_processor_time() {
    let got = run(child_command("spin"), b"<svg/>", (10, 10), crate::test_limit(DEADLINE));
    assert!(matches!(&got, Err(Fail::Capped(m)) if m == "drawing the SVG took longer than 2 s"), "{got:?}");
}

#[test]
fn a_child_past_its_memory_cap_is_stopped() {
    let got = run(child_command("eat"), b"<svg/>", (10, 10), crate::test_limit(Duration::from_secs(30)));
    assert!(matches!(&got, Err(Fail::Capped(m)) if !m.contains("longer")), "stopped by its memory, not its deadline: {got:?}");
}

#[test]
fn an_svg_past_its_cap_and_a_broken_one_are_refused_plainly() {
    let big = vec![b' '; MAX_SVG as usize + 1];
    assert!(matches!(run(child_command("draw"), &big, (10, 10), crate::test_limit(DEADLINE)), Err(Fail::Refused(m)) if m.contains("MiB")));
    assert!(matches!(run(child_command("draw"), b"<svg", (10, 10), crate::test_limit(DEADLINE)), Err(Fail::Refused(_))), "a broken SVG is this picture's fault only");
    let e = drawn("<svg", 10, 10).unwrap_err();
    assert!(!e.contains('\n') && !e.is_empty(), "{e:?}");
}

#[test]
fn a_footprint_past_the_cap_or_unreadable_stops_the_child() {
    let past = crate::process_limits::past;
    assert!(!past(Some(MEMORY), MEMORY));
    assert!(past(Some(MEMORY + 1), MEMORY));
    assert!(past(None, MEMORY), "a watch that cannot read the footprint fails closed");
}
