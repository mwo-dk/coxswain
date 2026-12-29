//! Text for Find and Ask on several threads (#1202, `wit/parallel.wit`): one compiled plugin, a
//! sealed instance per thread, each with its own memory; `split` cuts file 0 into chunks, checked
//! before any work starts, and `work` gives each chunk's text. The chunks are worked a round of
//! `threads()` at a time and joined in their order, by the rule `Live::all_text` keeps, so the
//! text is the one a single instance gives on the same chunks, whatever the number of threads.
//!
//! Caps: one call's fuel and deadline as a text session's; all the instances together take from
//! one store of fuel (a text session's), make at most `TEXT_CALLS` calls and have `TEXT_TIME`
//! deadlines of time. Memory: each instance the text session's cap, so at most `THREADS` times it
//! in all. The parts of a round count their text together, and a part whose chunk begins past
//! the 16 MiB the join keeps stops. A part counts only the parts before it, so while an early
//! chunk is slow the later ones may each hold up to `MAX_TEXT` and a call's text: at worst the
//! host holds `THREADS` times 17 MiB, besides the join's own `MAX_TEXT`, about 84 MiB. A part that fails stops the parts after it, as a
//! Stop stops every part.
//!
//! The caveat: the parts of a round share the time and the fuel store, and a part after the
//! chunk where the join stops draws on them until it sees it is past the cut (at its next
//! call). So a plugin near those caps on one thread may pass them on several, and then fails
//! the file where one instance would have read it.

use super::content::plain_error;
use super::limits::{MAX_CHUNK, MAX_TEXT};
use super::session::{TEXT_CALLS, TEXT_TIME};
use super::engine::{Instance, TANK_CALLS};
use super::{Error, Limits, Plugin};
use crate::preview::Files;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

/// Instances at once, at most.
pub const THREADS: usize = 4;

/// Instances at once on this machine: `THREADS`, or fewer when it has fewer cores, so the parts
/// do not share one core and pass a deadline one instance would keep.
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(THREADS)
}
/// Chunks `split` may give.
pub const MAX_PARTS: u32 = 64;

/// What a run took, all its instances together: what the tests count.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Spent {
    pub fuel: u64,
    pub calls: usize,
    pub instances: usize,
}

/// What the instances share.
struct Shared {
    /// Fuel left in the one store.
    fuel: AtomicU64,
    calls: AtomicUsize,
    began: Instant,
    limits: Limits,
}

impl Shared {
    /// One call on `inst`: its fuel taken from the store (at most a call's worth) and what it did
    /// not use put back; refused once the calls or the time are used up.
    fn call<T>(&self, inst: &mut Instance, f: impl FnOnce(&mut Instance) -> Option<Result<T, Error>>) -> Result<T, Error> {
        let calls = self.calls.fetch_add(1, Ordering::Relaxed);
        if calls >= TEXT_CALLS || self.began.elapsed() > self.limits.deadline * TEXT_TIME {
            return Err(Error::Contract(vec![format!("text for Find and Ask not done after {calls} calls")]));
        }
        let most = self.limits.fuel;
        // A compare-and-swap loop: `fetch_update` is deprecated on new Rust, `try_update` too new
        // for the BSDs' packaged one.
        let mut left = self.fuel.load(Ordering::Relaxed);
        let took = loop {
            let took = left.min(most);
            match self.fuel.compare_exchange_weak(left, left - took, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break took,
                Err(now) => left = now,
            }
        };
        inst.tank(took);
        let r = f(inst);
        self.fuel.fetch_add(inst.tank_left(), Ordering::Relaxed);
        inst.tank(0);
        r.unwrap_or_else(|| Err(Error::Load("the plugin does not export parallel".into())))
    }
}

/// The chunks `split` gave, checked: at most `MAX_PARTS`, each at least a byte, in order, not
/// overlapping, within file 0 of `size` bytes. Every rule broken, as the contract checks do.
pub(super) fn checked(chunks: &[(u64, u64)], size: u64) -> Result<(), Error> {
    let mut problems = vec![];
    if chunks.len() > MAX_PARTS as usize {
        problems.push(format!("{} chunks, at most {MAX_PARTS}", chunks.len()));
    }
    let mut end = 0u64;
    for (i, &(offset, length)) in chunks.iter().enumerate() {
        // The first `MAX_PROBLEMS` are all that is reported: no work, no message, past them.
        if problems.len() >= super::content::MAX_PROBLEMS {
            break;
        }
        let Some(e) = offset.checked_add(length).filter(|&e| e <= size) else {
            problems.push(format!("chunk {i} ends past the file's {size} bytes"));
            continue;
        };
        if length == 0 {
            problems.push(format!("chunk {i} is empty"));
        }
        if offset < end {
            problems.push(format!("chunk {i} starts before the chunk ahead of it ends"));
        }
        end = end.max(e);
    }
    if problems.is_empty() {
        return Ok(());
    }
    problems.truncate(super::content::MAX_PROBLEMS);
    Err(Error::Contract(problems))
}

/// One chunk's text, call by call from cursor 0, as `Live::all_text` checks each call. `held`
/// is what each part of the round holds, this one's at `me`. Stops early once the text of the
/// parts before it and its own is more than `room`: the join stops at this chunk or before, so
/// no more of it is needed. The count only grows, so a part stopped is past the cut for good.
fn chunk(shared: &Shared, inst: &mut Instance, kind: &str, (offset, length): (u64, u64), room: usize, held: &[AtomicUsize], me: usize) -> Result<Vec<String>, Error> {
    let (mut pieces, mut cursor) = (vec![], Some(0u64));
    while let Some(at) = cursor {
        let upto: usize = held[..=me].iter().map(|h| h.load(Ordering::Relaxed)).sum();
        if upto > room {
            break;
        }
        let (t, next) = shared.call(inst, |i| i.work(kind, offset, length, at))?.map_err(|m| Error::Plugin(plain_error(&m)))?;
        if t.len() > MAX_CHUNK {
            return Err(Error::Contract(vec![format!("text of more than {MAX_CHUNK} bytes in one call")]));
        }
        if next.is_some_and(|n| n <= at) {
            return Err(Error::Contract(vec!["a text cursor that does not grow".into()]));
        }
        held[me].fetch_add(t.len(), Ordering::Relaxed);
        pieces.push(t);
        cursor = next;
    }
    Ok(pieces)
}

/// A new instance for text on `files`, under `limits`, stopped by any of `stops` from its start.
fn instance(plugin: &Plugin, files: &Files, limits: &Limits, stops: &[&Arc<AtomicBool>]) -> Result<Instance, Error> {
    let stops: Vec<Arc<AtomicBool>> = stops.iter().map(|s| Arc::clone(s)).collect();
    let mut i = plugin.instance_stopped(files.clone(), limits, &stops)?;
    i.deadline(limits.deadline);
    i.tank(0);
    Ok(i)
}

/// The text of file 0 for the manifest's read `kind` through `parallel`, on at most `threads`
/// instances (`threads()` in the apps), stopped by `stop`. `None` when the plugin does not cut
/// the file (it does not export `parallel`, or `split` gave fewer than two chunks): it is read
/// through a session as before.
pub fn text(plugin: &Plugin, kind: &str, files: &Files, limits: &Limits, threads: usize, stop: Option<&Arc<AtomicBool>>) -> Result<Option<(String, Spent)>, Error> {
    if !plugin.parallel() {
        return Ok(None);
    }
    let shared = Shared { fuel: AtomicU64::new(limits.fuel.saturating_mul(TANK_CALLS)), calls: AtomicUsize::new(0), began: Instant::now(), limits: limits.clone() };
    let outer: Vec<&Arc<AtomicBool>> = stop.into_iter().collect();
    // Each instance's own stop beside the caller's: a part that fails stops those after it.
    let mut parts: Vec<(Instance, Arc<AtomicBool>)> = vec![];
    let own = Arc::new(AtomicBool::new(false));
    let first = instance(plugin, files, limits, &[outer.as_slice(), &[&own]].concat())?;
    parts.push((first, own));
    let chunks = shared.call(&mut parts[0].0, |i| i.split(kind, MAX_PARTS))?.map_err(|m| Error::Plugin(plain_error(&m)))?;
    let size = files.open(0).and_then(|f| f.metadata()).map_err(|e| Error::Io(e.to_string()))?.len();
    checked(&chunks, size)?;
    if chunks.len() < 2 {
        return Ok(None);
    }
    let n = threads.clamp(1, THREADS).min(chunks.len());
    let mut out = String::new();
    for round in chunks.chunks(n) {
        // Made as the first round needs them, each on its own thread with its part.
        while parts.len() < round.len() {
            let own = Arc::new(AtomicBool::new(false));
            parts.push((instance(plugin, files, limits, &[outer.as_slice(), &[&own]].concat())?, own));
        }
        let room = MAX_TEXT - out.len();
        let flags: Vec<Arc<AtomicBool>> = parts.iter().map(|p| p.1.clone()).collect();
        let held: Vec<AtomicUsize> = round.iter().map(|_| AtomicUsize::new(0)).collect();
        let got: Vec<Result<Vec<String>, Error>> = std::thread::scope(|s| {
            let handles: Vec<_> = parts
                .iter_mut()
                .zip(round)
                .enumerate()
                .map(|(at, ((inst, _), &c))| {
                    let (shared, flags, held) = (&shared, &flags, &held);
                    std::thread::Builder::new().name("plugin-part".into()).spawn_scoped(s, move || {
                        let r = chunk(shared, inst, kind, c, room, held, at);
                        if r.is_err() {
                            // The parts after this one are of no use: the join stops here or before.
                            for f in &flags[at + 1..] {
                                f.store(true, Ordering::Relaxed);
                            }
                        }
                        r
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| match h {
                    Ok(h) => h.join().unwrap_or_else(|_| Err(Error::Trap("a part panicked".into()))),
                    Err(e) => Err(Error::Again(format!("no thread can be started for a part: {e}"))),
                })
                .collect()
        });
        // Joined in order, as one instance would have read them: the first failure or the cap
        // ends it.
        for r in got {
            for t in r? {
                if out.len() + t.len() > MAX_TEXT {
                    return Ok(Some((out, spent(&shared, limits, parts.len()))));
                }
                out.push_str(&t);
            }
        }
    }
    Ok(Some((out, spent(&shared, limits, parts.len()))))
}

fn spent(shared: &Shared, limits: &Limits, instances: usize) -> Spent {
    Spent { fuel: limits.fuel.saturating_mul(TANK_CALLS) - shared.fuel.load(Ordering::Relaxed), calls: shared.calls.load(Ordering::Relaxed), instances }
}

#[cfg(test)]
#[test]
fn checking_chunks_stops_at_the_first_problems() {
    // Every chunk is bad: the work must not grow with their number.
    let many = |n: usize| vec![(100u64, 1u64); n];
    let (few, lots) = (many(10_000), many(80_000));
    let run = |c: &[(u64, u64)]| {
        for _ in 0..2000 {
            match checked(std::hint::black_box(c), 10) {
                Err(Error::Contract(p)) => assert_eq!(p.len(), super::content::MAX_PROBLEMS),
                other => panic!("{other:?}"),
            }
        }
    };
    crate::assert_costs_at_most(3, || run(&few), || run(&lots));
}

#[cfg(test)]
#[test]
fn chunks_are_checked_before_any_work() {
    assert_eq!(checked(&[(0, 4), (4, 6)], 10), Ok(()));
    assert_eq!(checked(&[], 10), Ok(()));
    let problems = |c: &[(u64, u64)]| match checked(c, 10) {
        Err(Error::Contract(p)) => p,
        other => panic!("{other:?}"),
    };
    assert_eq!(problems(&[(0, 11)]), ["chunk 0 ends past the file's 10 bytes"]);
    assert_eq!(problems(&[(u64::MAX, 2)]), ["chunk 0 ends past the file's 10 bytes"], "no overflow");
    assert_eq!(problems(&[(0, 5), (4, 2)]), ["chunk 1 starts before the chunk ahead of it ends"]);
    assert_eq!(problems(&[(5, 2), (0, 2)]), ["chunk 1 starts before the chunk ahead of it ends"], "out of order");
    assert_eq!(problems(&[(3, 0)]), ["chunk 0 is empty"]);
    let many: Vec<_> = (0..=u64::from(MAX_PARTS)).map(|i| (i, 0)).collect();
    assert!(matches!(checked(&many, 1000), Err(Error::Contract(p)) if p[0] == "65 chunks, at most 64"));
}
