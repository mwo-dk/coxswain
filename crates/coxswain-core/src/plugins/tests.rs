//! The host against a real component: plugins/sample, built by plugins/build.sh, its path in
//! COXSWAIN_SAMPLE_PLUGIN (the CI job *Plugins* builds it and runs these, marked ignored: `cargo test … plugins:: -- --ignored`). Each test hands it a file whose first
//! line picks what the sample does, and opens a session on it as the apps do.

use super::session::Live;
use super::*;
use crate::preview::{Arena, Block as B, Error as PE, Event, Files, Kind, Next, Offer, Preview, Want};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Held by every test that installs or removes plugins in the tests' one home: they share its
/// plugins folder and the compiled cache.
pub(super) static INSTALLS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn sample_path() -> PathBuf {
    std::env::var_os("COXSWAIN_SAMPLE_PLUGIN")
        .expect("COXSWAIN_SAMPLE_PLUGIN: build the sample with plugins/build.sh and set it to the path it prints")
        .into()
}

fn sample() -> &'static Plugin {
    static P: OnceLock<Plugin> = OnceLock::new();
    P.get_or_init(|| Plugin::load(&std::fs::read(sample_path()).expect("read the sample plugin"), &Limits::default()).expect("load the sample plugin"))
}

/// The sample as `install` loads a package.
fn loaded() -> &'static install::Loaded {
    static L: OnceLock<install::Loaded> = OnceLock::new();
    L.get_or_init(|| install::Loaded::Wasm(Plugin::load(&std::fs::read(sample_path()).expect("read the sample plugin"), &Limits::default()).expect("load the sample plugin")))
}

/// The sample's claim on a file, as the registry would make it: its own manifest, its package
/// folder beside the component (with its `web/`), the read `sample`; `edits` as given.
fn claim(edits: bool) -> registry::Claim {
    let dir = sample_path().with_file_name("sample-plugin");
    let mut manifest = manifest::parse(&std::fs::read(dir.join("plugin.toml")).unwrap()).unwrap();
    manifest.edits = edits;
    registry::Claim { manifest, dir, read: "sample".into() }
}

/// A file holding `body`, deleted when dropped: nothing is left behind.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn file(name: &str, body: &str) -> Temp {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("coxswain-plugin-test-{}-{n}-{name}", std::process::id()));
    std::fs::write(&path, body).unwrap();
    Temp(path)
}

fn terminal() -> Offer {
    Offer::terminal("en-GB", 80, 24)
}

/// A session of the sample on a file whose first line asks for `what`.
fn open_with(what: &str, offer: &Offer, limits: &Limits, edits: bool) -> (Temp, Result<(Live, Kind), PE>) {
    let f = file(what, &format!("SAMPLE1 {what}\na\tb\n1\t2\n3\t4\n"));
    let r = Live::start(sample(), &claim(edits), Files::path(&f.0), offer, None, limits, None);
    (f, r)
}

/// `open_with`, its calls' deadlines through `test_limit` (#1760): the start's and open's
/// `limits.deadline` and the calls' `CALL_TIME` after it. For a test that proves fuel, a budget
/// or a count: there a deadline only guards against a hang, and a busy machine, beside the other
/// tests, passed the product's few seconds. The fuel is `limits`' own.
fn open_unhurried(what: &str, limits: &Limits, edits: bool) -> (Temp, Result<(Live, Kind), PE>) {
    let limits = Limits { deadline: crate::test_limit(limits.deadline), ..limits.clone() };
    super::session::TEST_CALL_TIME.with(|t| t.set(Some(crate::test_limit(session::CALL_TIME))));
    let r = open_with(what, &terminal(), &limits, edits);
    super::session::TEST_CALL_TIME.with(|t| t.set(None));
    r
}

/// The error that ended a run of ticks: a capped call, and only for want of fuel, never its
/// deadline (#1760).
fn out_of_fuel(e: PE) {
    assert!(matches!(&e, PE::Capped(m) if *m == Error::OutOfFuel.to_string()), "{e:?}");
}

fn open(what: &str) -> (Temp, Result<(Live, Kind), PE>) {
    open_with(what, &terminal(), &Limits::default(), false)
}

fn live(what: &str) -> (Temp, Live) {
    let (f, r) = open(what);
    (f, r.unwrap_or_else(|e| panic!("{what}: {e}")).0)
}

/// What a view or chunk holds, as plain strings: its blocks' kinds and its texts.
fn texts(a: &Arena<'_>) -> Vec<String> {
    a.texts.iter().map(|t| a.str(t).to_string()).chain(a.spans.iter().map(|s| a.str(&s.text).to_string())).chain(a.pairs.iter().flat_map(|(n, v)| [a.str(n).to_string(), a.str(v).to_string()])).collect()
}

fn failed(r: Result<(Live, Kind), PE>) -> String {
    match r {
        Err(PE::Failed(m)) => m,
        Err(e) => panic!("not a failed call: {e:?}"),
        Ok(_) => panic!("opened"),
    }
}

fn capped(r: Result<(Live, Kind), PE>) -> String {
    match r {
        Err(PE::Capped(m)) => m,
        Err(e) => panic!("not a cap: {e:?}"),
        Ok(_) => panic!("opened"),
    }
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_table_opens_and_its_rows_are_fetched() {
    let (_f, mut l) = live("table");
    assert_eq!(l.plugin(), "Sample reader", "the name the apps put before its buttons");
    let mut a = Arena::default();
    l.view(&mut a);
    let table = a.blocks.iter().find_map(|b| matches!(b.block, B::Table { .. }).then_some((b.id, b.revision))).expect("a table");
    assert!(matches!(a.blocks[0].block, B::Split { .. }));
    assert_eq!(a.str(&a.head.title), "table");
    drop(a);
    l.fetch(table.0, table.1, Want::Rows(0..10)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(a.rows.len(), 2);
    assert_eq!(texts(&a), ["1", "2", "3", "4"]);
    drop(a);
    // Reverse: a new revision, and a fetch of the old one is stale.
    assert_eq!(l.event(Event::Press("reverse", None)).unwrap(), Next::View);
    assert!(matches!(l.fetch(table.0, table.1, Want::Rows(0..10)), Err(PE::Stale)));
    let mut a = Arena::default();
    l.view(&mut a);
    let rev = a.blocks.iter().find(|b| b.id == table.0).unwrap().revision;
    drop(a);
    l.fetch(table.0, rev, Want::Rows(0..1)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["3", "4"]);
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn every_block_comes_through_drawn_by_the_app() {
    let (_f, mut l) = live("text");
    l.fetch(1, 0, Want::Lines(0..10)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["a\tb", "1\t2", "3\t4"].map(String::from).to_vec()[1..].to_vec());
    drop(a);
    let (_f, mut l) = live("tree");
    l.fetch(1, 0, Want::Children(None, 0..10)).unwrap();
    l.fetch(1, 0, Want::Children(Some(1), 0..10)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!((a.nodes.len(), a.nodes[0].id), (1, 2));
    drop(a);
    let (_f, mut l) = live("picture");
    l.fetch(1, 0, Want::Tile(0, 0, 0)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert!(matches!(a.got, crate::preview::Got::Tile(t) if t.starts_with(b"\x89PNG")));
    drop(a);
    let (_f, mut l) = live("pager");
    l.fetch(1, 0, Want::Page(1)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert!(texts(&a).contains(&"page 2".to_string()));
    drop(a);
    let (_f, l) = live("grid");
    let mut a = Arena::default();
    l.view(&mut a);
    assert_eq!(a.cells.len(), 2);
    // Only the app's own shogi, draughts and xiangqi mark what can move (#1566): a plugin's mark is dropped.
    assert!(!a.cells[0].marks.contains(crate::preview::Marks::PICKABLE));
}

/// #1289: a plugin's SVG picture reaches the apps as one PNG tile the host drew in a child
/// process, at the block's size; the plugin is not asked for it, and it is drawn once a revision.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_plugins_svg_is_drawn_by_the_host_into_one_png_tile() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
    let f = file("svg", &format!("SAMPLE1 svg\n{svg}"));
    let mut l = Live::start(sample(), &claim(false), Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap().0;
    let mut a = Arena::default();
    l.view(&mut a);
    assert!(matches!(a.blocks[0].block, crate::preview::Block::Picture { source: crate::preview::PictureSource::Tiles(None), .. }), "an app is never handed the SVG");
    drop(a);
    assert!(l.fetch(1, 0, Want::Tile(1, 0, 0)).is_err(), "one tile only");
    for _ in 0..2 {
        l.fetch(1, 0, Want::Tile(0, 0, 0)).unwrap();
        let mut a = Arena::default();
        l.chunk(&mut a);
        let crate::preview::Got::Tile(png) = a.got else { panic!("a tile") };
        let img = image::load_from_memory(png).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (40, 20));
        assert_eq!(img.get_pixel(20, 10).0, [255, 0, 0, 255]);
    }
    assert_eq!(l.drawn.len(), 1, "drawn once");
}

/// #1289: a plugin that makes twenty new SVG revisions on every tick cannot keep the host
/// drawing: each draw takes a call's fuel from the session's store, which ticks never fill, so
/// the draws stop within one store; the user's next key fills it again.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn svg_revisions_made_on_every_tick_stop_drawing_when_the_fuel_store_is_empty() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
    let f = file("svg-ticks", &format!("SAMPLE1 svg-ticks\n{svg}"));
    let mut l = Live::start(sample(), &claim(false), Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap().0;
    let (mut draws, mut refused) = (0, None);
    'ticks: for rev in 1..=super::engine::TANK_CALLS as u32 {
        l.event(Event::Tick).unwrap();
        for id in 2..22 {
            match l.fetch(id, rev, Want::Tile(0, 0, 0)) {
                Ok(()) => draws += 1,
                Err(e) => {
                    refused = Some((rev, e));
                    break 'ticks;
                }
            }
        }
    }
    let (rev, e) = refused.expect("the draws stopped");
    assert!(matches!(&e, PE::Failed(m) if m.contains("fuel")), "{e:?}");
    assert!(draws < super::engine::TANK_CALLS as usize, "{draws} draws from one store of {} calls", super::engine::TANK_CALLS);
    // A key fills the store: the picture refused is drawn now.
    l.event(Event::Press("count", None)).unwrap();
    let id = 2 + (draws % 20) as u32;
    l.fetch(id, rev, Want::Tile(0, 0, 0)).unwrap();
}

/// #1289: a view the user's act made (here the open) is drawn as the user scrolls and pages
/// through it, however many SVG pictures it holds: three hundred on three pages, more than one
/// fuel store would pay for.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn every_svg_picture_of_a_view_the_user_made_is_drawn_as_it_is_scrolled_to() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
    let f = file("svg-many", &format!("SAMPLE1 svg-many\n{svg}"));
    let mut l = Live::start(sample(), &claim(false), Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap().0;
    let mut drawn = 0;
    for page in 0..3u32 {
        l.fetch(1, 0, Want::Page(u64::from(page))).unwrap();
        let base = 1000 + 200 * page;
        for id in base + 1..=base + 100 {
            l.fetch(id, 0, Want::Tile(0, 0, 0)).unwrap_or_else(|e| panic!("picture {id}, after {drawn}: {e:?}"));
            drawn += 1;
        }
    }
    assert_eq!(drawn, 300);
    assert!(300 > super::engine::TANK_CALLS as usize);
}

/// A plain picture the machine is too busy to draw within the time an SVG may take of the
/// processor is waited for: it is drawn, and the session goes on. (One of the three hundred above
/// was stopped at 2 seconds of the clock on a busy FreeBSD, and the session with it.)
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_picture_a_busy_machine_draws_late_is_drawn_and_the_session_goes_on() {
    let f = file("svg", r#"SAMPLE1 svg
<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#);
    let mut l = Live::start(sample(), &claim(false), Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap().0;
    super::svg::tests::CHILD.with(|c| c.set("starved"));
    let got = l.fetch(1, 0, Want::Tile(0, 0, 0));
    super::svg::tests::CHILD.with(|c| c.set("draw"));
    got.unwrap();
    l.event(Event::Press("count", None)).unwrap();
}

/// #1289: an SVG whose draw is ended at its processor time stops the session as a capped call does,
/// after that one stall: nothing else of it is drawn or called. It is a child that works on and
/// on: a `<use>` bomb is refused by usvg's limit of 1,000,000 elements, which a
/// test build reaches in about 2 to 3 seconds, so it raced its time (`svg::tests`).
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn an_svg_stopped_at_a_cap_stops_the_session() {
    let f = file("svg", r#"SAMPLE1 svg
<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#);
    let mut l = Live::start(sample(), &claim(false), Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap().0;
    super::svg::tests::CHILD.with(|c| c.set("spin"));
    let got = l.fetch(1, 0, Want::Tile(0, 0, 0)).err();
    super::svg::tests::CHILD.with(|c| c.set("draw"));
    assert!(matches!(&got, Some(PE::Capped(m)) if m.contains("longer")), "ended at its processor time: {got:?}");
    assert!(matches!(l.event(Event::Press("count", None)), Err(PE::Capped(_))), "the session takes no more calls");
}

/// #1289: the pictures of a view the user made are drawn without fuel only within `FREE_DRAWS`
/// of wall time; past it, each draw pays fuel for its time, so slow pictures empty the store
/// as slow calls do. Twenty pictures that each take `SLOW` before they draw: at most
/// `FREE_DRAWS / SLOW` (and the one that crosses it) are free, and every one after pays at least
/// `SLOW`'s share of a call.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn slow_svg_pictures_pay_fuel_past_the_free_time() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
    let f = file("svg-ticks", &format!("SAMPLE1 svg-ticks\n{svg}"));
    let mut l = Live::start(sample(), &claim(false), Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap().0;
    let (call, before) = l.fuel();
    super::svg::tests::CHILD.with(|c| c.set("slow"));
    let drawn = (2..22).filter(|id| l.fetch(*id, 0, Want::Tile(0, 0, 0)).is_ok()).count();
    super::svg::tests::CHILD.with(|c| c.set("draw"));
    assert_eq!(drawn, 20);
    let free = (session::FREE_DRAWS.as_millis() / super::svg::tests::SLOW.as_millis()) as u64 + 1;
    let share = call * super::svg::tests::SLOW.as_millis() as u64 / session::CALL_TIME.as_millis() as u64;
    let paid = before - l.fuel().1;
    assert!(paid >= (20 - free) * share, "{paid} fuel paid for {} draws past the free time, at least {share} each", 20 - free);
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_reopened_session_comes_back_where_it_was() {
    let f = file("state", "SAMPLE1 state\n");
    let (_f, mut l) = live("state");
    l.event(Event::Press("count", None)).unwrap();
    l.event(Event::Press("count", None)).unwrap();
    let mut a = Arena::default();
    l.view(&mut a);
    let state = a.state.clone();
    drop(a);
    let again = Live::start(sample(), &claim(false), Files::path(&f.0), &terminal(), Some(&state), &Limits::default(), None).unwrap().0;
    let mut a = Arena::default();
    again.view(&mut a);
    assert_eq!(texts(&a), ["count 2"]);
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_plugins_error_is_one_plain_line() {
    let m = failed(open("error").1);
    assert_eq!(m, "cannot\u{FFFD}read \u{FFFD}this");
}

/// `fuel` as much work on this engine as on wasmtime: on wasmi a call gets `SCALE` times its fuel
/// (an interpreter's loop is charged that much more), so a test that must run out of fuel before
/// its deadline, also in a slow virtual machine, asks for less.
fn same_work(fuel: u64) -> u64 {
    if super::engine::on_wasmi() { fuel / super::interp::SCALE } else { fuel }
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_loop_runs_out_of_fuel_and_stops_the_session() {
    let limits = Limits { fuel: same_work(50_000_000), deadline: crate::test_limit(std::time::Duration::from_secs(10)), ..Limits::default() };
    assert_eq!(capped(open_with("loop", &terminal(), &limits, false).1), Error::OutOfFuel.to_string());
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn growing_memory_stops_at_the_cap_and_the_next_session_starts_afresh() {
    let limits = Limits { memory: 16 * 1024 * 1024, ..Limits::default() };
    assert_eq!(capped(open_with("grow", &terminal(), &limits, false).1), Error::OutOfMemory.to_string());
    assert!(open_with("table", &terminal(), &limits, false).1.is_ok());
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_panic_stops_the_session_not_the_app() {
    assert!(capped(open("panic").1).contains("the plugin stopped"));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_deep_plugin_traps_without_overflowing_the_thread() {
    assert!(capped(open("deep").1).contains("stack"));
    // The same from a thread with a small stack: each call runs on a thread of its own.
    let r = std::thread::Builder::new().stack_size(256 * 1024).spawn(|| capped(open("deep").1)).unwrap().join().unwrap();
    assert!(r.contains("stack"), "{r}");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_call_past_its_deadline_is_stopped() {
    // Fuel for minutes, so only the deadline can end the loop.
    let limits = Limits { fuel: 1_000_000_000_000, deadline: std::time::Duration::from_millis(300), ..Limits::default() };
    assert_eq!(capped(open_with("loop", &terminal(), &limits, false).1), Error::TimedOut.to_string());
    // A plugin of its own (the sample is shared by tests running at once): the ticker counts its
    // calls while they run, and none once they are done.
    let own = Plugin::load(&std::fs::read(sample_path()).unwrap(), &Limits::default()).unwrap();
    assert_eq!(own.calls_in_flight(), 0, "loaded, no call: nothing ticks for it");
    let f = file("loop", "SAMPLE1 loop\n");
    let r = Live::start(&own, &claim(false), Files::path(&f.0), &terminal(), None, &limits, None);
    assert!(matches!(r, Err(PE::Capped(_))));
    assert_eq!(own.calls_in_flight(), 0);
}

/// A plugin busy for ever on ticks empties its session's store of fuel, which only the user's
/// input fills: counted, a session given input halfway takes about half as many ticks again.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn ticks_alone_empty_the_fuel_store_and_input_fills_it() {
    let limits = Limits { fuel: 20_000_000, ..Limits::default() };
    let ticks = |input_at: Option<usize>| {
        let (_f, r) = open_unhurried("busy", &limits, false);
        let mut l = r.unwrap().0;
        let mut n = 0;
        loop {
            if Some(n) == input_at {
                l.event(Event::Press("anything", None)).unwrap();
            }
            match l.event(Event::Tick) {
                Ok(_) => n += 1,
                Err(e) => {
                    out_of_fuel(e);
                    return n;
                }
            }
            assert!(n < 100_000, "never stopped");
        }
    };
    let alone = ticks(None);
    assert!(alone > 100, "a tick costs less than a call may: {alone}");
    let fed = ticks(Some(alone / 2));
    assert!(fed > alone + alone / 3, "{fed} with input halfway, {alone} without");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn an_answer_past_its_budget_is_refused_while_it_is_lifted() {
    let m = failed(open_unhurried("wide", &Limits::default(), false).1);
    assert!(m.contains("larger than 64 MiB"), "{m}");
    let m = failed(open_unhurried("strings", &Limits::default(), false).1);
    assert!(m.contains("1000000 strings"), "{m}");
}

/// #1512: a session's opening has one deadline in all, set when its start begins: the call that
/// opens it does not get a new one. Each call after has one of its own.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn the_start_and_the_open_share_one_deadline() {
    let mut i = sample().instance(Files::default(), &Limits::default()).unwrap();
    let end = i.opening().expect("the start's deadline, kept for the open");
    i.noop(true).unwrap();
    assert_eq!(*i.opening(), Some(end), "not moved by a call");
    i.deadline(Limits::default().deadline);
    assert_eq!(*i.opening(), None, "open: each call its own");
    i.noop(true).unwrap();
    // The start took all of it: nothing is left for the open.
    *i.opening() = Some(std::time::Instant::now());
    assert_eq!(i.noop(true).unwrap_err(), super::Error::TimedOut);
}

/// What a hostile plugin sends never reaches the apps' renderers: each breaks the contract and
/// fails its call.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_hostile_plugins_views_are_refused() {
    assert!(failed(open("app-button").1).contains("app:"), "a button that would run the app's own action");
    assert!(failed(open("far").1).contains("not handed in"), "a file it was never given");
    assert!(failed(open("nest").1).contains("not a later block"), "a view that is no tree");
    let (_f, mut cycle) = live("cycle");
    let e = cycle.fetch(1, 0, Want::Children(Some(1), 0..10)).unwrap_err();
    assert!(e.to_string().contains("child of itself"), "{e}");
    let (_f, mut tile) = live("huge-tile");
    let e = tile.fetch(1, 0, Want::Tile(0, 0, 0)).unwrap_err();
    assert!(e.to_string().contains("20000 by 1"), "{e}");
    // A fetch of what the view does not hold, or of another revision: stale, never sent on.
    let (_f, mut t) = live("table");
    assert!(matches!(t.fetch(99, 0, Want::Rows(0..1)), Err(PE::Stale)));
    // Rows asked of a table, lines answered: refused.
    assert!(t.fetch(3, 0, Want::Lines(0..1)).is_err());
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_desktop_only_view_is_offered_only_where_it_is_drawn() {
    // The sample gives web and blocks: the terminal app gets blocks, the desktop app its page.
    let (_f, r) = open_with("web", &terminal(), &Limits::default(), false);
    assert_eq!(r.unwrap().1, Kind::Blocks);
    let (_f, r) = open_with("web", &Offer::desktop("en-GB", 800, 600), &Limits::default(), false);
    if !super::session::SEALED_WEB {
        // Where the web view is not sealed (macOS), the desktop app gets blocks too.
        assert_eq!(r.unwrap().1, Kind::Blocks);
        return;
    }
    let (mut l, k) = r.unwrap();
    assert_eq!(k, Kind::Web);
    assert!(l.web_folder().ends_with("web"));
    let mut a = Arena::default();
    l.view(&mut a);
    assert!(matches!(a.blocks[0].block, B::Web { .. }) && a.blocks.len() == 1);
    assert_eq!(a.serves, [(0, 0..u64::MAX)]);
    drop(a);
    assert_eq!(l.event(Event::Message("hello")).unwrap(), Next::Reply("HELLO".into()));
    // A manifest that names blocks only: its web view is refused.
    let mut c = claim(false);
    c.manifest.kinds = vec![Kind::Blocks];
    let f = file("web", "SAMPLE1 web\n");
    let r = Live::start(sample(), &c, Files::path(&f.0), &Offer::desktop("en-GB", 800, 600), None, &Limits::default(), None);
    assert!(failed(r).contains("manifest"));
    // Web alone: the terminal app opens no session.
    c.manifest.kinds = vec![Kind::Web];
    let r = Live::start(sample(), &c, Files::path(&f.0), &terminal(), None, &Limits::default(), None);
    assert_eq!(failed(r), crate::preview::Label::DesktopOnly.text());
}

/// A switch of the kind of view (#1434): the plugin's `switching::switched` gives the new kind's
/// view, checked as that kind; a kind the app did not offer is refused and the view kept.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_session_switches_its_kind_of_view_to_one_offered() {
    // The terminal app offers blocks only: a switch to the web view is refused.
    let (_f, mut t) = live("web");
    let e = t.event(Event::Press("to-web", None)).unwrap_err();
    assert!(e.to_string().contains("did not offer"), "{e}");
    let mut a = Arena::default();
    t.view(&mut a);
    assert!(texts(&a).iter().any(|s| s.contains("a web view, in the desktop app")));
    drop(a);
    if !super::session::SEALED_WEB {
        return;
    }
    let (_f, r) = open_with("web", &Offer::desktop("en-GB", 800, 600), &Limits::default(), false);
    let (mut l, k) = r.unwrap();
    assert_eq!(k, Kind::Web);
    assert_eq!(l.event(Event::Message("blocks")).unwrap(), Next::Switch(Kind::Blocks));
    let mut a = Arena::default();
    l.view(&mut a);
    assert!(!a.blocks.iter().any(|b| matches!(b.block, B::Web { .. })));
    assert!(texts(&a).iter().any(|s| s.contains("a web view, in the desktop app")));
    drop(a);
    // A reply is for a web view only: the session's kind is blocks now.
    assert!(l.event(Event::Message("hello")).is_err());
    assert_eq!(l.event(Event::Press("to-web", None)).unwrap(), Next::Switch(Kind::Web));
    let mut a = Arena::default();
    l.view(&mut a);
    assert!(matches!(a.blocks[0].block, B::Web { .. }) && a.blocks.len() == 1);
    drop(a);
    // A switch to the kind shown is no switch.
    assert!(l.event(Event::Press("to-web", None)).is_err());
}

/// A proposal only from a plugin whose manifest says `edits = true`, and then under the host's
/// rule: one at a time, nothing else reaches the session until it is decided, decided once.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_proposal_needs_edits_and_waits_for_the_user() {
    let (_f, mut l) = live("table");
    let m = l.event(Event::Press("add", None)).unwrap_err().to_string();
    assert!(m.contains("Sample reader"), "{m}");
    let (_f, r) = open_with("table", &terminal(), &Limits::default(), true);
    let mut l = r.unwrap().0;
    let Next::Propose(p) = l.event(Event::Press("add", None)).unwrap() else { panic!() };
    assert_eq!(p.change, crate::preview::Change::Append(6));
    let mut bytes = Vec::new();
    l.proposed(0, &mut bytes).unwrap();
    assert_eq!(bytes, b"x\ty\n\n!");
}

/// Security review of the 0.2 sessions: what a plugin may not do without the user.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn nothing_asks_the_user_on_a_tick_or_a_frames_message() {
    let (_f, r) = open_with("nag", &terminal(), &Limits::default(), true);
    let mut l = r.unwrap().0;
    assert_eq!(l.event(Event::Tick).unwrap(), Next::Same, "no proposal on a tick");
    assert!(!Event::Tick.is_input(), "a tick keeps no session alive");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_cheap_tick_still_empties_the_fuel_store() {
    let (_f, r) = open_unhurried("nag", &Limits::default(), true);
    let mut l = r.unwrap().0;
    let mut n = 0;
    let e = loop {
        match l.event(Event::Tick) {
            Ok(_) => n += 1,
            Err(e) => break e,
        }
        assert!(n <= 2001, "a tick takes at least a twentieth of a call's fuel");
    };
    out_of_fuel(e);
    assert!(n >= 1900, "{n}");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_file_is_asked_for_only_where_it_can_be_picked_and_in_the_plugins_name() {
    let (_f, r) = open_with("pick", &terminal(), &Limits::default(), false);
    let mut l = r.unwrap().0;
    let Next::PickFile(p) = l.event(Event::Press("pick", None)).unwrap() else { panic!() };
    assert!(p.starts_with("Sample reader"), "{p}");
    let (_f, r) = open_with("pick", &Offer::desktop("en-GB", 800, 600), &Limits::default(), false);
    let mut l = r.unwrap().0;
    assert!(matches!(l.event(Event::Press("pick", None)), Err(PE::Failed(_))), "the desktop app has no picker for it yet");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn direction_characters_never_reach_the_apps_and_a_question_names_the_plugin() {
    let (_f, l) = live("bidi");
    let mut a = Arena::default();
    l.view(&mut a);
    for t in texts(&a) {
        assert!(!t.chars().any(content::unsafe_char), "{t:?}");
    }
    let q = a.head.ask.as_ref().unwrap();
    assert!(a.str(&q.question).starts_with("Sample reader"), "{}", a.str(&q.question));
    assert!(a.str(&a.head.status).starts_with("Sample reader"));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn what_the_apps_keep_of_one_block_is_bounded() {
    let (_f, r) = open_unhurried("big-tiles", &Limits::default(), false);
    let mut l = r.unwrap().0;
    let fetched = (0..5).take_while(|i| l.fetch(1, 0, Want::Tile(0, *i, 0)).is_ok()).count();
    assert_eq!(fetched, 4, "64 MiB kept: the fourth 20 MiB tile passes it, the fifth is refused");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_pages_own_blocks_are_fetched() {
    let (_f, mut l) = live("pager");
    l.fetch(1, 0, Want::Page(0)).unwrap();
    l.fetch(30, 0, Want::Lines(0..1)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["a line of a page"]);
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn what_the_apps_keep_is_counted_once_however_often_it_is_fetched() {
    let (_f, r) = open_unhurried("big-tiles", &Limits::default(), false);
    let mut l = r.unwrap().0;
    for _ in 0..10 {
        l.fetch(1, 0, Want::Tile(0, 0, 0)).unwrap();
    }
    // The same tile again and again: kept once, so three more still fit.
    for c in 1..4 {
        l.fetch(1, 0, Want::Tile(0, c, 0)).unwrap();
    }
    assert!(l.fetch(1, 0, Want::Tile(0, 4, 0)).is_err());
}

/// #1508: a page's text headers (1 MiB each) count, so paging through them ends at what is kept.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_pagers_pages_cannot_pass_what_is_kept() {
    // Each page: 24 headers of 1 MiB.
    let (fetched, stop) = pages_kept("big-pages");
    assert_eq!(fetched, 3, "the third page passes 64 MiB, the fourth is refused: {stop:?}");
}

/// The pages of `what` fetched before one is refused, and why it was. Its calls get time to
/// spare, past `CALL_TIME`: the count is what is kept, and an interpreter in a slow machine
/// (wasmi, #1198) takes seconds to make 24 MiB of text.
fn pages_kept(what: &str) -> (u64, PE) {
    let time = crate::test_limit(std::time::Duration::from_secs(60));
    let limits = Limits { deadline: time, ..Limits::default() };
    super::session::TEST_CALL_TIME.with(|t| t.set(Some(time)));
    let (_f, r) = open_with(what, &terminal(), &limits, false);
    super::session::TEST_CALL_TIME.with(|t| t.set(None));
    let mut l = r.unwrap_or_else(|e| panic!("{what}: {e}")).0;
    let mut n = 0;
    loop {
        match l.fetch(1, 0, Want::Page(n)) {
            Ok(()) => n += 1,
            Err(e) => {
                assert!(!matches!(e, PE::Capped(ref m) if m.contains("took too long")), "{what}: a page timed out, not refused: {e:?}");
                return (n, e);
            }
        }
        assert!(n < 24, "{what}: every page fetched");
    }
}

/// #1508: counted as it is kept. Control characters are replaced by ones three times as long.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn what_is_kept_is_counted_as_it_is_shown() {
    let (fetched, stop) = pages_kept("control-pages");
    assert_eq!(fetched, 1, "24 MiB sent is 72 MiB kept: the second page is refused: {stop:?}");
}

/// A plugin that fetches again, mixes kinds of fetch on one block and answers more than asked
/// is still held to what the apps keep.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn refetching_and_mixing_kinds_cannot_pass_what_is_kept() {
    let (_f, mut l) = live("wide-lines");
    let mut fetched = 0;
    for round in 0..200u64 {
        // Lines and hits by turns, the same range again and further ones.
        let want = if round % 2 == 0 { Want::Lines(0..1) } else { Want::Lines(round..round + 1) };
        match l.fetch(1, 0, want) {
            Ok(()) => fetched += 1,
            Err(_) => break,
        }
        let _ = l.fetch(1, 0, Want::Hits(0..1));
    }
    // Each line is 1 MiB: at most 64 distinct ones before the cap, however they were asked; half
    // the fetches ask for line 0 again, which counts once.
    assert!((120..=135).contains(&fetched), "{fetched} fetches");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_link_comes_back_as_it_was_shown() {
    let (_f, l) = live("links");
    let mut a = Arena::default();
    l.view(&mut a);
    let links: Vec<String> = a.spans.iter().filter_map(|s| s.link.as_ref().map(|t| a.str(t).to_string())).collect();
    assert_eq!(links, ["#Gr%C3%B6%C3%9Fe%2025%25", "https://example.org/%C3%A5"]);
    drop(a);
    // A control or direction character in a link: refused whole.
    assert!(failed(open("bad-link").1).contains("link"));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_pages_blocks_last_while_its_pager_does() {
    let (_f, mut l) = live("pager");
    l.fetch(1, 0, Want::Page(0)).unwrap();
    // A view that keeps the pager's revision keeps its pages.
    assert_eq!(l.event(Event::Press("redraw", None)).unwrap(), Next::View);
    l.fetch(30, 0, Want::Lines(0..1)).unwrap();
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_call_after_open_ends_at_two_seconds() {
    // Fuel for minutes: only the shorter deadline ends the loop.
    let limits = Limits { fuel: 1_000_000_000_000, ..Limits::default() };
    let (_f, r) = open_with("table", &terminal(), &limits, false);
    let mut l = r.unwrap().0;
    let e = l.event(Event::Press("slow", None)).unwrap_err();
    assert_eq!(e.to_string(), Error::TimedOut.to_string());
}

#[test]
fn at_most_four_preview_sessions_of_a_plugin_at_once() {
    let slots: Vec<_> = (0..MAX_SESSIONS).map(|_| session::Slot::take("four-only").unwrap()).collect();
    assert!(session::Slot::take("four-only").is_err());
    assert!(session::Slot::take("another").is_ok(), "counted per plugin");
    drop(slots);
    assert!(session::Slot::take("four-only").is_ok(), "a closed preview frees its place");
}

/// A plugin whose text never ends (empty text with a cursor one on each time, or the same
/// cursor) is stopped: the walk is bounded by its calls, its cursor and the one fuel store.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn text_that_never_ends_is_stopped() {
    for what in ["text-forever", "text-stuck"] {
        let f = file(what, &format!("SAMPLE1 {what}\n"));
        let mut l = Live::open_text_with(sample(), &claim(false), Files::path(&f.0), &threads_limits()).unwrap();
        let e = l.all_text().unwrap_err();
        // Stopped by its calls or its cursor, not the walk's time (#1760): with the deadline
        // through `test_limit` the walk's `TEXT_TIME` deadlines are minutes.
        let why = if what == "text-forever" { format!("after {} calls", session::TEXT_CALLS) } else { "does not grow".into() };
        assert!(matches!(&e, Error::Contract(m) if m.iter().any(|m| m.contains(&why))), "{what}: {e:?}");
    }
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn text_for_find_and_ask_comes_by_cursor() {
    let f = file("text", "SAMPLE1 text\nhead\nhello\tworld\n");
    let mut l = Live::open_text_with(sample(), &claim(false), Files::path(&f.0), &run::helper_limits()).unwrap();
    assert_eq!(l.all_text().unwrap(), "hello\tworld\nsample text");
}

pub(super) fn leb(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// A component holding one core module with one function of `nops` nops.
pub(super) fn component_with_a_function_of(nops: usize) -> Vec<u8> {
    let mut body = vec![0];
    body.extend(std::iter::repeat_n(0x01, nops));
    body.push(0x0b);
    component_with_body(&body)
}

/// A component holding one core module with one function () -> () of this body (its locals
/// and code).
pub(super) fn component_with_body(body: &[u8]) -> Vec<u8> {
    let mut code = vec![1];
    leb(body.len(), &mut code);
    code.extend_from_slice(body);
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    module.extend_from_slice(&[1, 4, 1, 0x60, 0, 0, 3, 2, 1, 0, 10]);
    leb(code.len(), &mut module);
    module.extend_from_slice(&code);
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    b.push(1);
    leb(module.len(), &mut b);
    b.extend_from_slice(&module);
    b
}

#[test]
fn a_function_too_large_to_compile_quickly_is_refused_before_compiling() {
    let Err(Error::Load(m)) = Plugin::load(
        &component_with_a_function_of(200 * 1024),
        &Limits::default(),
    ) else {
        panic!()
    };
    assert!(m.starts_with("a function of 200 KiB"), "{m}");
    // A small one passes the screen and fails only on the missing contract.
    let Err(Error::Load(m)) = Plugin::load(&component_with_a_function_of(10), &Limits::default())
    else {
        panic!()
    };
    assert!(m.contains("coxswain:preview/preview"), "{m}");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn reads_stay_inside_the_files_handed_in() {
    let f = file("reads", "SAMPLE1 reads\n");
    let idx = file("reads.idx", "companion");
    let files = Files::path(&f.0);
    files.add(crate::preview::Source::Path(idx.0.clone()));
    let (l, _) = Live::start(sample(), &claim(false), files, &terminal(), None, &Limits::default(), None).unwrap();
    let mut a = Arena::default();
    l.view(&mut a);
    assert_eq!(texts(&a), ["at end Some(0), past end None, near end Some(3), file 7 None None, file 1 Some(\"companion\")"]);
    drop(a);
    // Handed no companion, file 1 is not there.
    let (_f, l) = live("reads");
    let mut a = Arena::default();
    l.view(&mut a);
    assert!(texts(&a)[0].ends_with("file 1 None"), "{:?}", texts(&a));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_read_larger_than_the_contract_allows_stops_the_plugin() {
    assert!(capped(open("huge-read").1).contains("at most 1048576"));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn reads_cost_fuel() {
    // Enough fuel for the sample's own work on a small file, not for 1 MiB reads of a large one.
    let limits = Limits { fuel: 2_000_000, ..Limits::default() };
    assert!(open_with("table", &terminal(), &limits, false).1.is_ok());
    let big = file("big", &format!("SAMPLE1 text\n{}", "x".repeat(32 * 1024 * 1024)));
    let r = Live::start(sample(), &claim(false), Files::path(&big.0), &terminal(), None, &limits, None);
    assert_eq!(capped(r), Error::OutOfFuel.to_string());
}

/// A component whose only content is an import of `name`: an instance with one function `f`
/// (an instance with nothing in it would be satisfied by anything).
pub(super) fn component_importing(name: &str) -> Vec<u8> {
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    // Type section: one instance type declaring a function type () -> () and exporting `f` of it.
    let instance = [
        0x42, 2, 0x01, 0x40, 0x00, 0x01, 0x00, 0x04, 0x00, 1, b'f', 0x01, 0,
    ];
    b.extend_from_slice(&[7, instance.len() as u8 + 1, 1]);
    b.extend_from_slice(&instance);
    // Import section: `name` as an instance of that type.
    let mut import = vec![1, 0, name.len() as u8];
    import.extend_from_slice(name.as_bytes());
    import.extend_from_slice(&[0x05, 0]);
    b.push(10);
    b.push(import.len() as u8);
    b.extend_from_slice(&import);
    b
}

#[test]
fn a_component_importing_anything_else_is_refused_when_loaded() {
    for name in [
        "wasi:cli/environment@0.2.0",
        "wasi:filesystem/preopens@0.2.0",
        "wasi:sockets/tcp@0.2.0",
        "coxswain:preview/secret@0.2.0",
        "coxswain:plugin/host@0.1.0",
    ] {
        let Err(Error::Load(m)) = Plugin::load(&component_importing(name), &Limits::default())
        else {
            panic!("{name} loaded")
        };
        assert!(m.contains(name) && m.contains("import"), "{name}: {m}");
    }
}

/// A component holding one core module with two memories.
fn component_with_two_memories() -> Vec<u8> {
    let module = b"\0asm\x01\0\0\0\x05\x05\x02\x00\x01\x00\x01";
    let mut b = b"\0asm\x0d\x00\x01\x00".to_vec();
    b.push(1);
    b.push(module.len() as u8);
    b.extend_from_slice(module);
    b
}

#[test]
fn a_second_memory_is_refused_when_loaded() {
    let Err(Error::Load(m)) = Plugin::load(&component_with_two_memories(), &Limits::default())
    else {
        panic!()
    };
    assert!(m.contains("memor"), "{m}");
}

#[test]
fn what_is_no_component_or_too_large_is_refused() {
    assert!(matches!(
        Plugin::load(b"\0asm\x01\0\0\0", &Limits::default()),
        Err(Error::Load(_))
    ));
    assert!(matches!(
        Plugin::load(b"not wasm", &Limits::default()),
        Err(Error::Load(_))
    ));
    let small = Limits {
        wasm_bytes: 10,
        ..Limits::default()
    };
    assert_eq!(Plugin::load(&[0; 11], &small).err(), Some(Error::TooLarge));
}

/// `coxswain --plugin test`'s run of one file: the sample's own manifest picks the read by its
/// magic, hands in the companion beside it, opens a session for each app, fetches, and says what
/// the calls used.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_file_is_tried_as_coxswain_would_read_it() {
    let c = claim(false);
    let dir = std::env::temp_dir().join(format!("coxswain-plugin-try-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("a.any");
    std::fs::write(&f, "SAMPLE1 table\na\tb\n1\t2\n").unwrap();
    let limits = Limits::default();
    let t = install::try_file(&c.manifest, &c.dir, loaded(), &f, &limits);
    assert_eq!(t.read.as_deref(), Some("sample"));
    assert_eq!(t.missing, vec!["a.idx".to_string()]);
    assert!(t.failed.is_empty(), "{:?}", t.failed);
    assert!(t.shown.iter().any(|l| l.contains("table, 2 columns, 1 rows")), "{:?}", t.shown);
    assert!(t.shown.iter().any(|l| l.starts_with("text for Find and Ask")), "{:?}", t.shown);
    assert!(t.usage.fuel > 0 && t.usage.fuel < limits.fuel);
    assert!(t.usage.memory > 0 && t.usage.memory <= limits.memory);
    // A file no read takes is not handed to the plugin.
    std::fs::write(&f, "NOT A SAMPLE").unwrap();
    let t = install::try_file(&c.manifest, &c.dir, loaded(), &f, &limits);
    assert!(t.read.is_none() && !t.failed.is_empty() && t.usage.fuel == 0);
    // What breaks the contract is named, for each app.
    std::fs::write(&f, "SAMPLE1 app-button\n").unwrap();
    let t = install::try_file(&c.manifest, &c.dir, loaded(), &f, &limits);
    assert!(t.failed.iter().filter(|m| m.contains("app:")).count() == 2, "{:?}", t.failed);
    let _ = std::fs::remove_dir_all(&dir);
}

/// plugins/samples/tinygo, built by its build.sh, its path in COXSWAIN_TINYGO_PLUGIN: a component
/// from another language's toolchain, which imports WASI for its runtime (#1205). CI builds it on
/// Linux only, so elsewhere these tests pass without it.
fn tinygo() -> Option<&'static Plugin> {
    static P: OnceLock<Option<Plugin>> = OnceLock::new();
    P.get_or_init(|| {
        let Some(path) = std::env::var_os("COXSWAIN_TINYGO_PLUGIN") else {
            if cfg!(target_os = "linux") {
                panic!("COXSWAIN_TINYGO_PLUGIN: build plugins/samples/tinygo/build.sh and set it to the path it prints");
            }
            return None;
        };
        Some(Plugin::load(&std::fs::read(path).expect("read the TinyGo sample"), &Limits::default()).expect("load the TinyGo sample"))
    })
    .as_ref()
}

fn tinygo_claim() -> registry::Claim {
    let toml = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/samples/tinygo/plugin.toml")).unwrap();
    let manifest = manifest::parse(&toml).unwrap();
    registry::Claim { manifest, dir: std::env::temp_dir(), read: "tsv".into() }
}

/// The TinyGo sample's session on a file: its kind of what to do as the read's id; the first
/// view's texts, or the failure, and what the call used.
fn tinygo_run(kind: &str, body: &str) -> Option<(Result<Vec<String>, PE>, Usage)> {
    tinygo_with(kind, body, &Limits::default())
}

fn tinygo_with(kind: &str, body: &str, limits: &Limits) -> Option<(Result<Vec<String>, PE>, Usage)> {
    let t = tinygo()?;
    let f = file("a.tsv", body);
    let mut c = tinygo_claim();
    c.read = kind.into();
    match Live::start(t, &c, Files::path(&f.0), &terminal(), None, limits, None) {
        Ok((l, _)) => {
            let mut a = Arena::default();
            l.view(&mut a);
            let got = texts(&a);
            drop(a);
            Some((Ok(got), l.usage().clone()))
        }
        Err(e) => Some((Err(e), Usage::default())),
    }
}

fn text_of(p: Result<Vec<String>, PE>) -> String {
    p.unwrap().join("\n")
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_tinygo_component_previews_a_file() {
    let Some(t) = tinygo() else { return };
    let f = file("a.tsv", "name\tsize\na\t1\nb\t2\n");
    let (mut l, _) = Live::start(t, &tinygo_claim(), Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap();
    let mut a = Arena::default();
    l.view(&mut a);
    assert!(texts(&a).starts_with(&["name".to_string(), "size".to_string()]), "{:?}", texts(&a));
    let (id, revision) = a.blocks.iter().find_map(|b| matches!(b.block, B::Table { .. }).then_some((b.id, b.revision))).expect("a table");
    drop(a);
    l.fetch(id, revision, Want::Rows(0..10)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["a", "1", "b", "2"]);
}

/// A sample component from another language's SDK switches between its table and its web view
/// through Coxswain (#1711), in the cases of the program test
/// (`program::tests::a_program_switches_its_kind_of_view_to_one_offered`): a switch to the other
/// offered kind draws the sample's view of it, both ways; a refused switch asks the sample for no
/// view; a blocks view holding a web block is refused, the web view kept; an answer to `switched`
/// that is no view ends the session. The shipped sample (its read `read`) does the switch; the
/// rest runs under the read `switch-tests`, which only Coxswain's tests use (each sample's
/// `switch_tests` file): it counts the views asked for after a switch in the table's status, and
/// answers wrongly on purpose. Everything after the terminal app's refusal needs the desktop app's
/// web view for plugins, so runs only where `SEALED_WEB` is true (not macOS or Windows).
fn switches_its_view(p: &Plugin, dir: &str, ext: &str, read: &str, body: &str) {
    let toml = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../plugins/samples/{dir}/plugin.toml"))).unwrap();
    let manifest = manifest::parse(&toml).unwrap();
    let f = file(&format!("a.{ext}"), body);
    let start = |read: &str, o: &Offer| {
        let c = registry::Claim { manifest: manifest.clone(), dir: std::env::temp_dir(), read: read.into() };
        let (l, k) = Live::start(p, &c, Files::path(&f.0), o, None, &Limits::default(), None).unwrap();
        assert_eq!(k, Kind::Blocks, "{dir}: it opens at its table");
        l
    };
    let web = |l: &Live| {
        let mut a = Arena::default();
        l.view(&mut a);
        a.blocks.len() == 1 && matches!(a.blocks[0].block, B::Web { .. }) && a.serves == [(0, 0..u64::MAX)]
    };
    let table = |l: &Live| {
        let mut a = Arena::default();
        l.view(&mut a);
        let table = a.blocks.iter().any(|b| matches!(b.block, B::Table { .. }));
        (table, a.str(&a.head.status).to_string())
    };
    // The terminal app offers blocks only: the switch is refused, the sample is asked for no
    // view, and the table stays.
    for read in [read, "switch-tests"] {
        let mut t = start(read, &terminal());
        let e = t.event(Event::Press("web", None)).unwrap_err();
        assert!(e.to_string().contains("did not offer"), "{dir}: {e}");
        assert!(table(&t).0, "{dir}");
    }
    let mut t = start("switch-tests", &terminal());
    assert!(t.event(Event::Press("web", None)).is_err());
    assert_eq!(t.event(Event::Press("count", None)).unwrap(), Next::View);
    let (drawn, status) = table(&t);
    assert!(drawn && status.contains("switched 0 times"), "{dir}: {status}");
    if !super::session::SEALED_WEB {
        return;
    }
    let desktop = Offer::desktop("en-GB", 800, 600);
    // The shipped sample: its Web view button, then its page's Table button (the message
    // `blocks`), then the button again.
    let mut l = start(read, &desktop);
    assert_eq!(l.event(Event::Press("web", None)).unwrap(), Next::Switch(Kind::Web), "{dir}");
    assert!(web(&l), "{dir}");
    assert_eq!(l.event(Event::Message("blocks")).unwrap(), Next::Switch(Kind::Blocks), "{dir}");
    assert!(table(&l).0, "{dir}");
    assert_eq!(l.event(Event::Press("web", None)).unwrap(), Next::Switch(Kind::Web), "{dir}");
    assert!(web(&l), "{dir}");
    let mut l = start("switch-tests", &desktop);
    assert_eq!(l.event(Event::Press("web", None)).unwrap(), Next::Switch(Kind::Web), "{dir}");
    // A switch to the kind shown is refused before the sample is asked for a view.
    assert!(l.event(Event::Press("web", None)).is_err(), "{dir}");
    // A blocks view holding a web block is refused as a blocks view, and the web view kept.
    assert!(l.event(Event::Message("blocks-with-web")).is_err(), "{dir}");
    assert!(web(&l), "{dir}");
    // Back to the table: the third view asked for after a switch, not the fourth.
    assert_eq!(l.event(Event::Message("blocks")).unwrap(), Next::Switch(Kind::Blocks), "{dir}");
    let (drawn, status) = table(&l);
    assert!(drawn && status.contains("switched 3 times"), "{dir}: {status}");
    // An answer to `switched` that is no view (Go: none at all) ends the session.
    let mut l = start("switch-tests", &desktop);
    assert!(l.event(Event::Press("no-view", None)).is_err(), "{dir}");
    let e = l.event(Event::Press("web", None)).unwrap_err();
    assert!(e.to_string().contains("not running"), "{dir}: {e}");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn the_other_sdks_switch_to_their_web_view_and_back() {
    if let Some(p) = python() {
        switches_its_view(p, "python", "csv", "csv", "name,size\na,1\n");
    }
    if let Some(p) = js() {
        switches_its_view(p, "js", "csv", "csv", "name,size\na,1\n");
    }
    if let Some(p) = tinygo() {
        switches_its_view(p, "tinygo", "tsv", "tsv", "name\tsize\na\t1\n");
    }
}

/// plugins/samples/python, built by its build.sh with componentize-py, its path in
/// COXSWAIN_PYTHON_PLUGIN: a component with a whole Python inside (#1324), too large to compile
/// under `load`'s caps, so compiled as the child process would. CI builds it on Linux only, so
/// elsewhere, and locally without it, this test passes without it.
fn python() -> Option<&'static Plugin> {
    static P: OnceLock<Option<Plugin>> = OnceLock::new();
    P.get_or_init(|| {
        let Some(path) = std::env::var_os("COXSWAIN_PYTHON_PLUGIN") else {
            if cfg!(target_os = "linux") && std::env::var_os("CI").is_some() {
                panic!("COXSWAIN_PYTHON_PLUGIN: build plugins/samples/python/build.sh and set it to the path it prints");
            }
            return None;
        };
        Some(Plugin::load_as_child(&std::fs::read(path).expect("read the Python sample")).expect("compile the Python sample"))
    })
    .as_ref()
}

/// plugins/samples/js, built by its build.sh, its path in COXSWAIN_JS_PLUGIN: a componentize-js
/// (StarlingMonkey) component on the JavaScript SDK, which imports WASI for its runtime and is
/// past the in-process caps, so it is compiled under the child's. CI builds it on Linux only, so
/// elsewhere these tests pass without it.
fn js() -> Option<&'static Plugin> {
    static P: OnceLock<Option<Plugin>> = OnceLock::new();
    P.get_or_init(|| {
        let Some(path) = std::env::var_os("COXSWAIN_JS_PLUGIN") else {
            if cfg!(target_os = "linux") && std::env::var_os("CI").is_some() {
                panic!("COXSWAIN_JS_PLUGIN: build plugins/samples/js/build.sh and set it to the path it prints");
            }
            return None;
        };
        Some(Plugin::load_as_child(&std::fs::read(path).expect("read the JavaScript sample")).expect("load the JavaScript sample"))
    })
    .as_ref()
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_python_component_previews_a_file() {
    let Some(p) = python() else { return };
    let toml = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/samples/python/plugin.toml")).unwrap();
    let c = registry::Claim { manifest: manifest::parse(&toml).unwrap(), dir: std::env::temp_dir(), read: "csv".into() };
    let f = file("a.csv", "name,size\na,1\n\"b, c\",2\n");
    let (mut l, _) = Live::start(p, &c, Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap();
    let mut a = Arena::default();
    l.view(&mut a);
    let table = a.blocks.iter().find_map(|b| matches!(b.block, B::Table { .. }).then_some((b.id, b.revision))).expect("a table");
    drop(a);
    l.fetch(table.0, table.1, Want::Rows(0..10)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["a", "1", "b, c", "2"]);
    drop(a);
    // Reverse: a new revision, and a fetch of the old one is stale.
    assert_eq!(l.event(Event::Press("reverse", None)).unwrap(), Next::View);
    assert!(matches!(l.fetch(table.0, table.1, Want::Rows(0..10)), Err(PE::Stale)));
    let mut a = Arena::default();
    l.view(&mut a);
    let rev = a.blocks.iter().find(|b| b.id == table.0).unwrap().revision;
    drop(a);
    l.fetch(table.0, rev, Want::Rows(0..1)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["b, c", "2"]);
    drop(a);
    // Text for Find and Ask.
    let mut l = Live::open_text_with(p, &c, Files::path(&f.0), &run::helper_limits()).unwrap();
    assert_eq!(l.all_text().unwrap(), "a\t1\nb, c\t2\n");
}

/// A sample component from another language's SDK that implements `Parallel`: its text on threads
/// is its text from one session (a chunk a few lines, so every thread has work), and it was cut.
fn text_on_threads_from(p: &Plugin, dir: &str, ext: &str, kind: &str, sep: &str) {
    let toml = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../plugins/samples/{dir}/plugin.toml"))).unwrap();
    let c = registry::Claim { manifest: manifest::parse(&toml).unwrap(), dir: std::env::temp_dir(), read: kind.into() };
    assert!(p.parallel(), "the sample exports parallel");
    let body: String = std::iter::once(format!("name{sep}size\n")).chain((0..400).map(|i| format!("row {i}{sep}{i}\n"))).collect();
    let f = file(&format!("a.{ext}"), &body);
    let mut l = Live::open_text_with(p, &c, Files::path(&f.0), &threads_limits()).unwrap();
    let one = l.all_text().unwrap();
    let (many, spent) = parallel::text(p, kind, &Files::path(&f.0), &threads_limits(), parallel::THREADS, None).unwrap().expect("cut into chunks");
    assert!(spent.instances > 1, "{spent:?}");
    assert_eq!(many.replace("name\tsize\n", ""), one.replace("name\tsize\n", ""), "the same rows, in order");
    assert!(many.contains("row 399\t399\n"));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_tinygo_component_gives_its_text_on_threads() {
    let Some(p) = tinygo() else { return };
    text_on_threads_from(p, "tinygo", "tsv", "tsv", "\t");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_python_component_gives_its_text_on_threads() {
    let Some(p) = python() else { return };
    text_on_threads_from(p, "python", "csv", "csv", ",");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_javascript_component_gives_its_text_on_threads() {
    let Some(p) = js() else { return };
    text_on_threads_from(p, "js", "csv", "csv", ",");
}

/// wasmi's `SCALE` covers an interpreter: the JavaScript sample's open of 400 rows takes no more
/// of the contract's fuel in WebAssembly on wasmi than on wasmtime (wasmi charges it about 115
/// times over, the scale is 128; reads and WASI, which cost the same on both, left out). A wasmi,
/// StarlingMonkey or componentize-js that moves this needs a new `SCALE`.
#[cfg(wasmtime)]
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn the_javascript_sample_takes_no_more_fuel_on_wasmi() {
    let Some(path) = std::env::var_os("COXSWAIN_JS_PLUGIN") else {
        assert!(!(cfg!(target_os = "linux") && std::env::var_os("CI").is_some()), "COXSWAIN_JS_PLUGIN: build plugins/samples/js/build.sh and set it to the path it prints");
        return;
    };
    let wasm = std::fs::read(path).unwrap();
    let toml = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/samples/js/plugin.toml")).unwrap();
    let c = registry::Claim { manifest: manifest::parse(&toml).unwrap(), dir: std::env::temp_dir(), read: "csv".into() };
    let body: String = std::iter::once("name,size\n".to_string()).chain((0..400).map(|i| format!("row {i},{i}\n"))).collect();
    let f = file("a.csv", &body);
    let limits = Limits { deadline: crate::test_limit(std::time::Duration::from_secs(10)), ..run::helper_limits() };
    let used = |wasmi: bool| {
        let p = Plugin::load_as_child_in(wasmi, &wasm).unwrap();
        let l = Live::open_text_with(&p, &c, Files::path(&f.0), &limits).unwrap();
        let u = l.usage();
        assert!(u.host > 0 && u.host < u.fuel, "{wasmi}: host {} of {}", u.host, u.fuel);
        u.fuel - u.host
    };
    let (wasmi, wasmtime) = (used(true), used(false));
    assert!(wasmi <= wasmtime, "wasmi {wasmi}, wasmtime {wasmtime}: past SCALE");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_javascript_component_previews_a_file() {
    let Some(p) = js() else { return };
    let toml = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/samples/js/plugin.toml")).unwrap();
    let c = registry::Claim { manifest: manifest::parse(&toml).unwrap(), dir: std::env::temp_dir(), read: "csv".into() };
    let f = file("a.csv", "name,size\na,1\nb,2\nc,3\n");
    let (mut l, _) = Live::start(p, &c, Files::path(&f.0), &terminal(), None, &Limits::default(), None).unwrap();
    let mut a = Arena::default();
    l.view(&mut a);
    let (id, revision) = a.blocks.iter().find_map(|b| matches!(b.block, B::Table { .. }).then_some((b.id, b.revision))).expect("a table");
    assert!(texts(&a).contains(&"size".to_string()), "{:?}", texts(&a));
    drop(a);
    l.fetch(id, revision, Want::Rows(1..10)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["b", "2", "c", "3"]);
    drop(a);
    // Reverse: a new revision, and a fetch of the old one is stale.
    assert_eq!(l.event(Event::Press("reverse", None)).unwrap(), Next::View);
    assert!(matches!(l.fetch(id, revision, Want::Rows(0..10)), Err(PE::Stale)));
    let mut a = Arena::default();
    l.view(&mut a);
    let rev = a.blocks.iter().find(|b| b.id == id).unwrap().revision;
    drop(a);
    l.fetch(id, rev, Want::Rows(0..1)).unwrap();
    let mut a = Arena::default();
    l.chunk(&mut a);
    assert_eq!(texts(&a), ["c", "3"]);
    drop(a);
    // Its text for Find and Ask.
    let mut t = Live::open_text_with(p, &c, Files::path(&f.0), &Limits::default()).unwrap();
    assert_eq!(t.all_text().unwrap(), "name\tsize\na\t1\nb\t2\nc\t3\n");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn wasi_reaches_nothing_outside() {
    let Some((p, _)) = tinygo_run("probe", "") else {
        return;
    };
    let got = text_of(p);
    let lines: Vec<&str> = got.lines().collect();
    let say = |what: &str| {
        lines
            .iter()
            .find_map(|l| l.strip_prefix(&format!("{what}: ")))
            .unwrap_or_else(|| panic!("{what} missing from\n{got}"))
    };
    assert!(!got.contains("GOT IT"), "{got}");
    assert_eq!(say("preopens"), "0");
    for what in ["read /etc/passwd", "list /", "list .", "write /tmp"] {
        assert!(say(what).starts_with("refused"), "{what}: {got}");
    }
    assert_eq!(say("environment"), "0");
    assert_eq!(say("arguments"), "0");
    assert!(say("stdin").starts_with("0 bytes, EOF"), "{got}");
    for what in ["tcp socket", "udp socket", "name lookup"] {
        assert_eq!(say(what), "refused: access-denied", "{what}");
    }
    // The wall clock is frozen; randomness comes from the system.
    assert_eq!(say("wall clock"), "2000-01-01T00:00:00Z");
    assert!(say("random").starts_with("<nil> "), "{got}");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn stdout_and_stderr_are_kept_up_to_a_bound() {
    let Some((p, usage)) = tinygo_run("print", "") else {
        return;
    };
    assert_eq!(text_of(p), "printed");
    assert_eq!(usage.output.len(), super::engine::OUTPUT_KEPT);
    assert!(usage.output.starts_with(b"xxx"));
    // 4 MiB to each, all but what was kept dropped.
    assert_eq!(usage.output_dropped, (8 << 20) - super::engine::OUTPUT_KEPT as u64);
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_sleep_passes_at_once_on_the_plugins_own_clock() {
    // An hour on its clock, none on ours: the default deadline would stop a real one.
    let Some((p, _)) = tinygo_run("sleep", "") else {
        return;
    };
    let got = text_of(p);
    assert!(got.starts_with("slept 1h0m0.0000"), "{got}");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn the_sealed_wasi_keeps_its_limits() {
    let trap = |kind: &str, why: &str| {
        let Some((p, _)) = tinygo_run(kind, "") else {
            return;
        };
        let Err(PE::Capped(m)) = p else {
            panic!("{kind}: {p:?}")
        };
        assert!(m.contains(why), "{kind}: {m}");
    };
    trap("handles", "more than 10000 WASI handles");
    trap("random", "random bytes asked for");
    trap("exit", "the plugin exited");
    // WASI calls cost fuel: a loop of them ends as a loop in WebAssembly does.
    let limits = Limits { fuel: same_work(50_000_000), deadline: crate::test_limit(std::time::Duration::from_secs(10)), ..Limits::default() };
    let Some((p, _)) = tinygo_with("spin", "", &limits) else { return };
    assert!(matches!(p, Err(PE::Capped(m)) if m == Error::OutOfFuel.to_string()));
}

/// #1933: a scan asks what claims each file: the plugins folder is not looked at for each.
#[test]
fn claiming_many_files_looks_at_the_plugins_folder_once() {
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    let f = std::env::temp_dir().join("coxswain-claimed-by-none.txt");
    let before = registry::STAMPS.get();
    for _ in 0..10_000 {
        assert!(registry::claim(&f).is_none());
    }
    // Once a second, and again when another test installs meanwhile (not at all when another test
    // has just looked): never per file.
    let looks = registry::STAMPS.get() - before;
    assert!(looks < 1000, "{looks} looks for 10000 files");
}

/// #1206: with no plugin installed, what the apps do for plugins as they start, for each file
/// shown and for a scan makes no engine and no folder, reads config.toml no second time, and looks
/// at the plugins folder a fixed number of times, however many files there are.
#[test]
fn with_none_installed_plugins_cost_nothing() {
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    let root = install::folder().unwrap();
    assert!(install::list().is_empty(), "{root:?}: a test left a plugin there");
    registry::changed();
    let there = root.exists();
    let (looks, reads, engines) = (registry::STAMPS.get(), registry::SAVED.get(), ENGINES.get());
    // The apps' start (`registry::set`), the desktop app's page asking for its settings.
    registry::set(&Default::default());
    assert!(!registry::any());
    // A scan, and files the cursor comes to.
    assert_eq!(run::scan_started(&Default::default()), Some(vec![]));
    assert!(!run::scan_reads_some());
    let clock = std::time::Instant::now();
    for _ in 0..1_000 {
        assert!(registry::claim(std::path::Path::new("/nowhere/x.sample")).is_none());
    }
    assert_eq!(ENGINES.get(), engines);
    assert_eq!(registry::SAVED.get(), reads);
    // The settings, the scan, and the files once a second (`registry::RECHECK`).
    let most = 3 + clock.elapsed().as_secs() as usize;
    assert!(registry::STAMPS.get() - looks <= most, "{} looks", registry::STAMPS.get() - looks);
    assert_eq!(root.exists(), there);
}

/// #1826: a separate program installed (in the tests' own home) is handed the files its type is
/// given to, as a WebAssembly plugin is: claimed, and its preview runs through it, in the
/// sandbox where the system has one (untrusted, it runs nowhere else).
#[test]
fn an_installed_program_is_handed_a_file_it_claims() {
    // No program runs, or is installed, where there is none (#1703).
    if !sandbox::HAS {
        return;
    }
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    // The sample program (`examples/plugin_program.rs`), which CI builds beside the tests.
    let exe = format!("plugin_program{}", std::env::consts::EXE_SUFFIX);
    let built = std::env::current_exe().unwrap().ancestors().map(|a| a.join("examples").join(&exe)).find(|e| e.is_file());
    let built = built.unwrap_or_else(|| panic!("{exe} is built by `cargo build -p coxswain-core --example plugin_program`"));
    let src = std::env::temp_dir().join(format!("coxswain-program-claim-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&src);
    let pkg_dir = src.join("package");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::copy(&built, pkg_dir.join(&exe)).unwrap();
    let toml = format!(
        "[plugin]\nid = \"claimed-program\"\nname = \"Claimed program\"\npublisher = \"Coxswain tests\"\nversion = \"1.0.0\"\ncontract = \"0.2\"\nkind = \"program\"\nentry = \"{exe}\"\narch = [\"{}\"]\n[[reads]]\nid = \"lines\"\nname = \"Lines\"\nextensions = [\"cxprg\"]\n",
        std::env::consts::ARCH
    );
    std::fs::write(pkg_dir.join("plugin.toml"), toml).unwrap();
    // Gone however the test ends, so no later test finds it installed or chosen.
    struct Installed(PathBuf);
    impl Drop for Installed {
        fn drop(&mut self) {
            registry::set(&crate::config::PluginsConfig::default());
            let _ = install::remove("claimed-program");
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _installed = Installed(src.clone());
    let pkg = install::Package::read(&pkg_dir).unwrap();
    pkg.load().unwrap();
    pkg.install(true, None).unwrap();
    // A type no other test has: the registry is the process's, and a scan running meanwhile
    // hands the program what it claims.
    let f = src.join("notes.cxprg");
    let body = "first line\nsecond line\n";
    std::fs::write(&f, body).unwrap();
    assert!(registry::claim(&f).is_none(), "text: Coxswain's until its type is given to the program");
    let mut cfg = crate::config::PluginsConfig::default();
    cfg.types.insert("cxprg".into(), "claimed-program/lines".into());
    registry::set(&cfg);
    let c = registry::claim(&f).expect("the program claims it, chosen for .cxprg");
    assert_eq!((c.manifest.id.as_str(), c.manifest.kind, c.read.as_str()), ("claimed-program", manifest::Kind::Program, "lines"));
    let got = crate::preview::Session::open(Files::path(&f), &kind_of("claimed-program"), &terminal(), None);
    match sandbox::ready() {
        Ok(()) => {
            let crate::preview::Session::Plugin(mut l) = got.unwrap_or_else(|e| panic!("{e:?}")).0 else { panic!("not the program's session") };
            assert_eq!(l.plugin(), "Claimed program");
            let mut text = String::new();
            let mut at = Some(0);
            while let Some(c) = at {
                at = l.text(c, &mut text).unwrap();
            }
            assert_eq!(text, body, "read through the program");
        }
        // No sandbox here: untrusted, it does not run, and the preview says why.
        Err(why) => assert!(got.is_err(), "ran with no sandbox ({why})"),
    }
}

/// #1199: the sample installed (in the tests' own home) shows a sample file once its type is
/// given to it (a text file stays Coxswain's until then); the preview runs through it.
#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn an_installed_plugin_shows_and_reads_a_file_it_claims() {
    let _one = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    let wasm = std::path::PathBuf::from(std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").expect("COXSWAIN_SAMPLE_PLUGIN"));
    let pkg = install::Package::read(&wasm.with_file_name("sample-plugin")).expect("the sample's package beside it");
    pkg.load().unwrap();
    pkg.install(true, None).unwrap();
    let dir = std::env::temp_dir().join(format!("coxswain-plugin-claim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("numbers.smp");
    std::fs::write(&f, "SAMPLE1 table\na\tb\n1\t2\n").unwrap();
    let other = dir.join("notes.smp");
    std::fs::write(&other, "just words\n").unwrap();
    assert!(registry::claim(&f).is_none(), "text: Coxswain's until its type is given to the plugin");
    let mut cfg = crate::config::PluginsConfig::default();
    cfg.types.insert("smp".into(), "sample/smp".into());
    registry::set(&cfg);
    registry::claim(&f).expect("the sample claims it, chosen for .smp");
    assert!(registry::claim(&other).is_none(), "not its bytes");
    // The door's kind opens the session through the claim, as both apps do.
    let (s, _) = crate::preview::Session::open(Files::path(&f), &kind_of("sample"), &terminal(), None).unwrap();
    // #12: a session named for another plugin (the user chose another since) is refused, never
    // handed to the one that claims the file now.
    assert!(crate::preview::Session::open(Files::path(&f), &kind_of("another"), &terminal(), None).is_err());
    let crate::preview::Session::Plugin(mut l) = s else { panic!("{s:?}") };
    assert_eq!(l.plugin(), "Sample reader");
    let mut a = Arena::default();
    l.view(&mut a);
    assert!(a.blocks.iter().any(|b| matches!(b.block, B::Table { .. })));
    drop(a);
    let mut text = String::new();
    let mut at = Some(0);
    while let Some(c) = at {
        at = l.text(c, &mut text).unwrap();
    }
    assert!(text.ends_with("smp text"), "the read the type was given to: {text}");
    // The part turned off: the choice no longer stands.
    cfg.off.push("sample/smp".into());
    registry::set(&cfg);
    assert!(registry::claim(&f).is_none());
    registry::set(&crate::config::PluginsConfig::default());

    // #1288, Find and Ask: the store reads a file through the plugin only once it may take it,
    // reads again only what it can take, gives the files back to Coxswain's reader when the
    // plugin goes, and stops giving a plugin files after five failures in a scan.
    use crate::store::{Store, scan};
    use std::sync::atomic::AtomicBool;
    let docs = dir.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let launches = docs.join("launches.smp");
    std::fs::write(&launches, "SAMPLE1 table\nmission\tcrew\nOrbit\t3\n").unwrap();
    let note = docs.join("note.smp");
    std::fs::write(&note, "just plain words\n").unwrap();
    let words = docs.join("words.txt");
    std::fs::write(&words, "harbour schedule\n").unwrap();
    // A sample file inside an archive: read by Coxswain, never through a plugin.
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("packed.smp"), "SAMPLE1 table\nvoyage\tcrew\nSea\t2\n").unwrap();
    crate::archive::create(&docs.join("bundle.zip"), &[src.join("packed.smp")]).unwrap();
    let store = Store::open(&dir.join("search.db")).unwrap();
    let scfg = crate::config::SearchConfig { text_roots: vec![docs.clone()], archives: true, ..Default::default() };
    let go = AtomicBool::new(false);
    let names = |q: &str| store.search(q, None, 10).hits.iter().map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(names("mission"), ["launches.smp"], "Coxswain's own text first");
    assert!(names("smp").is_empty());
    store.put_chunk(&note);
    // Not chosen: the plugin may take only files without text, so nothing with text is read again.
    store.plugin_readers(&registry::readers().unwrap()).unwrap();
    assert_eq!((store.read_state(&launches), store.read_state(&words)), (Some(true), Some(true)), "a text file is not read again on install");
    // Chosen for .smp: its text files are read through it.
    let mut chosen = crate::config::PluginsConfig::default();
    chosen.types.insert("smp".into(), "sample/smp".into());
    registry::set(&chosen);
    crate::store::WATCHERS.with(|w| w.set(0));
    scan(&store, &scfg, &go).unwrap();
    // A Stop is watched for (#1202) on the file the plugin reads only, not on every file.
    assert_eq!(crate::store::WATCHERS.with(|w| w.get()), 1, "one watcher: launches.smp's");
    assert_eq!(names("smp"), ["launches.smp"], "the plugin's text, and none of the archive's member");
    assert!(names("mission").is_empty());
    assert_eq!(names("voyage").len(), 1, "the member read by Coxswain");
    assert_eq!(names("harbour"), ["words.txt"], "the rest as it was");
    assert_eq!(store.part_of(&launches).as_deref(), Some("sample/smp"));
    assert_eq!((store.part_of(&note), store.chunks_of(&note)), (None, 1), "read again, not taken by the plugin: its vectors kept");
    // Compare and a mail's attachments never run a plugin.
    assert!(crate::extract::text_of(&launches, 40, 1 << 20).is_some_and(|t| t.contains("mission")));
    // What plugins show not known (the plugins folder cannot be listed, config.toml did not
    // load): what they read stays as it is.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = install::folder().unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(&root).is_ok();
        scan(&store, &scfg, &go).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        // (A test run as root reads it anyway: nothing to prove then.)
        if !readable {
            assert_eq!(names("smp"), ["launches.smp"], "kept while the folder cannot be listed");
        }
    }
    // A file of its type that comes while not known is left unread, so the plugin gets it once
    // it is known again (Coxswain's reader would keep it from the plugin for good); the store
    // says why, once a scan.
    let fresh = docs.join("fresh.smp");
    std::fs::write(&fresh, "SAMPLE1 table
rocket	crew
Lift	4
").unwrap();
    registry::set_unknown();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(names("smp"), ["launches.smp"], "kept while config.toml does not load");
    assert_eq!(store.read_state(&fresh), None, "left for a scan that knows");
    // The sample's part told by first bytes takes only files that are not text: a text file is
    // read by Coxswain still, one that is not waits.
    let plain = docs.join("notes.txt");
    std::fs::write(&plain, "rocket notes\n").unwrap();
    let blob = docs.join("blob.zzq");
    std::fs::write(&blob, [0u8, 159, 146, 150, 0, 1, 2, 255, 254, 0]).unwrap();
    assert_eq!(crate::viewers::kind_of("blob.zzq", false), "text");
    registry::set_unknown();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(store.read_state(&plain), Some(true), "a text file is read by Coxswain");
    assert_eq!(store.read_state(&blob), None, "one that is not text waits");
    std::fs::remove_file(&plain).unwrap();
    std::fs::remove_file(&blob).unwrap();
    assert!(store.noted().iter().any(|(p, w)| p.is_none() && w == crate::store::NOTED[4].0), "{:?}", store.noted());
    // A plugin's plugin.toml that cannot be read: not known either.
    let broken = install::folder().unwrap().join("broken").join("1.0.0");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("plugin.toml"), "not a manifest").unwrap();
    registry::set(&chosen);
    assert!(registry::readers().is_none());
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(store.read_state(&fresh), None, "left while a plugin.toml cannot be read");
    std::fs::remove_dir_all(broken.parent().unwrap()).unwrap();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(store.part_of(&fresh).as_deref(), Some("sample/smp"), "read through the plugin once known");
    std::fs::remove_file(&fresh).unwrap();
    // The manifest's content raised: what the part read is read again, its passages dropped.
    store.put_chunk(&launches);
    let raised = dir.join("raised");
    std::fs::create_dir_all(&raised).unwrap();
    let pkg_dir = wasm.with_file_name("sample-plugin");
    std::fs::copy(pkg_dir.join("sample.wasm"), raised.join("sample.wasm")).unwrap();
    let toml = std::fs::read_to_string(pkg_dir.join("plugin.toml")).unwrap().replace("kind = \"wasm\"", "kind = \"wasm\"\ncontent = 2").replace("kinds = [\"web\", \"blocks\"]", "");
    std::fs::write(raised.join("plugin.toml"), toml).unwrap();
    install::Package::read(&raised).unwrap().install(true, None).unwrap();
    store.plugin_readers(&registry::readers().unwrap()).unwrap();
    assert_eq!((store.chunks_of(&launches), store.read_state(&launches)), (0, None), "dropped and waiting to be read");
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(names("smp"), ["launches.smp"]);
    // Five fuel loops and a sixth: the sixth is left unread, the plugin named once.
    for i in 0..6 {
        std::fs::write(docs.join(format!("loop{i}.smp")), "SAMPLE1 loop\n").unwrap();
    }
    scan(&store, &scfg, &go).unwrap();
    let unread = (0..6).filter(|i| store.read_state(&docs.join(format!("loop{i}.smp"))).is_none()).count();
    assert_eq!(unread, 2, "the fifth failure and the sixth file wait for the next scan");
    assert!(store.noted().iter().any(|(p, w)| p.as_deref() == Some("Sample reader") && w == crate::store::NOTED[3].0), "{:?}", store.noted());
    // A plugin's quick refusals do not count against it: five files it declines, then one it
    // reads, in one scan.
    let c = registry::claim(&launches).unwrap();
    run::scan_started(&scfg);
    for i in 0..5 {
        let no = docs.join(format!("no{i}.smp"));
        std::fs::write(&no, "SAMPLE1 error\n").unwrap();
        assert_eq!(run::text(&no, &c), run::Text::Read(None));
    }
    assert!(matches!(run::text(&launches, &c), run::Text::Read(Some(_))), "the good one is read");
    for i in 0..5 {
        std::fs::remove_file(docs.join(format!("no{i}.smp"))).unwrap();
    }
    // Files gone: their rows go; a file coming after (its id may be reused) has none.
    let rows = store.plugin_rows();
    for i in 0..6 {
        std::fs::remove_file(docs.join(format!("loop{i}.smp"))).unwrap();
    }
    scan(&store, &scfg, &go).unwrap();
    assert!(store.plugin_rows() < rows, "{} of {rows}", store.plugin_rows());
    let later = docs.join("later.txt");
    std::fs::write(&later, "afterwards\n").unwrap();
    scan(&store, &scfg, &go).unwrap();
    assert_eq!(store.part_of(&later), None);
    // The plugin removed: its files go back to Coxswain's reader.
    install::remove("sample").unwrap();
    registry::set(&crate::config::PluginsConfig::default());
    scan(&store, &scfg, &go).unwrap();
    assert!(names("smp").is_empty(), "its text gone");
    assert_eq!(names("mission"), ["launches.smp"], "Coxswain's text again");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The search helper's limits with its deadline through `test_limit` (#1759, #1760): a call's 2
/// seconds are wall time, and a part on a busy 4-core VM, beside the other tests, passed them. The
/// deadline only guards against a hang here; fuel and calls are the helper's own.
fn threads_limits() -> Limits {
    Limits { deadline: crate::test_limit(run::helper_limits().deadline), ..run::helper_limits() }
}

/// The sample's text on `threads` threads (#1202), in the search helper's limits.
fn parts(what: &str, body: &str, threads: usize, stop: Option<&std::sync::Arc<std::sync::atomic::AtomicBool>>) -> Result<Option<(String, parallel::Spent)>, Error> {
    let f = file(what, &format!("SAMPLE1 {what}\n{body}"));
    parallel::text(sample(), "sample", &Files::path(&f.0), &threads_limits(), threads, stop)
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn text_on_threads_is_the_text_one_instance_gives_in_the_same_order() {
    let body: String = (0..40).map(|i| format!("line {i}\tcell\n")).collect();
    let (one, one_spent) = parts("parts", &body, 1, None).unwrap().expect("cut into chunks");
    let (four, four_spent) = parts("parts", &body, parallel::THREADS, None).unwrap().unwrap();
    assert_eq!(one, body.to_uppercase(), "every chunk, in order");
    assert_eq!(four, one);
    // No more work on threads than on one, counted rather than timed (#1759: wall time against
    // one instance failed on a busy 4-core VM): 40 chunks are ten rounds, yet only `THREADS`
    // instances are made, so each is kept from round to round; the same calls; and no more fuel
    // than one instance takes, give or take an instance's warming up. That a round's parts run
    // at once is `a_stop_stops_every_part`'s proof (all `THREADS` calls in flight together); a
    // lost speed-up in later rounds is not proven here, as only a clock would show it.
    assert_eq!((one_spent.instances, four_spent.instances), (1, parallel::THREADS));
    assert_eq!(four_spent.calls, one_spent.calls);
    assert_eq!(one_spent.calls, 1 + 2 * 40, "split, then two calls a chunk");
    assert!(four_spent.fuel <= one_spent.fuel + one_spent.fuel / 10, "{four_spent:?} against {one_spent:?}");
    // A plugin that gives no chunks is read through a session, as before.
    assert_eq!(parts("table", &body, parallel::THREADS, None), Ok(None));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn chunks_that_overlap_fail_before_any_work() {
    let got = parts("parts-overlap", "a\nb\nc\n", parallel::THREADS, None);
    assert_eq!(got, Err(Error::Contract(vec!["chunk 1 starts before the chunk ahead of it ends".into()])));
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_failing_part_fails_the_file_on_threads_as_on_one() {
    let body = "1\n2\n3\n4\n5\n6\n";
    for threads in [1, parallel::THREADS] {
        assert_eq!(parts("parts-fail", body, threads, None), Err(Error::Plugin("chunk three refused".into())), "{threads}");
    }
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_stop_stops_every_part() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = Arc::new(AtomicBool::new(false));
    let f = file("parts-loop", "SAMPLE1 parts-loop\na\nb\nc\nd\ne\n");
    // Fuel without end and a deadline past the test's limit: only the Stop ends the parts in time
    // (and a broken Stop fails the test rather than hold it for ever).
    let limit = crate::test_limit(std::time::Duration::from_secs(10));
    let limits = Limits { fuel: u64::MAX / 1024, deadline: limit * 3, ..run::helper_limits() };
    let p = Plugin::load(&std::fs::read(sample_path()).unwrap(), &limits).unwrap();
    std::thread::scope(|s| {
        let run = s.spawn(|| parallel::text(&p, "sample", &Files::path(&f.0), &limits, parallel::THREADS, Some(&stop)));
        let began = std::time::Instant::now();
        while p.calls_in_flight() < parallel::THREADS {
            assert!(began.elapsed() < limit, "the parts did not start");
            std::thread::yield_now();
        }
        stop.store(true, Ordering::Relaxed);
        while !run.is_finished() {
            assert!(began.elapsed() < limit, "a part ran on after the Stop");
            std::thread::yield_now();
        }
        assert_eq!(run.join().unwrap(), Err(Error::TimedOut));
    });
    assert_eq!(p.calls_in_flight(), 0);
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_stop_leaves_the_file_for_a_later_scan_and_counts_no_failure() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    let _g = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    let f = file("parts", "SAMPLE1 parts\na\nb\n");
    let c = claim(false);
    run::scan_started(&crate::config::SearchConfig::default());
    let stopped = Arc::new(AtomicBool::new(true));
    for _ in 0..run::FAILURES + 1 {
        assert_eq!(crate::stop::during(&stopped, || run::text(&f.0, &c)), run::Text::Left { why: None });
    }
    assert_eq!(run::text(&f.0, &c), run::Text::Read(Some("A\nB\n".into())), "no failure counted: read once not stopped");
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn the_time_a_read_blocks_counts_against_the_deadline() {
    let f = file("read-loop", "SAMPLE1 read-loop\n");
    let mut i = sample().instance(Files::path(&f.0), &Limits::default()).unwrap();
    i.deadline(std::time::Duration::from_secs(1));
    i.slow_reads(std::time::Duration::from_millis(300));
    let r = i.open_text("sample");
    assert!(matches!(r, Err(Error::TimedOut)), "{r:?}");
    // Each read takes 0.3 s or more: the deadline passes during the fourth, so the fifth is the
    // last that may start. Counted ticks (one a read) let about ten through.
    assert!(i.reads() <= 5, "{} reads", i.reads());
}

#[test]
#[ignore = "needs a sample plugin: plugins/build.sh"]
fn a_stop_reaches_the_start_and_open_text() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let limit = crate::test_limit(std::time::Duration::from_secs(10));
    let limits = Limits { fuel: u64::MAX / 1024, deadline: limit * 3, ..run::helper_limits() };
    let p = Plugin::load(&std::fs::read(sample_path()).unwrap(), &limits).unwrap();
    // Set before: not even the start runs.
    let set = Arc::new(AtomicBool::new(true));
    let f = file("loop", "SAMPLE1 loop\n");
    assert_eq!(Live::open_text_stopped(&p, &claim(false), Files::path(&f.0), &limits, &[set]).unwrap_err(), Error::TimedOut);
    assert_eq!(p.calls_in_flight(), 0);
    // Set while `open-text` loops: it ends at the next tick.
    let stop = Arc::new(AtomicBool::new(false));
    std::thread::scope(|s| {
        let run = s.spawn(|| Live::open_text_stopped(&p, &claim(false), Files::path(&f.0), &limits, std::slice::from_ref(&stop)).map(drop));
        let began = std::time::Instant::now();
        while p.calls_in_flight() == 0 {
            assert!(began.elapsed() < limit, "open-text did not start");
            std::thread::yield_now();
        }
        stop.store(true, Ordering::Relaxed);
        while !run.is_finished() {
            assert!(began.elapsed() < limit, "open-text ran on after the Stop");
            std::thread::yield_now();
        }
        assert_eq!(run.join().unwrap(), Err(Error::TimedOut));
    });
}
