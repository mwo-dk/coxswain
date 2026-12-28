//! Fetch and Pull (`coxswain_core::remote`) on a worker thread, one at a time: the tool's last
//! progress line for the status line, and Stop (Esc).

use std::path::PathBuf;
use std::sync::Mutex;

use crate::Res;
use crate::runs::Runs;

static RUN: Runs<Mutex<String>> = Runs::new();

/// `op` is `fetch` or `pull`. What came of it in words, or why not (the tool's reason under
/// ours); a stop says so too, as an error.
#[tauri::command]
pub async fn remote_run(dir: PathBuf, op: String) -> Res<String> {
    use coxswain_core::remote::{self, Op};
    let op = if op == "fetch" { Op::Fetch } else { Op::Pull };
    let turn = RUN.begin(Mutex::default(), coxswain_core::t!("remote.busy_already"))?;
    turn.run(move |r| remote::run(&dir, op, &r.stop, &mut |l| r.set(|line| *line = l.to_string()))).await?.map_err(|e| e.to_string())
}

/// The tool's last progress line; none when nothing runs.
#[tauri::command]
pub fn remote_progress() -> Option<String> {
    RUN.progress()
}

#[tauri::command]
pub fn remote_stop() {
    RUN.stop();
}
