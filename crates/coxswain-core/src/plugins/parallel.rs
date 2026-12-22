//! Text for Find and Ask on several threads (#1202, `wit/parallel.wit`): one compiled plugin, a
//! sealed instance per thread, each with its own memory; `split` cuts file 0 into chunks, checked
//! before any work starts, and `work` gives each chunk's text. The chunks are worked a round of
//! `THREADS` at a time and joined in their order, by the rule `Live::all_text` keeps, so the text
//! is the one a single instance gives on the same chunks, whatever the number of threads.
//!
//! Caps: one call's fuel and deadline as a text session's; all the instances together take from
//! one store of fuel (a text session's), make at most `TEXT_CALLS` calls and have `TEXT_TIME`
//! deadlines of time. Memory: each instance the text session's cap, so at most `THREADS` times it
//! in all; the host keeps at most a round's text. A part that fails stops the parts after it,
//! as a Stop stops every part.

use super::content::plain_error;
use super::limits::{MAX_CHUNK, MAX_TEXT};
use super::session::{TEXT_CALLS, TEXT_TIME};
use super::wasm::{Instance, TANK_CALLS};
use super::{Error, Limits, Plugin};
use crate::preview::Files;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

/// Instances at once, at most: the same on every machine.
pub const THREADS: usize = 4;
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
        let took = self.fuel.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| Some(left - left.min(most))).map_or(0, |left| left.min(most));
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

/// One chunk's text, call by call from cursor 0, as `Live::all_text` checks each call. Stops
/// early once it holds more than `room`: the join stops inside this chunk, so no more is needed.
fn chunk(shared: &Shared, inst: &mut Instance, kind: &str, (offset, length): (u64, u64), room: usize) -> Result<Vec<String>, Error> {
    let (mut pieces, mut held, mut cursor) = (vec![], 0usize, Some(0u64));
    while let Some(at) = cursor {
        if held > room {
            break;
        }
        let (t, next) = shared.call(inst, |i| i.work(kind, offset, length, at))?.map_err(|m| Error::Plugin(plain_error(&m)))?;
        if t.len() > MAX_CHUNK {
            return Err(Error::Contract(vec![format!("text of more than {MAX_CHUNK} bytes in one call")]));
        }
        if next.is_some_and(|n| n <= at) {
            return Err(Error::Contract(vec!["a text cursor that does not grow".into()]));
        }
        held += t.len();
        pieces.push(t);
        cursor = next;
    }
    Ok(pieces)
}

/// A new instance for text on `files`, under `limits`, stopped by any of `stops`.
fn instance(plugin: &Plugin, files: &Files, limits: &Limits, stops: &[&Arc<AtomicBool>]) -> Result<Instance, Error> {
    let mut i = plugin.instance(files.clone(), limits)?;
    i.deadline(limits.deadline);
    for s in stops {
        i.stop_on(Arc::clone(s));
    }
    i.tank(0);
    Ok(i)
}

/// The text of file 0 for the manifest's read `kind` through `parallel`, on at most `threads`
/// instances (`THREADS` in the apps), stopped by `stop`. `None` when the plugin does not cut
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
        let got: Vec<Result<Vec<String>, Error>> = std::thread::scope(|s| {
            let handles: Vec<_> = parts
                .iter_mut()
                .zip(round)
                .enumerate()
                .map(|(at, ((inst, _), &c))| {
                    let (shared, flags) = (&shared, &flags);
                    std::thread::Builder::new().name("plugin-part".into()).spawn_scoped(s, move || {
                        let r = chunk(shared, inst, kind, c, room);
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
