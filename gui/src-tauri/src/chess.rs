//! Games in the desktop app, beside the games preview in blocks (`coxswain_core::preview::games`,
//! drawn by Blocks.svelte): what the Go view and Settings ask, and what the panels ask of a file
//! before opening it as games. Reading is coxswain-core's `chess`.

use coxswain_core::chess;
use serde::Serialize;
use std::path::PathBuf;

/// How the board looks: the square colours for `theme`, and the piece letters.
#[derive(Serialize)]
pub struct Looks {
    colours: [String; 2],
    figurines: [String; 5],
    letters: [String; 5],
    /// `figurines` or `letters`, from Settings.
    notation: String,
    /// Whether the engine is asked from the start (`[chess] analysis`).
    analysis: bool,
}

#[tauri::command]
pub fn chess_looks(theme: String, ctx: tauri::State<'_, crate::Ctx>) -> Looks {
    let cfg = ctx.cfg();
    Looks {
        colours: chess::board_colours(&cfg.gui_theme(Some(&theme)), &cfg.chess.board),
        figurines: chess::pieces(chess::Notation::Figurines),
        letters: chess::pieces(chess::Notation::Letters),
        notation: cfg.chess.notation.clone(),
        analysis: cfg.chess.analysis,
    }
}

/// The game a Find hit in a PGN file is about, from its snippet.
#[tauri::command]
pub async fn chess_hit(path: PathBuf, snippet: String) -> Option<u32> {
    tauri::async_runtime::spawn_blocking(move || chess::games::game_of_hit(&path, &snippet)).await.ok().flatten()
}

/// Whether the games of the file inside an archive are read as it is unpacked, with no copy.
#[tauri::command]
pub async fn chess_streams(path: PathBuf) -> bool {
    tauri::async_runtime::spawn_blocking(move || chess::games::streams(&path)).await.unwrap_or(false)
}

/// Whether the file is a Polyglot opening book (`chess::sniff`), for the preview.
#[tauri::command]
pub async fn chess_is_book(path: PathBuf) -> bool {
    tauri::async_runtime::spawn_blocking(move || chess::polyglot::is_book(&path)).await.unwrap_or(false)
}

/// Whether the file is games known by its bytes (`chess::sniff`): a Polyglot book, a DhtmlXQ
/// xiangqi game. For Open games on a file with no games name.
#[tauri::command]
pub async fn chess_sniffed(path: PathBuf) -> bool {
    crate::here(&path).is_ok() && tauri::async_runtime::spawn_blocking(move || chess::sniff(&path).is_some()).await.unwrap_or(false)
}

/// Where the analysed positions are kept, and how many at most, for Settings.
#[tauri::command]
pub fn chess_memory() -> (String, usize) {
    (chess::memory::dir().map(|d| d.display().to_string()).unwrap_or_default(), chess::memory::KEPT)
}
