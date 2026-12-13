//! A sealed WASI 0.2 (#1205): what other languages' toolchains import for their runtimes
//! (TinyGo, componentize-js, componentize-py, componentize-dotnet), given so that it reaches
//! nothing. The file handle (`host.read`) stays the only way in.
//!
//! | Interface | What a plugin gets |
//! | --- | --- |
//! | `cli/environment` | no variables, no arguments, no working folder |
//! | `cli/stdin` | a stream that is closed at once |
//! | `cli/stdout`, `cli/stderr` | streams into one buffer: the first [`OUTPUT_KEPT`] bytes are kept (`--plugin test` shows them), the rest counted and dropped |
//! | `cli/terminal-*` | no terminal |
//! | `cli/exit` | the call ends, as a trap |
//! | `clocks/monotonic-clock` | a clock of the plugin's own: 0 when the session starts, one microsecond more at each reading, and a wait passes at once, moving it on by the wait. No real time, so nothing can be timed |
//! | `clocks/wall-clock` | 1 January 2000, 00:00 UTC, plus that clock |
//! | `random/*` | the system's randomness, at most [`MAX_RANDOM`] bytes a call. TinyGo's runtime imports `random`, so without it its components do not load |
//! | `filesystem/preopens` | no folders; with no folder, no file can be opened |
//! | `sockets/*` | a network handle with which every socket and name lookup is refused (`access-denied`) |
//!
//! Handles of what cannot exist (a file, a folder listing, a socket, a terminal, an I/O error)
//! are never made, so their functions cannot be reached; each traps all the same. Every handle
//! the host does make is counted, at most [`MAX_HANDLES`] alive. Nothing here blocks: a wait
//! passes at once, so the deadline keeps counting in the plugin's own code. Every call costs fuel
//! ([`CALL_FUEL`], and one per 8 bytes it moves), from a budget as large as the call's fuel: the
//! host functions cannot reach the store's own, so a plugin may use up to twice its fuel, never
//! more.

use wasmtime::component::{Linker, Resource, ResourceTable};

pub(super) mod bindings {
    wasmtime::component::bindgen!({
        world: "coxswain:sealed-wasi/sealed",
        path: "wit-wasi",
        imports: { default: trappable },
        with: {
            "wasi:io/poll.pollable": super::Wait,
            "wasi:io/streams.input-stream": super::Stdin,
            "wasi:io/streams.output-stream": super::Output,
            "wasi:sockets/network.network": super::Network,
        },
    });
}

use bindings::wasi;

type WResult<T> = wasmtime::Result<T>;

/// What stdout and stderr keep, together.
pub const OUTPUT_KEPT: usize = 64 * 1024;
/// Random bytes one call may ask for.
pub const MAX_RANDOM: u64 = 1024 * 1024;
/// Handles the host has given that the plugin has not dropped.
pub const MAX_HANDLES: usize = 10_000;
/// What a monotonic clock reading moves the clock on by, in nanoseconds.
const TICK_NS: u64 = 1000;
/// The wall clock's start: 2000-01-01T00:00:00Z.
const WALL_START: u64 = 946_684_800;
/// What a call costs, as `host.read` does: about a thousand plain instructions.
pub const CALL_FUEL: u64 = 1000;

/// A wait (a pollable): ready once the plugin's clock is at `until`.
pub struct Wait {
    until: u64,
}
/// stdin: no data, closed.
pub struct Stdin;
/// stdout or stderr.
pub struct Output;
/// The network handle, with which nothing can be done.
pub struct Network;

/// The sealed WASI of one call.
pub struct Wasi {
    /// Fuel left for host calls, and what they used.
    fuel: u64,
    pub spent: u64,
    waits: ResourceTable,
    handles: usize,
    clock: u64,
    /// stdout and stderr, as written, up to `OUTPUT_KEPT`.
    pub output: Vec<u8>,
    /// What was written past it.
    pub dropped: u64,
}

impl Wasi {
    pub fn new(fuel: u64) -> Wasi {
        Wasi {
            fuel,
            spent: 0,
            waits: ResourceTable::new(),
            handles: 0,
            clock: 0,
            output: Vec::new(),
            dropped: 0,
        }
    }
}

impl Wasi {
    /// A new call of a session's: its own budget, as large as the call's fuel. What the session
    /// holds (its handles, its clock) stays.
    pub fn renew(&mut self, fuel: u64) {
        self.fuel = fuel;
        self.spent = 0;
    }
}

/// The trap for a function whose handle cannot exist.
fn gone<T>() -> WResult<T> {
    wasmtime::bail!("no such handle")
}

impl Wasi {
    /// A call's fuel: out of it is the same trap as running out in WebAssembly.
    fn cost(&mut self, bytes: u64) -> WResult<()> {
        let c = CALL_FUEL.saturating_add(bytes / 8);
        if c > self.fuel {
            self.spent += self.fuel;
            self.fuel = 0;
            return Err(wasmtime::Trap::OutOfFuel.into());
        }
        self.fuel -= c;
        self.spent += c;
        Ok(())
    }
    fn handle(&mut self) -> WResult<()> {
        if self.handles >= MAX_HANDLES {
            wasmtime::bail!("more than {MAX_HANDLES} WASI handles at once");
        }
        self.handles += 1;
        Ok(())
    }
    fn dropped(&mut self) -> WResult<()> {
        self.handles = self.handles.saturating_sub(1);
        Ok(())
    }
    /// A handle with nothing behind it: stdin, stdout, stderr, the network.
    fn plain<T: 'static>(&mut self) -> WResult<Resource<T>> {
        self.handle()?;
        Ok(Resource::new_own(0))
    }
    fn wait(&mut self, until: u64) -> WResult<Resource<Wait>> {
        self.handle()?;
        Ok(self.waits.push(Wait { until })?)
    }
    fn until(&self, w: &Resource<Wait>) -> WResult<u64> {
        Ok(self.waits.get(w)?.until)
    }
    /// A wait passes at once and moves the clock on to its end.
    fn waited(&mut self, w: &Resource<Wait>) -> WResult<()> {
        self.clock = self.clock.max(self.until(w)?);
        Ok(())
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
}

/// Links the sealed WASI into `linker`, for the plugin's store data `T`.
pub fn link<T: 'static>(linker: &mut Linker<T>, get: fn(&mut T) -> &mut Wasi) -> WResult<()> {
    bindings::Sealed::add_to_linker::<T, wasmtime::component::HasSelf<Wasi>>(
        linker,
        &bindings::LinkOptions::default(),
        get,
    )
}

fn random(len: u64) -> WResult<Vec<u8>> {
    if len > MAX_RANDOM {
        wasmtime::bail!("{len} random bytes asked for, at most {MAX_RANDOM}");
    }
    let mut b = vec![0; len as usize];
    getrandom::fill(&mut b).map_err(|e| wasmtime::format_err!("{e}"))?;
    Ok(b)
}

fn random_u64() -> WResult<u64> {
    Ok(u64::from_le_bytes(
        random(8)?.try_into().unwrap_or_default(),
    ))
}

impl wasi::cli::environment::Host for Wasi {
    fn get_environment(&mut self) -> WResult<Vec<(String, String)>> {
        self.cost(0)?;
        Ok(Vec::new())
    }
    fn get_arguments(&mut self) -> WResult<Vec<String>> {
        self.cost(0)?;
        Ok(Vec::new())
    }
    fn initial_cwd(&mut self) -> WResult<Option<String>> {
        self.cost(0)?;
        Ok(None)
    }
}

impl wasi::cli::exit::Host for Wasi {
    fn exit(&mut self, status: Result<(), ()>) -> WResult<()> {
        self.cost(0)?;
        let how = if status.is_ok() { "success" } else { "failure" };
        wasmtime::bail!("the plugin exited ({how})")
    }
    fn exit_with_code(&mut self, code: u8) -> WResult<()> {
        self.cost(0)?;
        wasmtime::bail!("the plugin exited ({code})")
    }
}

impl wasi::cli::stdin::Host for Wasi {
    fn get_stdin(&mut self) -> WResult<Resource<Stdin>> {
        self.cost(0)?;
        self.plain()
    }
}

impl wasi::cli::stdout::Host for Wasi {
    fn get_stdout(&mut self) -> WResult<Resource<Output>> {
        self.cost(0)?;
        self.plain()
    }
}

impl wasi::cli::stderr::Host for Wasi {
    fn get_stderr(&mut self) -> WResult<Resource<Output>> {
        self.cost(0)?;
        self.plain()
    }
}

impl wasi::cli::terminal_input::Host for Wasi {}
impl wasi::cli::terminal_output::Host for Wasi {}

impl wasi::cli::terminal_stdin::Host for Wasi {
    fn get_terminal_stdin(
        &mut self,
    ) -> WResult<Option<Resource<wasi::cli::terminal_input::TerminalInput>>> {
        self.cost(0)?;
        Ok(None)
    }
}

impl wasi::cli::terminal_stdout::Host for Wasi {
    fn get_terminal_stdout(
        &mut self,
    ) -> WResult<Option<Resource<wasi::cli::terminal_output::TerminalOutput>>> {
        self.cost(0)?;
        Ok(None)
    }
}

impl wasi::cli::terminal_stderr::Host for Wasi {
    fn get_terminal_stderr(
        &mut self,
    ) -> WResult<Option<Resource<wasi::cli::terminal_output::TerminalOutput>>> {
        self.cost(0)?;
        Ok(None)
    }
}

impl wasi::clocks::monotonic_clock::Host for Wasi {
    fn now(&mut self) -> WResult<u64> {
        self.cost(0)?;
        self.clock = self.clock.saturating_add(TICK_NS);
        Ok(self.clock)
    }
    fn resolution(&mut self) -> WResult<u64> {
        self.cost(0)?;
        Ok(TICK_NS)
    }
    fn subscribe_instant(&mut self, when: u64) -> WResult<Resource<Wait>> {
        self.cost(0)?;
        self.wait(when)
    }
    fn subscribe_duration(&mut self, d: u64) -> WResult<Resource<Wait>> {
        self.cost(0)?;
        self.wait(self.clock.saturating_add(d))
    }
}

impl wasi::clocks::wall_clock::Host for Wasi {
    fn now(&mut self) -> WResult<wasi::clocks::wall_clock::Datetime> {
        self.cost(0)?;
        Ok(wasi::clocks::wall_clock::Datetime {
            seconds: WALL_START + self.clock / 1_000_000_000,
            nanoseconds: (self.clock % 1_000_000_000) as u32,
        })
    }
    fn resolution(&mut self) -> WResult<wasi::clocks::wall_clock::Datetime> {
        self.cost(0)?;
        Ok(wasi::clocks::wall_clock::Datetime {
            seconds: 0,
            nanoseconds: TICK_NS as u32,
        })
    }
}

// Unstable (`clocks-timezone`), not linked: LinkOptions leaves it off.
impl wasi::clocks::timezone::Host for Wasi {
    fn display(
        &mut self,
        _: wasi::clocks::wall_clock::Datetime,
    ) -> WResult<wasi::clocks::timezone::TimezoneDisplay> {
        gone()
    }
    fn utc_offset(&mut self, _: wasi::clocks::wall_clock::Datetime) -> WResult<i32> {
        gone()
    }
}

impl wasi::io::error::Host for Wasi {}

impl wasi::io::poll::HostPollable for Wasi {
    // A look is a clock reading: a plugin that spins on it sees time pass, a tick each look.
    fn ready(&mut self, w: Resource<Wait>) -> WResult<bool> {
        self.cost(0)?;
        self.clock = self.clock.saturating_add(TICK_NS);
        Ok(self.until(&w)? <= self.clock)
    }
    fn block(&mut self, w: Resource<Wait>) -> WResult<()> {
        self.cost(0)?;
        self.waited(&w)
    }
    fn drop(&mut self, w: Resource<Wait>) -> WResult<()> {
        self.cost(0)?;
        self.waits.delete(w)?;
        self.dropped()
    }
}

impl wasi::io::poll::Host for Wasi {
    /// The waits that are due; when none is, the clock moves on to the nearest, so a poll never
    /// waits and never comes back empty.
    fn poll(&mut self, waits: Vec<Resource<Wait>>) -> WResult<Vec<u32>> {
        self.cost(waits.len() as u64 * 8)?;
        let until = waits
            .iter()
            .map(|w| self.until(w))
            .collect::<WResult<Vec<u64>>>()?;
        let Some(&next) = until.iter().min() else {
            wasmtime::bail!("poll of no pollables");
        };
        self.clock = self.clock.max(next);
        Ok((0..until.len() as u32)
            .filter(|&i| until[i as usize] <= self.clock)
            .collect())
    }
}

use wasi::io::streams::StreamError;

impl wasi::io::streams::HostInputStream for Wasi {
    fn read(&mut self, _: Resource<Stdin>, _: u64) -> WResult<Result<Vec<u8>, StreamError>> {
        self.cost(0)?;
        Ok(Err(StreamError::Closed))
    }
    fn blocking_read(
        &mut self,
        _: Resource<Stdin>,
        _: u64,
    ) -> WResult<Result<Vec<u8>, StreamError>> {
        self.cost(0)?;
        Ok(Err(StreamError::Closed))
    }
    fn skip(&mut self, _: Resource<Stdin>, _: u64) -> WResult<Result<u64, StreamError>> {
        self.cost(0)?;
        Ok(Err(StreamError::Closed))
    }
    fn blocking_skip(&mut self, _: Resource<Stdin>, _: u64) -> WResult<Result<u64, StreamError>> {
        self.cost(0)?;
        Ok(Err(StreamError::Closed))
    }
    fn subscribe(&mut self, _: Resource<Stdin>) -> WResult<Resource<Wait>> {
        self.cost(0)?;
        self.wait(0)
    }
    fn drop(&mut self, _: Resource<Stdin>) -> WResult<()> {
        self.cost(0)?;
        self.dropped()
    }
}

/// What `check-write` allows at once; the host takes more without complaint.
const WRITE_PERMIT: u64 = 64 * 1024;

impl wasi::io::streams::HostOutputStream for Wasi {
    fn check_write(&mut self, _: Resource<Output>) -> WResult<Result<u64, StreamError>> {
        self.cost(0)?;
        Ok(Ok(WRITE_PERMIT))
    }
    fn write(&mut self, _: Resource<Output>, b: Vec<u8>) -> WResult<Result<(), StreamError>> {
        self.cost(b.len() as u64)?;
        self.write(b.len() as u64, Some(&b));
        Ok(Ok(()))
    }
    fn blocking_write_and_flush(
        &mut self,
        _: Resource<Output>,
        b: Vec<u8>,
    ) -> WResult<Result<(), StreamError>> {
        self.cost(b.len() as u64)?;
        self.write(b.len() as u64, Some(&b));
        Ok(Ok(()))
    }
    fn flush(&mut self, _: Resource<Output>) -> WResult<Result<(), StreamError>> {
        self.cost(0)?;
        Ok(Ok(()))
    }
    fn blocking_flush(&mut self, _: Resource<Output>) -> WResult<Result<(), StreamError>> {
        self.cost(0)?;
        Ok(Ok(()))
    }
    fn subscribe(&mut self, _: Resource<Output>) -> WResult<Resource<Wait>> {
        self.cost(0)?;
        self.wait(0)
    }
    fn write_zeroes(&mut self, _: Resource<Output>, n: u64) -> WResult<Result<(), StreamError>> {
        self.cost(0)?;
        self.write(n, None);
        Ok(Ok(()))
    }
    fn blocking_write_zeroes_and_flush(
        &mut self,
        _: Resource<Output>,
        n: u64,
    ) -> WResult<Result<(), StreamError>> {
        self.cost(0)?;
        self.write(n, None);
        Ok(Ok(()))
    }
    // The only input stream is stdin, which is closed.
    fn splice(
        &mut self,
        _: Resource<Output>,
        _: Resource<Stdin>,
        _: u64,
    ) -> WResult<Result<u64, StreamError>> {
        self.cost(0)?;
        Ok(Err(StreamError::Closed))
    }
    fn blocking_splice(
        &mut self,
        _: Resource<Output>,
        _: Resource<Stdin>,
        _: u64,
    ) -> WResult<Result<u64, StreamError>> {
        self.cost(0)?;
        Ok(Err(StreamError::Closed))
    }
    fn drop(&mut self, _: Resource<Output>) -> WResult<()> {
        self.cost(0)?;
        self.dropped()
    }
}

impl wasi::io::streams::Host for Wasi {}

impl wasi::random::random::Host for Wasi {
    fn get_random_bytes(&mut self, len: u64) -> WResult<Vec<u8>> {
        self.cost(len.min(MAX_RANDOM + 1))?;
        random(len)
    }
    fn get_random_u64(&mut self) -> WResult<u64> {
        self.cost(0)?;
        random_u64()
    }
}

impl wasi::random::insecure::Host for Wasi {
    fn get_insecure_random_bytes(&mut self, len: u64) -> WResult<Vec<u8>> {
        self.cost(len.min(MAX_RANDOM + 1))?;
        random(len)
    }
    fn get_insecure_random_u64(&mut self) -> WResult<u64> {
        self.cost(0)?;
        random_u64()
    }
}

impl wasi::random::insecure_seed::Host for Wasi {
    fn insecure_seed(&mut self) -> WResult<(u64, u64)> {
        self.cost(0)?;
        Ok((random_u64()?, random_u64()?))
    }
}

impl wasi::filesystem::preopens::Host for Wasi {
    fn get_directories(
        &mut self,
    ) -> WResult<Vec<(Resource<wasi::filesystem::types::Descriptor>, String)>> {
        self.cost(0)?;
        Ok(Vec::new())
    }
}

impl wasi::filesystem::types::Host for Wasi {
    fn filesystem_error_code(
        &mut self,
        _: Resource<wasi::io::error::Error>,
    ) -> WResult<Option<wasi::filesystem::types::ErrorCode>> {
        gone()
    }
}

impl wasi::sockets::network::HostNetwork for Wasi {
    fn drop(&mut self, _: Resource<Network>) -> WResult<()> {
        self.cost(0)?;
        self.dropped()
    }
}

impl wasi::sockets::network::Host for Wasi {
    fn network_error_code(
        &mut self,
        _: Resource<wasi::io::error::Error>,
    ) -> WResult<Option<wasi::sockets::network::ErrorCode>> {
        gone()
    }
}

impl wasi::sockets::instance_network::Host for Wasi {
    fn instance_network(&mut self) -> WResult<Resource<Network>> {
        self.cost(0)?;
        self.plain()
    }
}

use wasi::sockets::network::{ErrorCode as NetError, IpAddressFamily};

impl wasi::sockets::tcp_create_socket::Host for Wasi {
    fn create_tcp_socket(
        &mut self,
        _: IpAddressFamily,
    ) -> WResult<Result<Resource<wasi::sockets::tcp::TcpSocket>, NetError>> {
        self.cost(0)?;
        Ok(Err(NetError::AccessDenied))
    }
}

impl wasi::sockets::udp_create_socket::Host for Wasi {
    fn create_udp_socket(
        &mut self,
        _: IpAddressFamily,
    ) -> WResult<Result<Resource<wasi::sockets::udp::UdpSocket>, NetError>> {
        self.cost(0)?;
        Ok(Err(NetError::AccessDenied))
    }
}

impl wasi::sockets::ip_name_lookup::Host for Wasi {
    fn resolve_addresses(
        &mut self,
        _: Resource<Network>,
        name: String,
    ) -> WResult<Result<Resource<wasi::sockets::ip_name_lookup::ResolveAddressStream>, NetError>>
    {
        self.cost(name.len() as u64)?;
        Ok(Err(NetError::AccessDenied))
    }
}

impl wasi::sockets::tcp::Host for Wasi {}
impl wasi::sockets::udp::Host for Wasi {}

// The functions of handles that are never made: files, folder listings, sockets, terminals, I/O
// errors. Unreachable (a plugin cannot name a handle it was never given), and a trap all the same.
#[allow(unused_variables)]
mod never_terminal_input {
    use super::bindings::wasi::cli::terminal_input::*;
    use super::{WResult, Wasi, gone};
    use wasmtime::component::Resource;

    impl HostTerminalInput for Wasi {
        fn drop(&mut self, rep: Resource<TerminalInput>) -> WResult<()> {
            gone()
        }
    }
}

#[allow(unused_variables)]
mod never_terminal_output {
    use super::bindings::wasi::cli::terminal_output::*;
    use super::{WResult, Wasi, gone};
    use wasmtime::component::Resource;

    impl HostTerminalOutput for Wasi {
        fn drop(&mut self, rep: Resource<TerminalOutput>) -> WResult<()> {
            gone()
        }
    }
}

#[allow(unused_variables)]
mod never_types {
    use super::bindings::wasi::filesystem::types::*;
    use super::{WResult, Wasi, gone};
    use wasmtime::component::Resource;

    impl HostDescriptor for Wasi {
        fn read_via_stream(
            &mut self,
            self_: Resource<Descriptor>,
            offset: Filesize,
        ) -> WResult<Result<Resource<InputStream>, ErrorCode>> {
            gone()
        }
        fn write_via_stream(
            &mut self,
            self_: Resource<Descriptor>,
            offset: Filesize,
        ) -> WResult<Result<Resource<OutputStream>, ErrorCode>> {
            gone()
        }
        fn append_via_stream(
            &mut self,
            self_: Resource<Descriptor>,
        ) -> WResult<Result<Resource<OutputStream>, ErrorCode>> {
            gone()
        }
        fn advise(
            &mut self,
            self_: Resource<Descriptor>,
            offset: Filesize,
            length: Filesize,
            advice: Advice,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn sync_data(&mut self, self_: Resource<Descriptor>) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn get_flags(
            &mut self,
            self_: Resource<Descriptor>,
        ) -> WResult<Result<DescriptorFlags, ErrorCode>> {
            gone()
        }
        fn get_type(
            &mut self,
            self_: Resource<Descriptor>,
        ) -> WResult<Result<DescriptorType, ErrorCode>> {
            gone()
        }
        fn set_size(
            &mut self,
            self_: Resource<Descriptor>,
            size: Filesize,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn set_times(
            &mut self,
            self_: Resource<Descriptor>,
            data_access_timestamp: NewTimestamp,
            data_modification_timestamp: NewTimestamp,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn read(
            &mut self,
            self_: Resource<Descriptor>,
            length: Filesize,
            offset: Filesize,
        ) -> WResult<Result<(Vec<u8>, bool), ErrorCode>> {
            gone()
        }
        fn write(
            &mut self,
            self_: Resource<Descriptor>,
            buffer: Vec<u8>,
            offset: Filesize,
        ) -> WResult<Result<Filesize, ErrorCode>> {
            gone()
        }
        fn read_directory(
            &mut self,
            self_: Resource<Descriptor>,
        ) -> WResult<Result<Resource<DirectoryEntryStream>, ErrorCode>> {
            gone()
        }
        fn sync(&mut self, self_: Resource<Descriptor>) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn create_directory_at(
            &mut self,
            self_: Resource<Descriptor>,
            path: String,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn stat(
            &mut self,
            self_: Resource<Descriptor>,
        ) -> WResult<Result<DescriptorStat, ErrorCode>> {
            gone()
        }
        fn stat_at(
            &mut self,
            self_: Resource<Descriptor>,
            path_flags: PathFlags,
            path: String,
        ) -> WResult<Result<DescriptorStat, ErrorCode>> {
            gone()
        }
        fn set_times_at(
            &mut self,
            self_: Resource<Descriptor>,
            path_flags: PathFlags,
            path: String,
            data_access_timestamp: NewTimestamp,
            data_modification_timestamp: NewTimestamp,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn link_at(
            &mut self,
            self_: Resource<Descriptor>,
            old_path_flags: PathFlags,
            old_path: String,
            new_descriptor: Resource<Descriptor>,
            new_path: String,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn open_at(
            &mut self,
            self_: Resource<Descriptor>,
            path_flags: PathFlags,
            path: String,
            open_flags: OpenFlags,
            flags: DescriptorFlags,
        ) -> WResult<Result<Resource<Descriptor>, ErrorCode>> {
            gone()
        }
        fn readlink_at(
            &mut self,
            self_: Resource<Descriptor>,
            path: String,
        ) -> WResult<Result<String, ErrorCode>> {
            gone()
        }
        fn remove_directory_at(
            &mut self,
            self_: Resource<Descriptor>,
            path: String,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn rename_at(
            &mut self,
            self_: Resource<Descriptor>,
            old_path: String,
            new_descriptor: Resource<Descriptor>,
            new_path: String,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn symlink_at(
            &mut self,
            self_: Resource<Descriptor>,
            old_path: String,
            new_path: String,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn unlink_file_at(
            &mut self,
            self_: Resource<Descriptor>,
            path: String,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn is_same_object(
            &mut self,
            self_: Resource<Descriptor>,
            other: Resource<Descriptor>,
        ) -> WResult<bool> {
            gone()
        }
        fn metadata_hash(
            &mut self,
            self_: Resource<Descriptor>,
        ) -> WResult<Result<MetadataHashValue, ErrorCode>> {
            gone()
        }
        fn metadata_hash_at(
            &mut self,
            self_: Resource<Descriptor>,
            path_flags: PathFlags,
            path: String,
        ) -> WResult<Result<MetadataHashValue, ErrorCode>> {
            gone()
        }
        fn drop(&mut self, rep: Resource<Descriptor>) -> WResult<()> {
            gone()
        }
    }
    impl HostDirectoryEntryStream for Wasi {
        fn read_directory_entry(
            &mut self,
            self_: Resource<DirectoryEntryStream>,
        ) -> WResult<Result<Option<DirectoryEntry>, ErrorCode>> {
            gone()
        }
        fn drop(&mut self, rep: Resource<DirectoryEntryStream>) -> WResult<()> {
            gone()
        }
    }
}

#[allow(unused_variables)]
mod never_error {
    use super::bindings::wasi::io::error::*;
    use super::{WResult, Wasi, gone};
    use wasmtime::component::Resource;

    impl HostError for Wasi {
        fn to_debug_string(&mut self, self_: Resource<Error>) -> WResult<String> {
            gone()
        }
        fn drop(&mut self, rep: Resource<Error>) -> WResult<()> {
            gone()
        }
    }
}

#[allow(unused_variables)]
mod never_udp {
    use super::bindings::wasi::sockets::udp::*;
    use super::{WResult, Wasi, gone};
    use wasmtime::component::Resource;

    impl HostUdpSocket for Wasi {
        fn start_bind(
            &mut self,
            self_: Resource<UdpSocket>,
            network: Resource<Network>,
            local_address: IpSocketAddress,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn finish_bind(&mut self, self_: Resource<UdpSocket>) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn stream(
            &mut self,
            self_: Resource<UdpSocket>,
            remote_address: Option<IpSocketAddress>,
        ) -> WResult<
            Result<
                (
                    Resource<IncomingDatagramStream>,
                    Resource<OutgoingDatagramStream>,
                ),
                ErrorCode,
            >,
        > {
            gone()
        }
        fn local_address(
            &mut self,
            self_: Resource<UdpSocket>,
        ) -> WResult<Result<IpSocketAddress, ErrorCode>> {
            gone()
        }
        fn remote_address(
            &mut self,
            self_: Resource<UdpSocket>,
        ) -> WResult<Result<IpSocketAddress, ErrorCode>> {
            gone()
        }
        fn address_family(&mut self, self_: Resource<UdpSocket>) -> WResult<IpAddressFamily> {
            gone()
        }
        fn unicast_hop_limit(
            &mut self,
            self_: Resource<UdpSocket>,
        ) -> WResult<Result<u8, ErrorCode>> {
            gone()
        }
        fn set_unicast_hop_limit(
            &mut self,
            self_: Resource<UdpSocket>,
            value: u8,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn receive_buffer_size(
            &mut self,
            self_: Resource<UdpSocket>,
        ) -> WResult<Result<u64, ErrorCode>> {
            gone()
        }
        fn set_receive_buffer_size(
            &mut self,
            self_: Resource<UdpSocket>,
            value: u64,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn send_buffer_size(
            &mut self,
            self_: Resource<UdpSocket>,
        ) -> WResult<Result<u64, ErrorCode>> {
            gone()
        }
        fn set_send_buffer_size(
            &mut self,
            self_: Resource<UdpSocket>,
            value: u64,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn subscribe(&mut self, self_: Resource<UdpSocket>) -> WResult<Resource<Pollable>> {
            gone()
        }
        fn drop(&mut self, rep: Resource<UdpSocket>) -> WResult<()> {
            gone()
        }
    }
    impl HostIncomingDatagramStream for Wasi {
        fn receive(
            &mut self,
            self_: Resource<IncomingDatagramStream>,
            max_results: u64,
        ) -> WResult<Result<Vec<IncomingDatagram>, ErrorCode>> {
            gone()
        }
        fn subscribe(
            &mut self,
            self_: Resource<IncomingDatagramStream>,
        ) -> WResult<Resource<Pollable>> {
            gone()
        }
        fn drop(&mut self, rep: Resource<IncomingDatagramStream>) -> WResult<()> {
            gone()
        }
    }
    impl HostOutgoingDatagramStream for Wasi {
        fn check_send(
            &mut self,
            self_: Resource<OutgoingDatagramStream>,
        ) -> WResult<Result<u64, ErrorCode>> {
            gone()
        }
        fn send(
            &mut self,
            self_: Resource<OutgoingDatagramStream>,
            datagrams: Vec<OutgoingDatagram>,
        ) -> WResult<Result<u64, ErrorCode>> {
            gone()
        }
        fn subscribe(
            &mut self,
            self_: Resource<OutgoingDatagramStream>,
        ) -> WResult<Resource<Pollable>> {
            gone()
        }
        fn drop(&mut self, rep: Resource<OutgoingDatagramStream>) -> WResult<()> {
            gone()
        }
    }
}

#[allow(unused_variables)]
mod never_tcp {
    use super::bindings::wasi::sockets::tcp::*;
    use super::{WResult, Wasi, gone};
    use wasmtime::component::Resource;

    impl HostTcpSocket for Wasi {
        fn start_bind(
            &mut self,
            self_: Resource<TcpSocket>,
            network: Resource<Network>,
            local_address: IpSocketAddress,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn finish_bind(&mut self, self_: Resource<TcpSocket>) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn start_connect(
            &mut self,
            self_: Resource<TcpSocket>,
            network: Resource<Network>,
            remote_address: IpSocketAddress,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn finish_connect(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<(Resource<InputStream>, Resource<OutputStream>), ErrorCode>> {
            gone()
        }
        fn start_listen(&mut self, self_: Resource<TcpSocket>) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn finish_listen(&mut self, self_: Resource<TcpSocket>) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn accept(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<
            Result<
                (
                    Resource<TcpSocket>,
                    Resource<InputStream>,
                    Resource<OutputStream>,
                ),
                ErrorCode,
            >,
        > {
            gone()
        }
        fn local_address(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<IpSocketAddress, ErrorCode>> {
            gone()
        }
        fn remote_address(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<IpSocketAddress, ErrorCode>> {
            gone()
        }
        fn is_listening(&mut self, self_: Resource<TcpSocket>) -> WResult<bool> {
            gone()
        }
        fn address_family(&mut self, self_: Resource<TcpSocket>) -> WResult<IpAddressFamily> {
            gone()
        }
        fn set_listen_backlog_size(
            &mut self,
            self_: Resource<TcpSocket>,
            value: u64,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn keep_alive_enabled(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<bool, ErrorCode>> {
            gone()
        }
        fn set_keep_alive_enabled(
            &mut self,
            self_: Resource<TcpSocket>,
            value: bool,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn keep_alive_idle_time(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<Duration, ErrorCode>> {
            gone()
        }
        fn set_keep_alive_idle_time(
            &mut self,
            self_: Resource<TcpSocket>,
            value: Duration,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn keep_alive_interval(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<Duration, ErrorCode>> {
            gone()
        }
        fn set_keep_alive_interval(
            &mut self,
            self_: Resource<TcpSocket>,
            value: Duration,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn keep_alive_count(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<u32, ErrorCode>> {
            gone()
        }
        fn set_keep_alive_count(
            &mut self,
            self_: Resource<TcpSocket>,
            value: u32,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn hop_limit(&mut self, self_: Resource<TcpSocket>) -> WResult<Result<u8, ErrorCode>> {
            gone()
        }
        fn set_hop_limit(
            &mut self,
            self_: Resource<TcpSocket>,
            value: u8,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn receive_buffer_size(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<u64, ErrorCode>> {
            gone()
        }
        fn set_receive_buffer_size(
            &mut self,
            self_: Resource<TcpSocket>,
            value: u64,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn send_buffer_size(
            &mut self,
            self_: Resource<TcpSocket>,
        ) -> WResult<Result<u64, ErrorCode>> {
            gone()
        }
        fn set_send_buffer_size(
            &mut self,
            self_: Resource<TcpSocket>,
            value: u64,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn subscribe(&mut self, self_: Resource<TcpSocket>) -> WResult<Resource<Pollable>> {
            gone()
        }
        fn shutdown(
            &mut self,
            self_: Resource<TcpSocket>,
            shutdown_type: ShutdownType,
        ) -> WResult<Result<(), ErrorCode>> {
            gone()
        }
        fn drop(&mut self, rep: Resource<TcpSocket>) -> WResult<()> {
            gone()
        }
    }
}

#[allow(unused_variables)]
mod never_ip_name_lookup {
    use super::bindings::wasi::sockets::ip_name_lookup::*;
    use super::{WResult, Wasi, gone};
    use wasmtime::component::Resource;

    impl HostResolveAddressStream for Wasi {
        fn resolve_next_address(
            &mut self,
            self_: Resource<ResolveAddressStream>,
        ) -> WResult<Result<Option<IpAddress>, ErrorCode>> {
            gone()
        }
        fn subscribe(
            &mut self,
            self_: Resource<ResolveAddressStream>,
        ) -> WResult<Resource<Pollable>> {
            gone()
        }
        fn drop(&mut self, rep: Resource<ResolveAddressStream>) -> WResult<()> {
            gone()
        }
    }
}
