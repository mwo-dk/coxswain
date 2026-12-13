//! The games module left out of the build (`chess/`, `go.rs`, `draughts.rs`, `shogi.rs`,
//! `xiangqi.rs`, `bridge.rs`): no file is a game file, so each shows as text and opens as any
//! other file, and search reads none of them (`unread`). What the shared callers ask, and
//! nothing more.

use std::path::Path;

/// What kind of games file a name is (`chess::Format`): never one here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pgn,
    Epd,
    Sgf,
    Book,
    Pdn,
    Xiangqi,
    Kif,
    Csa,
    Pbn,
}

pub fn format(_: &Path) -> Option<Format> {
    None
}

pub fn sniff(_: &Path) -> Option<Format> {
    None
}

/// The endings of the files the games module's readers read for search (`extract`), packed PGN
/// and the databases' index files too: without it search reads none of them.
const READ: [&str; 13] = [
    ".pgn", ".pgn.gz", ".pgn.zst", ".si4", ".si5", ".cbh", ".cbv", ".sgf", ".pdn", ".kif", ".kifu",
    ".csa", ".pbn",
];

pub(crate) fn unread(path: &Path) -> bool {
    let n = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    READ.iter().any(|e| n.ends_with(e))
}

pub mod cbh {
    pub fn is_cbh(_: &std::path::Path) -> bool {
        false
    }
}

pub mod cbv {
    pub fn is_cbv(_: &std::path::Path) -> bool {
        false
    }
}

pub mod scid {
    pub fn is_scid(_: &std::path::Path) -> bool {
        false
    }
}

pub mod games {
    pub fn streams(_: &std::path::Path) -> bool {
        false
    }
}

/// The engine settings both apps show (`chess::play`): no engine is listed, and testing one
/// says the module is not in this build.
pub mod play {
    use std::path::{Path, PathBuf};

    use serde::Serialize;

    #[derive(Clone, Debug, Serialize)]
    pub struct Listed {
        pub name: &'static str,
        pub program: String,
        pub site: Option<&'static str>,
        pub note: Option<String>,
        pub path: Option<PathBuf>,
        pub install: Option<String>,
        pub chosen: bool,
    }

    #[derive(Clone, Debug, Default, PartialEq, Serialize)]
    pub struct UciOption {
        pub name: String,
        pub kind: String,
        pub default: String,
        pub min: Option<i64>,
        pub max: Option<i64>,
        pub vars: Vec<String>,
    }

    #[derive(Clone, Debug, Serialize)]
    pub struct Shown {
        #[serde(flatten)]
        pub option: UciOption,
        pub value: Option<toml::Value>,
    }

    #[derive(Clone, Debug, Default, Serialize)]
    pub struct EngineInfo {
        pub name: String,
        pub key: String,
        pub container: bool,
        pub options: Vec<Shown>,
        pub ignored: Vec<(String, String)>,
    }

    impl EngineInfo {
        pub fn refresh(&mut self, _: &crate::config::ChessConfig) {}
    }

    fn off() -> String {
        crate::modules::not_built("games")
    }

    pub fn listed(_: &crate::config::Config) -> Vec<Listed> {
        vec![]
    }

    pub fn choose(program: &str) -> &str {
        if program == "stockfish" { "" } else { program }
    }

    pub fn info(_: &crate::config::Config) -> Result<EngineInfo, String> {
        Err(off())
    }

    pub fn set_option(
        _: &Path,
        _: &EngineInfo,
        _: &str,
        _: Option<&serde_json::Value>,
    ) -> Result<crate::config::Config, String> {
        Err(off())
    }

    pub fn reset_options(_: &Path, _: &str) -> Result<crate::config::Config, String> {
        Err(off())
    }
}
