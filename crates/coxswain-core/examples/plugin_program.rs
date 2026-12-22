//! A separate program plugin for the tests (#1203): it speaks `wit/preview.wit` as JSON lines
//! over stdin and stdout (`docs/plugins/programs.md`). What it does is chosen by the read its
//! file matched (`kind`), since a program gets no arguments and no environment:
//!
//! - `lines`: file 0's lines as a text block, its text for Find and Ask;
//! - `hang`: never answers `open`;
//! - `crash`: ends with exit code 3 at `open`;
//! - `garbage`: answers `open` with a line that is no JSON;
//! - `orphan`: starts a copy of itself that holds its pipes for 20 seconds, then ends at `open`;
//! - `escape`: tries to get out (list a folder by path, make a socket, start a program) and says in its
//!   view's status what it got (`open:…;connect:…;spawn:…`), for the sandbox tests (#1204).

use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};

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
                let status = if kind == "escape" { escape() } else { String::new() };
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

/// What it could reach that a sandboxed program must not: each "yes" or "no".
fn escape() -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let open = std::fs::read_dir("/").is_ok() || std::fs::read_dir("C:\\").is_ok();
    // A socket of its own on this machine: nothing is sent anywhere, sandboxed or not.
    let connect = std::net::UdpSocket::bind("127.0.0.1:0").is_ok();
    let spawn = std::process::Command::new(std::env::current_exe().unwrap_or_default()).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().map(|mut c| c.kill()).is_ok();
    format!("open:{};connect:{};spawn:{}", yes(open), yes(connect), yes(spawn))
}
