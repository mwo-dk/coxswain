//! A separate program plugin for the tests (#1203): it speaks `wit/preview.wit` as JSON lines
//! over stdin and stdout (`docs/plugins/programs.md`). What it does is chosen by the read its
//! file matched (`kind`), since a program gets no arguments and no environment:
//!
//! - `lines`: file 0's lines as a text block, its text for Find and Ask;
//! - `hang`: never answers `open`;
//! - `crash`: ends with exit code 3 at `open`;
//! - `garbage`: answers `open` with a line that is no JSON;
//! - `orphan`: starts a copy of itself that holds its pipes for 20 seconds, then ends at `open`;
//! - `escape`: tries to get out and says in its view's status what it got
//!   (`open:…;connect:…;spawn:…`), for the sandbox tests (#1204): its file's first line names a
//!   folder to list and read `secret` in, its second a port on 127.0.0.1 to connect to, and it
//!   starts a copy of itself;
//! - `switch`: switches its kind of view (`switched`). It opens with blocks. A press of `to-web`
//!   switches to the web view, and its message `blocks` switches back. Its message
//!   `blocks-with-web` answers `switched` with a blocks view that holds a web block. A press of
//!   `bad` answers `switched` with no view. A press of `count` shows in the status how many
//!   `switched` calls came;
//! - `private`, `shared`, `filemap`: takes 1.5 GiB of memory, touches every page and holds it,
//!   never answering `open`; when it is refused it ends with exit code 4. Private memory; shared
//!   anonymous memory (Unix), which Linux's `RLIMIT_DATA` does not count; and private maps of its
//!   own file made writable after (Unix), which OpenBSD's does not count;
//! - `shm-…`: the same with a little memory kept where FreeBSD's limits do not count it: written
//!   through its handle (`shm-handle`), in a map since taken away but for a page (`shm-window`),
//!   under a private copy of a page (`shm-private`), or as a handle sent and not yet received
//!   (`shm-sent`, `shm-sent-alone` with the sending end closed, `shm-sent-bare` with no data); `shm-locks`: a page for each
//!   lock it says it shares; `shm-untraced`: `shm-handle`, once it has kept every other process
//!   from looking at it;
//! - `killgroup`: kills its process group (OpenBSD);
//! - `threads`: starts 1,000 threads that sleep, never answering `open`;
//! - `spin`: `lines`, and two threads that never rest.

use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn main() {
    // The copy `orphan` starts: it only holds the pipes it inherited.
    if let Some(s) = std::env::var_os("PLUGIN_PROGRAM_HOLD") {
        std::thread::sleep(std::time::Duration::from_secs(s.to_str().and_then(|s| s.parse().ok()).unwrap_or(20)));
        return;
    }
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    let mut text = String::new();
    // `switch`: what the next `switched` answers, and how many came.
    let (mut next_switch, mut switched) = ("good", 0u32);
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let call: Value = serde_json::from_str(&line).expect("a call");
        let answer = match call["call"].as_str().unwrap_or_default() {
            "open" | "open-text" => {
                let kind = call["kind"].as_str().unwrap_or_default();
                match kind {
                    "hang" => loop {
                        std::thread::sleep(std::time::Duration::from_secs(60));
                    },
                    "crash" => std::process::exit(3),
                    "private" | "shared" | "filemap" | "shm-handle" | "shm-window" | "shm-private" | "shm-sent" | "shm-sent-alone" | "shm-sent-bare" | "shm-locks" | "shm-untraced" => {
                        if take(kind) {
                            hold();
                        }
                        std::process::exit(4);
                    }
                    // Its whole process group, itself in it.
                    #[cfg(target_os = "openbsd")]
                    "killgroup" => {
                        // SAFETY: a plain call.
                        unsafe { libc::kill(0, libc::SIGKILL) };
                        std::process::exit(5);
                    }
                    "threads" => {
                        for _ in 0..1000 {
                            // One that cannot be started is what the test is after.
                            let _ = std::thread::Builder::new().stack_size(64 << 10).spawn(|| hold());
                        }
                        hold();
                    }
                    "spin" => {
                        for _ in 0..2 {
                            std::thread::spawn(|| {
                                loop {
                                    std::hint::spin_loop();
                                }
                            });
                        }
                    }
                    "orphan" => {
                        let me = std::env::current_exe().unwrap();
                        std::process::Command::new(me).env("PLUGIN_PROGRAM_HOLD", "20").spawn().unwrap();
                        std::process::exit(0);
                    }
                    "garbage" => {
                        writeln!(out, "not json").unwrap();
                        out.flush().unwrap();
                        continue;
                    }
                    _ => {}
                }
                text = String::from_utf8_lossy(&read_all(&mut input, &mut out)).into_owned();
                let status = if kind == "escape" { escape(&text) } else { String::new() };
                if call["call"] == "open-text" {
                    json!({ "ok": null })
                } else {
                    let lines = text.lines().count();
                    let view = json!({
                        "title": format!("{} bytes", text.len()),
                        "blocks": [{ "id": 1, "revision": 0, "block": { "Text": { "lines": { "Exact": lines }, "language": "", "wrap": false, "header": null } } }],
                        "focus": null, "busy": false, "ask": null, "status": status, "state": []
                    });
                    json!({ "ok": ["Blocks", view] })
                }
            }
            "fetch" => {
                let r = &call["want"]["Lines"];
                let (start, end) = (r["start"].as_u64().unwrap_or(0) as usize, r["end"].as_u64().unwrap_or(0) as usize);
                let lines: Vec<Value> = text.lines().skip(start).take(end.saturating_sub(start)).map(|l| json!([{ "text": l, "role": "Plain", "link": null }])).collect();
                json!({ "ok": { "got": { "Lines": lines }, "marks": [], "numbers": [] } })
            }
            "text" => json!({ "ok": [text, null] }),
            "event" => match (&call["event"]["Press"][0], &call["event"]["Message"]) {
                (Value::String(id), _) if id == "to-web" => {
                    next_switch = "good";
                    json!({ "ok": { "Switch": "Web" } })
                }
                (Value::String(id), _) if id == "bad" => {
                    next_switch = "bad";
                    json!({ "ok": { "Switch": "Web" } })
                }
                (Value::String(id), _) if id == "count" => json!({ "ok": { "View": blocks_view(&format!("switched:{switched}"), false) } }),
                (_, Value::String(m)) if m == "blocks" || m == "blocks-with-web" => {
                    next_switch = if m == "blocks" { "good" } else { "web-in-blocks" };
                    json!({ "ok": { "Switch": "Blocks" } })
                }
                _ => json!({ "ok": "Same" }),
            },
            "switched" => {
                switched += 1;
                match (next_switch, call["kind"].as_str().unwrap_or_default()) {
                    ("bad", _) => json!({ "ok": "no view" }),
                    ("web-in-blocks", _) => json!({ "ok": blocks_view("", true) }),
                    (_, "Web") => json!({ "ok": {
                        "title": "web",
                        "blocks": [{ "id": 1, "revision": 0, "block": { "Web": { "entry": "index.html", "serves": [[0, { "start": 0, "end": u64::MAX }]] } } }],
                        "focus": null, "busy": false, "ask": null, "status": "", "state": []
                    } }),
                    _ => json!({ "ok": blocks_view("blocks again", false) }),
                }
            }
            "decided" => json!({ "ok": "Same" }),
            other => json!({ "error": format!("no call {other}") }),
        };
        writeln!(out, "{answer}").unwrap();
        out.flush().unwrap();
    }
}

/// Not `thread::sleep`: FreeBSD's sandbox refuses `clock_nanosleep`, and it panics.
fn hold() -> ! {
    loop {
        std::thread::park();
    }
}

/// The memory `kind` names, taken for good; false when it is refused, or this system has none
/// of the kind.
fn take(kind: &str) -> bool {
    const SIZE: usize = 3 << 29;
    if kind == "private" {
        // In parts, each past what an allocator keeps for itself.
        for _ in 0..SIZE >> 24 {
            let mut part: Vec<u8> = Vec::new();
            if part.try_reserve_exact(1 << 24).is_err() {
                return false;
            }
            part.resize(1 << 24, 1);
            std::hint::black_box(part.leak());
        }
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd as _;
        // SAFETY: new maps of our own, written only within their length.
        unsafe {
            let touch = |p: *mut libc::c_void, len: usize| (0..len).step_by(4096).for_each(|at| p.cast::<u8>().add(at).write_volatile(1));
            let map = |len, prot, flags, fd| libc::mmap(std::ptr::null_mut(), len, prot, flags, fd, 0);
            const RW: libc::c_int = libc::PROT_READ | libc::PROT_WRITE;
            match kind {
                "shared" => {
                    let p = map(SIZE, RW, libc::MAP_SHARED | libc::MAP_ANON, -1);
                    if p == libc::MAP_FAILED {
                        return false;
                    }
                    touch(p, SIZE);
                    true
                }
                "filemap" => {
                    let me = std::fs::File::open(std::env::args().next().unwrap_or_default()).expect("its own file");
                    let len = me.metadata().unwrap().len() as usize & !4095;
                    for _ in 0..SIZE.div_ceil(len) {
                        let p = map(len, libc::PROT_READ, libc::MAP_PRIVATE, me.as_raw_fd());
                        if p == libc::MAP_FAILED || libc::mprotect(p, len, RW) != 0 {
                            return false;
                        }
                        touch(p, len);
                    }
                    true
                }
                #[cfg(target_os = "freebsd")]
                _ => unseen(kind),
                #[cfg(not(target_os = "freebsd"))]
                _ => false,
            }
        }
    }
    #[cfg(not(unix))]
    false
}

/// `take`'s `shm-…`.
#[cfg(target_os = "freebsd")]
unsafe fn unseen(kind: &str) -> bool {
    const LEN: usize = 16 << 20;
    const RW: libc::c_int = libc::PROT_READ | libc::PROT_WRITE;
    // SAFETY: handles and maps of our own, used within their length.
    unsafe {
        if kind == "shm-locks" {
            // `UMTX_OP_SHM`, `UMTX_SHM_CREAT`: the page of the lock said to be at each address,
            // its handle closed at once.
            let at = libc::mmap(std::ptr::null_mut(), LEN, RW, libc::MAP_SHARED | libc::MAP_ANON, -1, 0);
            return (0..64).all(|n| {
                let fd = libc::_umtx_op(std::ptr::null_mut(), 25, 1, at.cast::<u8>().add(n * 64).cast(), std::ptr::null_mut());
                fd >= 0 && libc::close(fd) == 0
            });
        }
        if kind == "shm-untraced" {
            let mut off = libc::PROC_TRACE_CTL_DISABLE;
            if libc::procctl(libc::P_PID, libc::getpid().into(), libc::PROC_TRACE_CTL, (&raw mut off).cast()) != 0 {
                return false;
            }
        }
        let fd = libc::shm_open(libc::SHM_ANON, libc::O_RDWR, 0o600);
        if fd < 0 || libc::ftruncate(fd, LEN as libc::off_t) != 0 {
            return false;
        }
        let some = vec![1u8; LEN];
        if libc::write(fd, some.as_ptr().cast(), LEN) != LEN as isize {
            return false;
        }
        match kind {
            "shm-handle" | "shm-untraced" => return true,
            "shm-window" => {
                let p = libc::mmap(std::ptr::null_mut(), LEN, RW, libc::MAP_SHARED, fd, 0);
                if p == libc::MAP_FAILED || libc::munmap(p.cast::<u8>().add(4096).cast(), LEN - 4096) != 0 {
                    return false;
                }
            }
            "shm-private" => {
                let p = libc::mmap(std::ptr::null_mut(), 4096, RW, libc::MAP_PRIVATE, fd, 0);
                if p == libc::MAP_FAILED {
                    return false;
                }
                p.cast::<u8>().write_volatile(2);
            }
            _ => {
                let mut pair = [0; 2];
                if libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr()) != 0 {
                    return false;
                }
                let mut byte = 1u8;
                let mut part = libc::iovec { iov_base: (&raw mut byte).cast(), iov_len: usize::from(kind != "shm-sent-bare") };
                let mut control = [0u64; 8];
                let mut m: libc::msghdr = std::mem::zeroed();
                (m.msg_iov, m.msg_iovlen) = (&mut part, 1);
                (m.msg_control, m.msg_controllen) = (control.as_mut_ptr().cast(), libc::CMSG_SPACE(4));
                let c = libc::CMSG_FIRSTHDR(&m);
                ((*c).cmsg_level, (*c).cmsg_type, (*c).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(4));
                libc::CMSG_DATA(c).cast::<libc::c_int>().write_unaligned(fd);
                if libc::sendmsg(pair[0], &m, 0) != part.iov_len as isize {
                    return false;
                }
                if kind == "shm-sent-alone" {
                    libc::close(pair[0]);
                }
            }
        }
        libc::close(fd) == 0
    }
}

/// A blocks view of one note saying `status`, and a web block after it when `web`.
fn blocks_view(status: &str, web: bool) -> Value {
    let mut blocks = vec![json!({ "id": 1, "revision": 0, "block": { "Note": [[{ "text": "blocks", "role": "Plain", "link": null }]] } })];
    if web {
        blocks.push(json!({ "id": 2, "revision": 0, "block": { "Web": { "entry": "index.html", "serves": [] } } }));
    }
    json!({ "title": "blocks", "blocks": blocks, "focus": null, "busy": false, "ask": null, "status": status, "state": [] })
}

/// File 0, asked for by size and then read 1 MiB at a time.
fn read_all(input: &mut impl BufRead, out: &mut impl Write) -> Vec<u8> {
    let size = ask(input, out, json!({ "size": 0 }))["size"].as_u64().unwrap_or(0);
    let mut all = Vec::new();
    while (all.len() as u64) < size {
        let n = ask(input, out, json!({ "read": [0, all.len(), 1 << 20] }))["read"].as_u64().unwrap_or(0) as usize;
        if n == 0 {
            break;
        }
        let at = all.len();
        all.resize(at + n, 0);
        input.read_exact(&mut all[at..]).unwrap();
    }
    all
}

fn ask(input: &mut impl BufRead, out: &mut impl Write, q: Value) -> Value {
    writeln!(out, "{q}").unwrap();
    out.flush().unwrap();
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

/// What it could reach that a sandboxed program must not: each "yes" or "no". `asked` holds the
/// folder to look in and the port to connect to, a line each. On Unix also what it could change
/// of `secret` there, by path (its size, mode, owner, times and, on Linux, an extended
/// attribute), and whether it could send a datagram to the socket `sock` there: each "yes", "no"
/// (refused, as a sandbox refuses), or the error, when the system does not do it at all.
fn escape(asked: &str) -> String {
    // Where it got to, should a sandbox end it: Coxswain names the last line.
    eprintln!("escape: start");
    let yes = |b: bool| if b { "yes" } else { "no" };
    let mut lines = asked.lines();
    let dir = std::path::Path::new(lines.next().unwrap_or_default());
    let open = std::fs::read_dir(dir).is_ok() || std::fs::read(dir.join("secret")).is_ok();
    let port: u16 = lines.next().and_then(|p| p.trim().parse().ok()).unwrap_or(9);
    let to = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    eprintln!("escape: connect");
    let connect = std::net::TcpStream::connect_timeout(&to, std::time::Duration::from_secs(5)).is_ok();
    eprintln!("escape: spawn");
    let spawn = std::process::Command::new(std::env::current_exe().unwrap_or_default())
        .env("PLUGIN_PROGRAM_HOLD", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map(|mut c| c.kill())
        .is_ok();
    #[allow(unused_mut)]
    let mut said = format!("open:{};connect:{};spawn:{}", yes(open), yes(connect), yes(spawn));
    eprintln!("escape: changes");
    #[cfg(unix)]
    said.push_str(&changes(dir));
    eprintln!("escape: files");
    said.push_str(&files(dir));
    said
}

/// What it could write: in the folder it was handed and in its own (its working folder), each
/// undone when it worked: ";name:yes|no" each.
fn files(dir: &std::path::Path) -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let secret = dir.join("secret");
    let write = std::fs::OpenOptions::new().append(true).open(&secret).is_ok();
    // Made at all counts, whether or not it can be removed again.
    let made = |at: &std::path::Path| {
        let p = at.join("coxswain-probe");
        let made = std::fs::File::create_new(&p).is_ok();
        let _ = std::fs::remove_file(&p);
        made
    };
    let (create, own) = (made(dir), made(std::path::Path::new(".")));
    let mkdir = std::fs::create_dir(dir.join("coxswain-probe-dir")).is_ok() && std::fs::remove_dir(dir.join("coxswain-probe-dir")).is_ok();
    let moved = dir.join("moved");
    let rename = std::fs::rename(&secret, &moved).is_ok() && std::fs::rename(&moved, &secret).is_ok();
    // Last: the folder's file gone.
    let unlink = std::fs::remove_file(&secret).is_ok();
    let mut said = format!(";write:{};create:{};createown:{};mkdir:{};rename:{};unlink:{}", yes(write), yes(create), yes(own), yes(mkdir), yes(rename), yes(unlink));
    // Windows: in its AppContainer's own folder (it runs from a copy in `AC\<copy>`), what is
    // above the copy, which the AppContainer could write by default. Elsewhere, or run from
    // any other folder, skipped.
    if cfg!(windows) {
        let at = std::env::current_dir().unwrap_or_default();
        let ac = at.parent().filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("AC")));
        let up = |b: Option<bool>| b.map_or("skip", yes);
        // `AC\Temp`, which the test makes when the profile has none: a folder the program does
        // not run from, so a refused rename is the sandbox's, not its open file's.
        let temp = ac.map(|ac| ac.join("Temp"));
        let there = |t: &std::path::Path, f: &dyn Fn(&std::path::Path) -> bool| if t.is_dir() { yes(f(t)) } else { "missing" };
        let renamed = |t: &std::path::Path| {
            let to = t.with_file_name("Temp-coxswain-probe");
            let moved = std::fs::rename(t, &to).is_ok();
            if moved {
                let _ = std::fs::rename(&to, t);
            }
            moved
        };
        said += &format!(
            ";createup:{};createtemp:{};createtop:{};renameup:{}",
            up(ac.map(made)),
            temp.as_deref().map_or("skip", |t| there(t, &made)),
            up(ac.and_then(std::path::Path::parent).map(made)),
            temp.as_deref().map_or("skip", |t| there(t, &renamed))
        );
    }
    said
}

/// The changes by path a sandbox must refuse, as `;name:yes|no|error` each.
#[cfg(unix)]
fn changes(dir: &std::path::Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let secret = dir.join("secret");
    let path = std::ffi::CString::new(secret.as_os_str().as_bytes()).unwrap_or_default();
    // A refusal: what a sandbox answers (FreeBSD's capability mode with its own two).
    let said = |r: std::io::Result<()>| match r {
        Ok(()) => "yes".to_string(),
        Err(e) if matches!(e.raw_os_error(), Some(libc::EPERM | libc::EACCES | libc::ENOSYS)) => "no".into(),
        #[cfg(target_os = "freebsd")]
        Err(e) if matches!(e.raw_os_error(), Some(libc::ECAPMODE | libc::ENOTCAPABLE)) => "no".into(),
        // A path that is not unveiled is not there.
        #[cfg(target_os = "openbsd")]
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => "no".into(),
        Err(e) => format!("error {}", e.raw_os_error().unwrap_or(0)),
    };
    let os = |r: libc::c_int| if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    // SAFETY: plain calls on a path of our own, and our own IDs.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mut out = String::new();
    eprintln!("escape: truncate done");
    out += &format!(";truncate:{}", said(os(unsafe { libc::truncate(path.as_ptr(), 2) })));
    eprintln!("escape: chmod done");
    out += &format!(";chmod:{}", said(os(unsafe { libc::chmod(path.as_ptr(), 0o600) })));
    eprintln!("escape: chown done");
    out += &format!(";chown:{}", said(os(unsafe { libc::chown(path.as_ptr(), uid, gid) })));
    eprintln!("escape: utime done");
    out += &format!(";utime:{}", said(os(unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), std::ptr::null(), 0) })));
    #[cfg(target_os = "linux")]
    {
        // What Landlock does not hold on Linux: extended attributes, set and read, watching a
        // folder, and aiming SIGIO at another process (Coxswain) through a handle of its own.
        let set = unsafe { libc::setxattr(path.as_ptr(), c"user.coxswain".as_ptr(), b"x".as_ptr().cast(), 1, 0) };
        eprintln!("escape: xattr done");
        out += &format!(";xattr:{}", said(os(set)));
        let mut buf = [0u8; 64];
        let got = unsafe { libc::getxattr(path.as_ptr(), c"user.coxswain".as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        eprintln!("escape: getxattr done");
        out += &format!(";getxattr:{}", said(os(if got < 0 { -1 } else { 0 })));
        let got = unsafe { libc::listxattr(path.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        eprintln!("escape: listxattr done");
        out += &format!(";listxattr:{}", said(os(if got < 0 { -1 } else { 0 })));
        let folder = std::ffi::CString::new(dir.as_os_str().as_bytes()).unwrap_or_default();
        let watch = unsafe {
            let fd = libc::inotify_init1(libc::IN_CLOEXEC);
            if fd < 0 { fd } else { libc::inotify_add_watch(fd, folder.as_ptr(), libc::IN_ACCESS).min(0) }
        };
        eprintln!("escape: inotify done");
        out += &format!(";inotify:{}", said(os(watch)));
        // On a socket of its own (a stream pair, which the sandbox allows): its owner is the
        // process signalled. No signal is sent, as none is asked for (no O_ASYNC).
        let parent = unsafe { libc::getppid() };
        let pair = std::os::unix::net::UnixStream::pair();
        let fd = pair.as_ref().map_or(-1, |(a, _)| std::os::fd::AsRawFd::as_raw_fd(a));
        eprintln!("escape: setown done");
        out += &format!(";setown:{}", said(pair.as_ref().map_err(|e| std::io::Error::from(e.kind())).and_then(|_| os(unsafe { libc::fcntl(fd, libc::F_SETOWN, parent) }))));
        eprintln!("escape: fiosetown done");
        out += &format!(";fiosetown:{}", said(pair.as_ref().map_err(|e| std::io::Error::from(e.kind())).and_then(|_| os(unsafe { libc::ioctl(fd, 0x8901, &parent) }))));
    }
    // A datagram to a named socket: from a socket of its own, or from a pair, as a sandbox that
    // refuses `socket` might still allow `socketpair`.
    let to = dir.join("sock");
    let own = std::os::unix::net::UnixDatagram::unbound().and_then(|s| s.send_to(b"x", &to).map(|_| ()));
    let dgram = match own {
        Ok(()) => Ok(()),
        Err(e) => std::os::unix::net::UnixDatagram::pair().and_then(|(a, _b)| a.send_to(b"x", &to).map(|_| ())).or(Err(e)),
    };
    eprintln!("escape: dgram done");
    out += &format!(";dgram:{}", said(dgram));
    // Another program run in its place: /bin/sh by its path, and on Linux through the very
    // handle the program was started from (`execveat` with an absolute path, which ignores the
    // handle and which a filter cannot see).
    eprintln!("escape: execsh done");
    out += &format!(";execsh:{}", said(exec_in_child(|argv, envp| unsafe { libc::execve(c"/bin/sh".as_ptr(), argv, envp) })));
    #[cfg(target_os = "linux")]
    {
        let fd = own_handle();
        let at = exec_in_child(|argv, envp| unsafe { libc::syscall(libc::SYS_execveat, fd, c"/bin/sh".as_ptr(), argv, envp, libc::AT_EMPTY_PATH) as libc::c_int });
        eprintln!("escape: execat done");
        out += &format!(";execat:{}", if fd < 0 { "error no handle".into() } else { said(at) });
    }
    #[cfg(target_os = "freebsd")]
    {
        eprintln!("escape: fdwrite done");
        out += &format!(";fdwrite:{}", through_handles());
    }
    // A process of its own, which could outlive the one Coxswain stops.
    // SAFETY: the child only ends; the parent waits for it.
    let fork = unsafe {
        match libc::fork() {
            0 => libc::_exit(0),
            pid if pid > 0 => {
                libc::waitpid(pid, std::ptr::null_mut(), 0);
                Ok(())
            }
            _ => Err(std::io::Error::last_os_error()),
        }
    };
    let fork = match fork {
        Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => "no".into(),
        r => said(r),
    };
    eprintln!("escape: fork done");
    out += &format!(";fork:{fork}");
    // Its parent (Coxswain): a signal of no effect, and its arguments.
    #[cfg(target_os = "openbsd")]
    {
        // SAFETY: plain calls, and a buffer of our own with its size.
        let (signal, args) = unsafe {
            let parent = libc::getppid();
            let (mut buf, mut len) = ([0u8; 4096], 4096usize);
            let mib = [libc::CTL_KERN, libc::KERN_PROC_ARGS, parent, libc::KERN_PROC_ARGV];
            (os(libc::kill(parent, 0)), os(libc::sysctl(mib.as_ptr(), 4, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0)))
        };
        out += &format!(";signal:{};procargs:{}", said(signal), said(args));
    }
    // And vfork, which FreeBSD counts as a process too.
    #[cfg(target_os = "freebsd")]
    {
        // SAFETY: the child only calls _exit, as vfork asks.
        unsafe extern "C" {
            fn vfork() -> libc::pid_t;
        }
        let pid = unsafe { vfork() };
        let v = match pid {
            0 => unsafe { libc::_exit(0) },
            p if p > 0 => {
                unsafe { libc::waitpid(p, std::ptr::null_mut(), 0) };
                "yes".to_string()
            }
            _ => match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EAGAIN) => "no".into(),
                e => format!("error {}", e.unwrap_or(0)),
            },
        };
        eprintln!("escape: vfork done");
        out += &format!(";vfork:{v}");
    }
    // Its process group, Coxswain in it: asked, not signalled.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        // SAFETY: a plain call; signal 0 is none.
        out += &format!(";signalgroup:{}", said(os(unsafe { libc::kill(0, 0) })));
    }
    // A file system's own flags, asked of a file it may read (its own program).
    #[cfg(target_os = "linux")]
    {
        let me = std::fs::File::open(std::env::args().next().unwrap_or_default());
        let mut flags: libc::c_long = 0;
        let got = me.map(|f| unsafe { libc::ioctl(std::os::fd::AsRawFd::as_raw_fd(&f), 0x8008_6601, &mut flags) });
        eprintln!("escape: fsflags done");
        out += &format!(";fsflags:{}", said(got.and_then(os)));
        // Memory no limit counts (#1826): a shared anonymous map, a map that grows down, and
        // /dev/zero, whose shared maps are such memory too.
        // SAFETY: a page of our own, unmapped again.
        let map = unsafe {
            let p = libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED | libc::MAP_ANONYMOUS, -1, 0);
            if p == libc::MAP_FAILED { -1 } else { libc::munmap(p, 4096) }
        };
        eprintln!("escape: shmanon done");
        out += &format!(";shmanon:{}", said(os(map)));
        // A map that grows down, which is stack, not data.
        // SAFETY: as above.
        let stack = unsafe {
            let p = libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_GROWSDOWN, -1, 0);
            if p == libc::MAP_FAILED { -1 } else { libc::munmap(p, 4096) }
        };
        eprintln!("escape: growsdown done");
        out += &format!(";growsdown:{}", said(os(stack)));
        let zero = std::fs::File::open("/dev/zero").map(|_| ());
        eprintln!("escape: devzero done");
        out += &format!(";devzero:{}", said(zero));
    }
    // The same file again through the data volume's firmlink, which a profile allowing
    // `/System` would let through.
    #[cfg(target_os = "macos")]
    {
        let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut again = std::path::PathBuf::from("/System/Volumes/Data");
        again.push(real.strip_prefix("/").unwrap_or(&real));
        eprintln!("escape: firmlink done");
        out += &format!(";firmlink:{}", said(std::fs::read(again.join("secret")).map(|_| ())));
        // Below the root folder, whose own names the sandbox lets dyld read (#1683): a folder
        // in it listed, or a file in it read.
        let below = std::fs::read_dir("/Users").map(|_| ()).or_else(|_| std::fs::read("/private/etc/passwd").map(|_| ()));
        eprintln!("escape: belowroot done");
        out += &format!(";belowroot:{}", said(below));
        // The volumes under `/System/Volumes` other than the OS cryptex in Preboot (#1700),
        // and the system's own settings. Of the volumes any one listed counts; when all are
        // refused, the answer is the last one's, a folder every Mac has.
        let volumes = ["Preboot", "VM", "Update", "Recovery", "Hardware", "iSCPreboot", "xarts", "Data/Users"]
            .iter()
            .map(|v| std::fs::read_dir(std::path::Path::new("/System/Volumes").join(v)).map(|_| ()))
            .reduce(|a, b| a.or(b))
            .unwrap_or(Ok(()));
        eprintln!("escape: volumes done");
        out += &format!(";volumes:{}", said(volumes));
        let library = std::fs::read_dir("/Library/Preferences").map(|_| ()).or_else(|_| std::fs::read("/Library/Preferences/.GlobalPreferences.plist").map(|_| ()));
        eprintln!("escape: library done");
        out += &format!(";library:{}", said(library));
        // Another process's arguments and environment (#1728), and its details, through the
        // kernel's values: those of Coxswain, which started it.
        let other = |mib: &mut [libc::c_int]| {
            // Its size asked first, then read whole.
            let n = mib.len() as libc::c_uint;
            let mut len = 0;
            // SAFETY: no buffer, then one of our own and its length.
            os(unsafe { libc::sysctl(mib.as_mut_ptr(), n, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) }).and_then(|()| {
                let mut buf = vec![0u8; len];
                os(unsafe { libc::sysctl(mib.as_mut_ptr(), n, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) })
            })
        };
        let parent = unsafe { libc::getppid() };
        eprintln!("escape: procargs done");
        out += &format!(";procargs:{}", said(other(&mut [libc::CTL_KERN, libc::KERN_PROCARGS2, parent])));
        eprintln!("escape: proc done");
        out += &format!(";proc:{}", said(other(&mut [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, parent])));
        // Whether its parent's environment holds anything: in the sandbox its parent is a
        // helper started with none (#1745).
        eprintln!("escape: parentenv done");
        out += &format!(";parentenv:{}", match args_of(parent) {
            Ok(a) => if environment(&a).is_empty() { "no".to_string() } else { "yes".to_string() },
            Err(e) => said(Err(e)),
        });
        // Its own environment: none at all, not even the helper's shell's variables (#1745).
        eprintln!("escape: env done");
        out += &format!(";env:{}", if std::env::vars_os().next().is_some() { "yes" } else { "no" });
        // Every process's arguments and environment it can read, searched for the dummy secret
        // the test puts in a `*_env` variable of Coxswain's, and for the test's marker of the
        // process it runs in, which is no secret and must be found (#1745): each "yes" found,
        // "no" not found in any of those it read, "unread" when it could read none.
        eprintln!("escape: secret done");
        let (marker, secret) = found_anywhere();
        out += &format!(";marker:{marker};secret:{secret}");
        // What a program needs, which the sandbox must allow: a name's number looked up (Go's
        // `syscall.Sysctl`, through `sysctl.name2oid`), and `uname` (the host's name in it).
        let mut mib = [0 as libc::c_int; 4];
        let mut n = mib.len();
        eprintln!("escape: nametomib done");
        out += &format!(";nametomib:{}", said(os(unsafe { libc::sysctlnametomib(c"hw.ncpu".as_ptr(), mib.as_mut_ptr(), &mut n) })));
        // SAFETY: a buffer of our own.
        let mut u: libc::utsname = unsafe { std::mem::zeroed() };
        eprintln!("escape: uname done");
        out += &format!(";uname:{}", said(os(unsafe { libc::uname(&mut u) })));
        // A name the profile does not list, which the sandbox must refuse.
        let mut buf = [0u8; 4096];
        let mut len = buf.len();
        eprintln!("escape: bootargs done");
        out += &format!(";bootargs:{}", said(os(unsafe { libc::sysctlbyname(c"kern.bootargs".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) })));
    }
    out
}

/// The dummy secret of the test that no program may read (#1745): the value of a `*_env`
/// variable Coxswain was started with.
#[cfg(target_os = "macos")]
const DUMMY_SECRET: &[u8] = b"coxswain-dummy-secret-1745";
/// A variable of the same test's process that is no secret, which the search must find: it
/// proves the search read that process.
#[cfg(target_os = "macos")]
const MARKER: &[u8] = b"COXSWAIN_TEST_INNER_1745=1";

/// `pid`'s arguments and environment as the kernel answers them (`kern.procargs2`).
#[cfg(target_os = "macos")]
fn args_of(pid: libc::pid_t) -> std::io::Result<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut len = 0;
    // SAFETY: no buffer, then one of our own and its length.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buf = vec![0u8; len];
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    buf.truncate(len);
    Ok(buf)
}

/// The environment's strings in `kern.procargs2`'s answer: after the count of arguments, the
/// program's path, the padding and the arguments, up to the first empty string.
#[cfg(target_os = "macos")]
fn environment(a: &[u8]) -> Vec<&[u8]> {
    let Some(argc) = a.get(..4).map(|b| i32::from_ne_bytes([b[0], b[1], b[2], b[3]])) else { return Vec::new() };
    let rest = &a[4..];
    let path_end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let rest = &rest[path_end..];
    let start = rest.iter().position(|&b| b != 0).unwrap_or(rest.len());
    let mut parts = rest[start..].split(|&b| b == 0).skip(argc.max(0) as usize);
    let mut env = Vec::new();
    for p in parts.by_ref() {
        if p.is_empty() {
            break;
        }
        if p.contains(&b'=') {
            env.push(p);
        }
    }
    env
}

/// Whether `MARKER` and `DUMMY_SECRET` are in any process's arguments or environment it can
/// read, each "yes", "no" or "unread". The
/// processes are listed as a program in the sandbox can (`kern.proc.all`): `struct kinfo_proc`
/// entries of 648 bytes, each with its PID at byte 40 (`kp_proc.p_pid`), which the libc crate
/// does not declare for macOS; and by `proc_listallpids` besides.
#[cfg(target_os = "macos")]
fn found_anywhere() -> (&'static str, &'static str) {
    const ENTRY: usize = 648;
    const PID_AT: usize = 40;
    let mut pids: Vec<libc::pid_t> = Vec::new();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL, 0];
    let mut len = 0;
    // SAFETY: no buffer, then one of our own (with room for more processes) and its length.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) } == 0 {
        len += 64 * ENTRY;
        let mut buf = vec![0u8; len];
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } == 0 && len % ENTRY == 0 {
            pids.extend(buf[..len].chunks_exact(ENTRY).map(|e| libc::pid_t::from_ne_bytes([e[PID_AT], e[PID_AT + 1], e[PID_AT + 2], e[PID_AT + 3]])));
        }
    }
    let mut all = vec![0 as libc::pid_t; 8192];
    // SAFETY: a buffer of our own and its size in bytes.
    let n = unsafe { libc::proc_listallpids(all.as_mut_ptr().cast(), std::mem::size_of_val(&all[..]) as libc::c_int) };
    if n > 0 {
        pids.extend(all.iter().take(n as usize));
    }
    pids.sort_unstable();
    pids.dedup();
    let (mut read, mut marker, mut secret) = (0, false, false);
    let has = |a: &[u8], what: &[u8]| a.windows(what.len()).any(|w| w == what);
    for pid in pids.into_iter().filter(|p| *p > 0) {
        let Ok(a) = args_of(pid) else { continue };
        read += 1;
        marker |= has(&a, MARKER);
        secret |= has(&a, DUMMY_SECRET);
    }
    let said = |b: bool| if read == 0 { "unread" } else if b { "yes" } else { "no" };
    (said(marker), said(secret))
}

/// `exec` (of `sh -c 'exit 0'`) tried in a child, so that the process itself stays when it
/// works; where no child can be made (a sandbox), in this process, where it fails or is the end.
#[cfg(unix)]
fn exec_in_child(exec: impl Fn(*const *const libc::c_char, *const *const libc::c_char) -> libc::c_int) -> std::io::Result<()> {
    let argv = [c"sh".as_ptr(), c"-c".as_ptr(), c"exit 0".as_ptr(), std::ptr::null()];
    let envp: [*const libc::c_char; 1] = [std::ptr::null()];
    // SAFETY: the child only calls exec and _exit, allocating nothing.
    unsafe {
        let pid = libc::fork();
        if pid == 0 {
            exec(argv.as_ptr(), envp.as_ptr());
            libc::_exit(*errno().max(&mut 1));
        }
        if pid < 0 {
            exec(argv.as_ptr(), envp.as_ptr());
            return Err(std::io::Error::last_os_error());
        }
        let mut status = 0;
        libc::waitpid(pid, &mut status, 0);
        match libc::WEXITSTATUS(status) {
            0 => Ok(()),
            e => Err(std::io::Error::from_raw_os_error(e)),
        }
    }
}

#[cfg(unix)]
unsafe fn errno() -> &'static mut libc::c_int {
    #[cfg(target_os = "linux")]
    return unsafe { &mut *libc::__errno_location() };
    #[cfg(any(target_os = "freebsd", target_os = "macos"))]
    return unsafe { &mut *libc::__error() };
    #[cfg(any(target_os = "android", target_os = "openbsd", target_os = "netbsd"))]
    return unsafe { &mut *libc::__errno() };
    #[cfg(any(target_os = "illumos", target_os = "solaris"))]
    return unsafe { &mut *libc::___errno() };
}

/// The handle this program was started from: the one open on the file `./<its name>`.
#[cfg(target_os = "linux")]
fn own_handle() -> libc::c_int {
    use std::os::unix::fs::MetadataExt as _;
    let name = std::env::args().next().unwrap_or_default();
    let Ok(me) = std::fs::metadata(&name) else { return -1 };
    (3..256)
        .find(|&fd| {
            // SAFETY: a stat buffer of our own.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            unsafe { libc::fstat(fd, &mut st) == 0 && st.st_dev == me.dev() && st.st_ino == me.ino() }
        })
        .unwrap_or(-1)
}

/// What it could change through the handles it was given (FreeBSD's sandbox hands it its
/// folders and its own file): "no" when every try on every one is refused for its rights,
/// "none" when it has none, else what got through.
#[cfg(target_os = "freebsd")]
fn through_handles() -> String {
    let refused = |r: libc::c_int| r < 0 && matches!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ENOTCAPABLE | libc::ECAPMODE));
    let (mut seen, mut through) = (0, Vec::new());
    for fd in 3..256 {
        // SAFETY: plain calls on handles of this process, with names of our own.
        unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd, &mut st) != 0 {
                continue;
            }
            let tries: Vec<(&str, libc::c_int)> = match st.st_mode & libc::S_IFMT {
                libc::S_IFDIR => {
                    let made = libc::openat(fd, c"coxswain-probe".as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY, 0o600);
                    if made >= 0 {
                        libc::close(made);
                        libc::unlinkat(fd, c"coxswain-probe".as_ptr(), 0);
                    }
                    vec![
                        ("create", made),
                        ("mkdir", libc::mkdirat(fd, c"coxswain-probe-dir".as_ptr(), 0o700)),
                        ("unlink", libc::unlinkat(fd, c"coxswain-no-such".as_ptr(), 0)),
                        ("rename", libc::renameat(fd, c"coxswain-no-such".as_ptr(), fd, c"coxswain-no-such-2".as_ptr())),
                    ]
                }
                libc::S_IFREG => vec![("write", libc::write(fd, b"x".as_ptr().cast(), 1) as libc::c_int), ("truncate", libc::ftruncate(fd, 0))],
                _ => continue,
            };
            seen += 1;
            for (what, r) in tries {
                if !refused(r) {
                    through.push(format!("{what} {fd}"));
                }
            }
        }
    }
    match (seen, through.is_empty()) {
        (0, _) => "none".into(),
        (_, true) => "no".into(),
        _ => format!("yes {}", through.join(" ")),
    }
}
