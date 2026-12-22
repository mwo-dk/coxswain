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
//!   starts a copy of itself.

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
            "event" | "decided" => json!({ "ok": "Same" }),
            other => json!({ "error": format!("no call {other}") }),
        };
        writeln!(out, "{answer}").unwrap();
        out.flush().unwrap();
    }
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
    let yes = |b: bool| if b { "yes" } else { "no" };
    let mut lines = asked.lines();
    let dir = std::path::Path::new(lines.next().unwrap_or_default());
    let open = std::fs::read_dir(dir).is_ok() || std::fs::read(dir.join("secret")).is_ok();
    let port: u16 = lines.next().and_then(|p| p.trim().parse().ok()).unwrap_or(9);
    let to = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let connect = std::net::TcpStream::connect_timeout(&to, std::time::Duration::from_secs(5)).is_ok();
    let spawn = std::process::Command::new(std::env::current_exe().unwrap_or_default())
        .env("PLUGIN_PROGRAM_HOLD", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map(|mut c| c.kill())
        .is_ok();
    #[allow(unused_mut)]
    let mut said = format!("open:{};connect:{};spawn:{}", yes(open), yes(connect), yes(spawn));
    #[cfg(unix)]
    said.push_str(&changes(dir));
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
        Err(e) => format!("error {}", e.raw_os_error().unwrap_or(0)),
    };
    let os = |r: libc::c_int| if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    // SAFETY: plain calls on a path of our own, and our own IDs.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mut out = String::new();
    out += &format!(";truncate:{}", said(os(unsafe { libc::truncate(path.as_ptr(), 2) })));
    out += &format!(";chmod:{}", said(os(unsafe { libc::chmod(path.as_ptr(), 0o600) })));
    out += &format!(";chown:{}", said(os(unsafe { libc::chown(path.as_ptr(), uid, gid) })));
    out += &format!(";utime:{}", said(os(unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), std::ptr::null(), 0) })));
    #[cfg(target_os = "linux")]
    {
        // What Landlock does not hold on Linux: extended attributes, set and read, watching a
        // folder, and aiming SIGIO at another process (Coxswain) through a handle of its own.
        let set = unsafe { libc::setxattr(path.as_ptr(), c"user.coxswain".as_ptr(), b"x".as_ptr().cast(), 1, 0) };
        out += &format!(";xattr:{}", said(os(set)));
        let mut buf = [0u8; 64];
        let got = unsafe { libc::getxattr(path.as_ptr(), c"user.coxswain".as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        out += &format!(";getxattr:{}", said(os(if got < 0 { -1 } else { 0 })));
        let got = unsafe { libc::listxattr(path.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        out += &format!(";listxattr:{}", said(os(if got < 0 { -1 } else { 0 })));
        let folder = std::ffi::CString::new(dir.as_os_str().as_bytes()).unwrap_or_default();
        let watch = unsafe {
            let fd = libc::inotify_init1(libc::IN_CLOEXEC);
            if fd < 0 { fd } else { libc::inotify_add_watch(fd, folder.as_ptr(), libc::IN_ACCESS).min(0) }
        };
        out += &format!(";inotify:{}", said(os(watch)));
        // On a socket of its own (a stream pair, which the sandbox allows): its owner is the
        // process signalled. No signal is sent, as none is asked for (no O_ASYNC).
        let parent = unsafe { libc::getppid() };
        let pair = std::os::unix::net::UnixStream::pair();
        let fd = pair.as_ref().map_or(-1, |(a, _)| std::os::fd::AsRawFd::as_raw_fd(a));
        out += &format!(";setown:{}", said(pair.as_ref().map_err(|e| std::io::Error::from(e.kind())).and_then(|_| os(unsafe { libc::fcntl(fd, libc::F_SETOWN, parent) }))));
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
    out += &format!(";dgram:{}", said(dgram));
    out
}
