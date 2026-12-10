//! Draughts in PDN (docs/previews/draughts.md), for both apps: a PDN file's games go through
//! the chess table (`chess::Library`), each game played out on its board. The reader is
//! bragd-gamefiles' (`bragd_gamefiles::draughts`); here the variant is named in the app's
//! language.

pub use bragd_gamefiles::draughts::*;

/// The variant's name, as the board's heading says it.
pub fn name(v: &Variant) -> String {
    let size = format!("{}×{}", v.width, v.height);
    match v.kind {
        20 if v.width == 10 => crate::t!("draughts.international", "size" => size),
        21 if v.width == 8 => crate::t!("draughts.english", "size" => size),
        n => crate::t!("draughts.other", "n" => n, "size" => size),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_in_the_table_and_found() {
        let d = std::env::temp_dir().join(format!("coxswain-pdn-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("games.pdn");
        std::fs::write(&p, "[Event \"Club\"]\n[White \"Anna\"]\n[Black \"Bram\"]\n[Result \"2-0\"]\n\n1. 32-28 19-23 2. 28x19 14x23 2-0\n\n[GameType \"21\"]\n[White \"Carl\"]\n[Black \"Dora\"]\n[Result \"0-1\"]\n\n1. 11-15 23-19 0-1\n").unwrap();
        let lib = crate::chess::Library::open(&p).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(lib.progress().games, 2);
        let r = lib.row(0).unwrap();
        assert_eq!((r.white.as_str(), r.result.as_str(), r.moves, r.eco.as_str(), r.opening.as_str()), ("Anna", "2-0", 2, "", ""));
        let q = crate::chess::Query { result: "1-0".into(), ..Default::default() };
        assert_eq!(lib.query(&q), vec![0]);
        let g = lib.game(1).unwrap();
        assert_eq!((g.error.clone(), variant(&g)), (None, ENGLISH));
        let text = crate::extract::text_of(&p, 1000, 1 << 20).unwrap();
        assert!(text.contains("Carl – Dora") && !text.contains("11-15"), "{text}");
        let (o, c) = crate::store::MARK;
        assert_eq!(crate::chess::games::game_of_hit(&p, &format!("{o}Dora{c}")), Some(1));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
