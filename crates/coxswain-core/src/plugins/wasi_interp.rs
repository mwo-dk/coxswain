//! The sealed WASI 0.2 of `wasi.rs` for the wasmi engine (`interp`), function for function: the
//! same answers, costs and bounds (`wasi.rs` has the table). The functions a plugin may import are
//! read from the same `wit-wasi` files, unstable ones left out as wasmtime leaves them out.

use super::cabi::{Ty, Val};
use super::engine::{CALL_FUEL, MAX_HANDLES, MAX_RANDOM, OUTPUT_KEPT};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// What a monotonic clock reading moves the clock on by, in nanoseconds (as `wasi.rs`).
const TICK_NS: u64 = 1000;
/// The wall clock's start: 2000-01-01T00:00:00Z.
const WALL_START: u64 = 946_684_800;
/// What `check-write` allows at once.
const WRITE_PERMIT: u64 = 64 * 1024;
/// `stream-error.closed`, `network.error-code.access-denied`: their case numbers.
const CLOSED: u32 = 1;
const ACCESS_DENIED: u32 = 1;

/// What a handle the host made stands for.
#[derive(Clone, Copy, PartialEq)]
enum Thing {
    Stdin,
    Output,
    Network,
    Wait(u64),
}

/// The sealed WASI of one instance.
#[derive(Default)]
pub(super) struct Wasi {
    fuel: u64,
    pub spent: u64,
    things: Vec<Option<Thing>>,
    free: Vec<u32>,
    handles: usize,
    clock: u64,
    pub output: Vec<u8>,
    pub dropped: u64,
}

/// A WASI function's failure: a trap with its reason, or out of fuel.
pub(super) enum Stop {
    Trap(String),
    OutOfFuel,
}

type R<T> = Result<T, Stop>;

fn gone<T>() -> R<T> {
    Err(Stop::Trap("no such handle".into()))
}

impl Wasi {
    pub fn new(fuel: u64) -> Wasi {
        Wasi { fuel, ..Wasi::default() }
    }

    /// A new call: its own budget, as large as the call's fuel.
    pub fn renew(&mut self, fuel: u64) {
        self.fuel = fuel;
        self.spent = 0;
    }

    fn cost(&mut self, bytes: u64) -> R<()> {
        let c = CALL_FUEL.saturating_add(bytes / 8);
        if c > self.fuel {
            self.spent += self.fuel;
            self.fuel = 0;
            return Err(Stop::OutOfFuel);
        }
        self.fuel -= c;
        self.spent += c;
        Ok(())
    }

    fn make(&mut self, t: Thing) -> R<Val> {
        if self.handles >= MAX_HANDLES {
            return Err(Stop::Trap(format!("more than {MAX_HANDLES} WASI handles at once")));
        }
        self.handles += 1;
        let rep = match self.free.pop() {
            Some(i) => {
                self.things[i as usize] = Some(t);
                i
            }
            None => {
                self.things.push(Some(t));
                self.things.len() as u32 - 1
            }
        };
        Ok(Val::Own(rep))
    }

    fn thing(&self, v: &Val) -> R<Thing> {
        match v {
            Val::Own(r) | Val::Borrow(r) => self.things.get(*r as usize).copied().flatten().map_or_else(gone, Ok),
            _ => gone(),
        }
    }

    fn until(&self, v: &Val) -> R<u64> {
        match self.thing(v)? {
            Thing::Wait(u) => Ok(u),
            _ => gone(),
        }
    }

    fn is(&self, v: &Val, t: Thing) -> R<()> {
        if self.thing(v)? == t { Ok(()) } else { gone() }
    }

    fn write(&mut self, n: u64, bytes: Option<&[u8]>) {
        let room = OUTPUT_KEPT - self.output.len();
        let kept = usize::try_from(n).unwrap_or(usize::MAX).min(room);
        match bytes {
            Some(b) => self.output.extend_from_slice(&b[..kept]),
            None => self.output.resize(self.output.len() + kept, 0),
        }
        self.dropped = self.dropped.saturating_add(n - kept as u64);
    }

    /// The plugin dropped a handle the host made (`[resource-drop]`), of any of its kinds.
    pub fn drop_handle(&mut self, rep: u32) -> R<()> {
        self.cost(0)?;
        match self.things.get_mut(rep as usize) {
            Some(t @ Some(_)) => {
                *t = None;
                self.free.push(rep);
                self.handles -= 1;
                Ok(())
            }
            _ => gone(),
        }
    }

    /// One WASI function: `iface` without its version (`wasi:io/streams`), `name` as the
    /// component names it (`[method]output-stream.write`).
    pub fn call(&mut self, iface: &str, name: &str, args: Vec<Val>) -> R<Option<Val>> {
        let arg = |i: usize| args.get(i).cloned().map_or_else(gone, Ok);
        let u64_at = |i: usize| match arg(i)? {
            Val::U64(x) => Ok(x),
            _ => gone(),
        };
        let closed = || Some(Val::err(Some(Val::case(CLOSED, None))));
        let denied = || Some(Val::err(Some(Val::case(ACCESS_DENIED, None))));
        let ok = |v: Option<Val>| Some(Val::ok(v));
        Ok(match (iface, name) {
            ("wasi:cli/environment", "get-environment" | "get-arguments") => {
                self.cost(0)?;
                Some(Val::List(vec![]))
            }
            ("wasi:cli/environment", "initial-cwd") => {
                self.cost(0)?;
                Some(Val::none())
            }
            ("wasi:cli/exit", "exit") => {
                self.cost(0)?;
                let how = if matches!(arg(0)?, Val::Variant(0, _)) { "success" } else { "failure" };
                return Err(Stop::Trap(format!("the plugin exited ({how})")));
            }
            ("wasi:cli/exit", "exit-with-code") => {
                self.cost(0)?;
                let Val::U8(code) = arg(0)? else { return gone() };
                return Err(Stop::Trap(format!("the plugin exited ({code})")));
            }
            ("wasi:cli/stdin", "get-stdin") => {
                self.cost(0)?;
                Some(self.make(Thing::Stdin)?)
            }
            ("wasi:cli/stdout", "get-stdout") | ("wasi:cli/stderr", "get-stderr") => {
                self.cost(0)?;
                Some(self.make(Thing::Output)?)
            }
            ("wasi:cli/terminal-stdin", "get-terminal-stdin") | ("wasi:cli/terminal-stdout", "get-terminal-stdout") | ("wasi:cli/terminal-stderr", "get-terminal-stderr") => {
                self.cost(0)?;
                Some(Val::none())
            }
            ("wasi:clocks/monotonic-clock", "now") => {
                self.cost(0)?;
                self.clock = self.clock.saturating_add(TICK_NS);
                Some(Val::U64(self.clock))
            }
            ("wasi:clocks/monotonic-clock", "resolution") => {
                self.cost(0)?;
                Some(Val::U64(TICK_NS))
            }
            ("wasi:clocks/monotonic-clock", "subscribe-instant") => {
                self.cost(0)?;
                let when = u64_at(0)?;
                Some(self.make(Thing::Wait(when))?)
            }
            ("wasi:clocks/monotonic-clock", "subscribe-duration") => {
                self.cost(0)?;
                let until = self.clock.saturating_add(u64_at(0)?);
                Some(self.make(Thing::Wait(until))?)
            }
            ("wasi:clocks/wall-clock", "now") => {
                self.cost(0)?;
                Some(Val::Record(vec![Val::U64(WALL_START + self.clock / 1_000_000_000), Val::U32((self.clock % 1_000_000_000) as u32)]))
            }
            ("wasi:clocks/wall-clock", "resolution") => {
                self.cost(0)?;
                Some(Val::Record(vec![Val::U64(0), Val::U32(TICK_NS as u32)]))
            }
            // A look is a clock reading: a plugin that spins on it sees time pass.
            ("wasi:io/poll", "[method]pollable.ready") => {
                self.cost(0)?;
                self.clock = self.clock.saturating_add(TICK_NS);
                Some(Val::Bool(self.until(&arg(0)?)? <= self.clock))
            }
            ("wasi:io/poll", "[method]pollable.block") => {
                self.cost(0)?;
                self.clock = self.clock.max(self.until(&arg(0)?)?);
                None
            }
            ("wasi:io/poll", "poll") => {
                let Val::List(waits) = arg(0)? else { return gone() };
                self.cost(waits.len() as u64 * 8)?;
                let until = waits.iter().map(|w| self.until(w)).collect::<R<Vec<u64>>>()?;
                let Some(&next) = until.iter().min() else {
                    return Err(Stop::Trap("poll of no pollables".into()));
                };
                self.clock = self.clock.max(next);
                Some(Val::List((0..until.len() as u32).filter(|&i| until[i as usize] <= self.clock).map(Val::U32).collect()))
            }
            ("wasi:io/streams", m) if m.starts_with("[method]input-stream.") => {
                self.cost(0)?;
                self.is(&arg(0)?, Thing::Stdin)?;
                match m {
                    "[method]input-stream.subscribe" => Some(self.make(Thing::Wait(0))?),
                    _ => closed(),
                }
            }
            ("wasi:io/streams", m) if m.starts_with("[method]output-stream.") => {
                self.is(&arg(0)?, Thing::Output)?;
                match m.trim_start_matches("[method]output-stream.") {
                    "check-write" => {
                        self.cost(0)?;
                        ok(Some(Val::U64(WRITE_PERMIT)))
                    }
                    "write" | "blocking-write-and-flush" => {
                        let Val::Bytes(b) = arg(1)? else { return gone() };
                        self.cost(b.len() as u64)?;
                        self.write(b.len() as u64, Some(&b));
                        ok(None)
                    }
                    "flush" | "blocking-flush" => {
                        self.cost(0)?;
                        ok(None)
                    }
                    "subscribe" => {
                        self.cost(0)?;
                        Some(self.make(Thing::Wait(0))?)
                    }
                    "write-zeroes" | "blocking-write-zeroes-and-flush" => {
                        self.cost(0)?;
                        let n = u64_at(1)?;
                        self.write(n, None);
                        ok(None)
                    }
                    // The only input stream is stdin, which is closed.
                    "splice" | "blocking-splice" => {
                        self.cost(0)?;
                        closed()
                    }
                    _ => return gone(),
                }
            }
            ("wasi:random/random", "get-random-bytes") | ("wasi:random/insecure", "get-insecure-random-bytes") => {
                let len = u64_at(0)?;
                self.cost(len.min(MAX_RANDOM + 1))?;
                Some(Val::Bytes(random(len)?))
            }
            ("wasi:random/random", "get-random-u64") | ("wasi:random/insecure", "get-insecure-random-u64") => {
                self.cost(0)?;
                Some(Val::U64(random_u64()?))
            }
            ("wasi:random/insecure-seed", "insecure-seed") => {
                self.cost(0)?;
                Some(Val::Record(vec![Val::U64(random_u64()?), Val::U64(random_u64()?)]))
            }
            ("wasi:filesystem/preopens", "get-directories") => {
                self.cost(0)?;
                Some(Val::List(vec![]))
            }
            ("wasi:sockets/instance-network", "instance-network") => {
                self.cost(0)?;
                Some(self.make(Thing::Network)?)
            }
            ("wasi:sockets/tcp-create-socket", "create-tcp-socket") | ("wasi:sockets/udp-create-socket", "create-udp-socket") => {
                self.cost(0)?;
                denied()
            }
            ("wasi:sockets/ip-name-lookup", "resolve-addresses") => {
                self.is(&arg(0)?, Thing::Network)?;
                let Val::String(name) = arg(1)? else { return gone() };
                self.cost(name.len() as u64)?;
                denied()
            }
            // The functions of handles that are never made: files, folder listings, sockets,
            // terminals, I/O errors. A plugin cannot name one, and each traps all the same.
            _ => return gone(),
        })
    }
}

/// The type of each WASI function `Wasi::call` answers, as WASI 0.2 declares it: a plugin that
/// declares another is refused when it loads. The others trap whatever they are given.
pub(super) fn expected(iface: &str, name: &str) -> Option<(Vec<Ty>, Option<Ty>)> {
    let own = || Ty::Own(0);
    let borrow = || Ty::Borrow(0);
    let list = |t: Ty| Ty::List(Box::new(t));
    let option = |t: Ty| Ty::Option(Box::new(t));
    let result = |ok: Option<Ty>, err: Ty| Ty::Result(ok.map(Box::new), Some(Box::new(err)));
    let stream_error = || Ty::Variant(vec![("last-operation-failed".into(), Some(own())), ("closed".into(), None)]);
    let error_code = || Ty::Enum(vec!["unknown".into(), "access-denied".into()]);
    let datetime = || Ty::Record(vec![("seconds".into(), Ty::U64), ("nanoseconds".into(), Ty::U32)]);
    let f = |p: Vec<Ty>, r: Option<Ty>| Some((p, r));
    match (iface, name) {
        ("wasi:cli/environment", "get-environment") => f(vec![], Some(list(Ty::Tuple(vec![Ty::String, Ty::String])))),
        ("wasi:cli/environment", "get-arguments") => f(vec![], Some(list(Ty::String))),
        ("wasi:cli/environment", "initial-cwd") => f(vec![], Some(option(Ty::String))),
        ("wasi:cli/exit", "exit") => f(vec![Ty::Result(None, None)], None),
        ("wasi:cli/exit", "exit-with-code") => f(vec![Ty::U8], None),
        ("wasi:cli/stdin", "get-stdin") | ("wasi:cli/stdout", "get-stdout") | ("wasi:cli/stderr", "get-stderr") => f(vec![], Some(own())),
        ("wasi:cli/terminal-stdin", "get-terminal-stdin") | ("wasi:cli/terminal-stdout", "get-terminal-stdout") | ("wasi:cli/terminal-stderr", "get-terminal-stderr") => f(vec![], Some(option(own()))),
        ("wasi:clocks/monotonic-clock", "now" | "resolution") => f(vec![], Some(Ty::U64)),
        ("wasi:clocks/monotonic-clock", "subscribe-instant" | "subscribe-duration") => f(vec![Ty::U64], Some(own())),
        ("wasi:clocks/wall-clock", "now" | "resolution") => f(vec![], Some(datetime())),
        ("wasi:io/poll", "[method]pollable.ready") => f(vec![borrow()], Some(Ty::Bool)),
        ("wasi:io/poll", "[method]pollable.block") => f(vec![borrow()], None),
        ("wasi:io/poll", "poll") => f(vec![list(borrow())], Some(list(Ty::U32))),
        ("wasi:io/streams", m) => match m {
            "[method]input-stream.read" | "[method]input-stream.blocking-read" => f(vec![borrow(), Ty::U64], Some(result(Some(list(Ty::U8)), stream_error()))),
            "[method]input-stream.skip" | "[method]input-stream.blocking-skip" => f(vec![borrow(), Ty::U64], Some(result(Some(Ty::U64), stream_error()))),
            "[method]input-stream.subscribe" | "[method]output-stream.subscribe" => f(vec![borrow()], Some(own())),
            "[method]output-stream.check-write" => f(vec![borrow()], Some(result(Some(Ty::U64), stream_error()))),
            "[method]output-stream.write" | "[method]output-stream.blocking-write-and-flush" => f(vec![borrow(), list(Ty::U8)], Some(result(None, stream_error()))),
            "[method]output-stream.flush" | "[method]output-stream.blocking-flush" => f(vec![borrow()], Some(result(None, stream_error()))),
            "[method]output-stream.write-zeroes" | "[method]output-stream.blocking-write-zeroes-and-flush" => f(vec![borrow(), Ty::U64], Some(result(None, stream_error()))),
            "[method]output-stream.splice" | "[method]output-stream.blocking-splice" => f(vec![borrow(), borrow(), Ty::U64], Some(result(Some(Ty::U64), stream_error()))),
            _ => None,
        },
        ("wasi:random/random", "get-random-bytes") | ("wasi:random/insecure", "get-insecure-random-bytes") => f(vec![Ty::U64], Some(list(Ty::U8))),
        ("wasi:random/random", "get-random-u64") | ("wasi:random/insecure", "get-insecure-random-u64") => f(vec![], Some(Ty::U64)),
        ("wasi:random/insecure-seed", "insecure-seed") => f(vec![], Some(Ty::Tuple(vec![Ty::U64, Ty::U64]))),
        ("wasi:filesystem/preopens", "get-directories") => f(vec![], Some(list(Ty::Tuple(vec![own(), Ty::String])))),
        ("wasi:sockets/instance-network", "instance-network") => f(vec![], Some(own())),
        ("wasi:sockets/tcp-create-socket", "create-tcp-socket") | ("wasi:sockets/udp-create-socket", "create-udp-socket") => {
            f(vec![Ty::Enum(vec!["ipv4".into(), "ipv6".into()])], Some(result(Some(own()), error_code())))
        }
        ("wasi:sockets/ip-name-lookup", "resolve-addresses") => f(vec![borrow(), Ty::String], Some(result(Some(own()), error_code()))),
        _ => None,
    }
}

fn random(len: u64) -> R<Vec<u8>> {
    if len > MAX_RANDOM {
        return Err(Stop::Trap(format!("{len} random bytes asked for, at most {MAX_RANDOM}")));
    }
    let mut b = vec![0; len as usize];
    getrandom::fill(&mut b).map_err(|e| Stop::Trap(e.to_string()))?;
    Ok(b)
}

fn random_u64() -> R<u64> {
    Ok(u64::from_le_bytes(random(8)?.try_into().unwrap_or_default()))
}

/// What a plugin may import of WASI: each interface of `wasi:cli/imports` (without its version)
/// with its functions and resources, read from the `wit-wasi` files wasmtime is linked with.
pub(super) fn sealed() -> &'static HashMap<String, HashSet<String>> {
    static S: OnceLock<HashMap<String, HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| {
        let files = [
            include_str!("../../wit-wasi/deps/cli.wit"),
            include_str!("../../wit-wasi/deps/clocks.wit"),
            include_str!("../../wit-wasi/deps/filesystem.wit"),
            include_str!("../../wit-wasi/deps/io.wit"),
            include_str!("../../wit-wasi/deps/random.wit"),
            include_str!("../../wit-wasi/deps/sockets.wit"),
        ];
        let mut all: HashMap<String, HashSet<String>> = HashMap::new();
        let mut world: Vec<String> = Vec::new();
        for text in files {
            scan(text, &mut all, &mut world);
        }
        all.retain(|k, _| world.contains(k));
        all
    })
}

/// Reads one WIT file's interfaces into `all`, and the interfaces its `imports` world names
/// into `world`. Anything marked `@unstable` is left out.
fn scan(text: &str, all: &mut HashMap<String, HashSet<String>>, world: &mut Vec<String>) {
    let mut package = "";
    let mut unstable = false;
    // What each open brace belongs to: an interface, a resource, the `imports` world, or other.
    let mut open: Vec<(&str, &str)> = Vec::new();
    let mut iface = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("//") || line.is_empty() {
            continue;
        }
        if line.starts_with('@') {
            unstable |= line.starts_with("@unstable");
            continue;
        }
        let skip = std::mem::take(&mut unstable) || open.iter().any(|o| o.0 == "skip");
        if let Some(p) = line.strip_prefix("package ") {
            package = p.trim_end_matches(';').split('@').next().unwrap_or("");
        } else if line == "}" {
            open.pop();
        } else if let Some(name) = line.strip_prefix("interface ").and_then(|l| l.strip_suffix(" {")) {
            iface = format!("{package}/{name}");
            if !skip {
                all.entry(iface.clone()).or_default();
            }
            open.push((if skip { "skip" } else { "interface" }, ""));
        } else if let Some(name) = line.strip_prefix("world ").and_then(|l| l.strip_suffix(" {")) {
            open.push((if name == "imports" { "world" } else { "other" }, ""));
        } else if let Some(name) = line.strip_prefix("resource ") {
            let (name, body) = match name.strip_suffix(" {") {
                Some(n) => (n, true),
                None => (name.trim_end_matches(';'), false),
            };
            let name = name.trim_start_matches('%');
            if !skip {
                all.entry(iface.clone()).or_default().insert(name.to_string());
            }
            if body {
                open.push((if skip { "skip" } else { "resource" }, name));
            }
        } else if line.ends_with('{') {
            open.push(("other", ""));
        } else if open.last().is_some_and(|o| o.0 == "world") {
            if let Some(i) = line.strip_prefix("import ").map(|l| l.trim_end_matches(';')).filter(|_| !skip) {
                let i = i.split('@').next().unwrap_or(i);
                world.push(if i.contains(':') { i.to_string() } else { format!("{package}/{i}") });
            }
        } else if !skip && let Some((name, rest)) = line.split_once(':').filter(|(n, _)| !n.contains(' ')) {
            // `%stream`: a name that is a WIT keyword, escaped; the component names it `stream`.
            let name = name.trim_start_matches('%');
            let rest = rest.trim();
            let func = match open.last() {
                Some(("resource", r)) if rest.starts_with("static func") => format!("[static]{r}.{name}"),
                Some(("resource", r)) if rest.starts_with("func") => format!("[method]{r}.{name}"),
                Some(("interface", _)) if rest.starts_with("func") => name.to_string(),
                _ => continue,
            };
            all.entry(iface.clone()).or_default().insert(func);
        } else if !skip && line.starts_with("constructor(") && let Some(("resource", r)) = open.last() {
            all.entry(iface.clone()).or_default().insert(format!("[constructor]{r}"));
        }
    }
}

#[cfg(test)]
#[test]
fn the_sealed_world_is_read_from_the_wit_files() {
    let s = sealed();
    let has = |i: &str, f: &str| s.get(i).is_some_and(|fs| fs.contains(f));
    assert!(has("wasi:io/streams", "[method]output-stream.blocking-write-and-flush"));
    assert!(has("wasi:io/streams", "output-stream"));
    assert!(has("wasi:cli/environment", "get-environment"));
    assert!(has("wasi:cli/exit", "exit-with-code"));
    assert!(has("wasi:filesystem/types", "[method]descriptor.open-at"));
    assert!(has("wasi:io/poll", "poll"));
    // A keyword escaped in the WIT (`%stream`), named plainly by the component.
    assert!(has("wasi:sockets/udp", "[method]udp-socket.stream"));
    // Unstable, as wasmtime leaves them out; and not in `imports`.
    assert!(!s.contains_key("wasi:clocks/timezone"));
    assert!(!has("wasi:sockets/network", "network-error-code"));
    assert!(!s.contains_key("wasi:cli/run"));
    assert!(!has("wasi:cli/environment", "f"));
}
