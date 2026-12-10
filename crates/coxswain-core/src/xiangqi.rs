//! Xiangqi, Chinese chess (docs/previews/xiangqi.md), for both apps: a PGN file whose tags say
//! `[Game "Chinese Chess"]` (or `[Variant "xiangqi"]`) goes through the chess table
//! (`chess::Library`), each game played out on the board of 9 files and 10 ranks. Moves are
//! read in ICCS (`h2e2`, `H2-E2`), WXF (`C2.5`, `H8+7`, `+R.4`) and Chinese (`炮二平五`,
//! `马８进７`, `前炮退一`); a position in FEN. The reader is bragd-gamefiles'
//! (`bragd_gamefiles::xiangqi`).

pub use bragd_gamefiles::xiangqi::*;

#[cfg(test)]
mod tests {
    use super::*;

    const DHTML: &str = "\u{feff}[DhtmlXQ]\n[DhtmlXQ_ver]www_vietcotuong_com[/DhtmlXQ_ver]\n[DhtmlXQ_title]0001-对兵互进右马局[/DhtmlXQ_title]\n[DhtmlXQ_event][/DhtmlXQ_event]\n[DhtmlXQ_date]2009-11-26[/DhtmlXQ_date]\n[DhtmlXQ_place]华山[/DhtmlXQ_place]\n[DhtmlXQ_red]布局圣手[/DhtmlXQ_red]\n[DhtmlXQ_black]兰帝[/DhtmlXQ_black]\n[DhtmlXQ_result]红胜[/DhtmlXQ_result]\n[DhtmlXQ_open]E42 对兵互进右马局[/DhtmlXQ_open]\n[DhtmlXQ_binit]0919293949596979891777062646668600102030405060708012720323436383[/DhtmlXQ_binit]\n[DhtmlXQ_movelist]262563641927[/DhtmlXQ_movelist]\n[DhtmlXQ_comment0]A start||on two lines[/DhtmlXQ_comment0]\n[DhtmlXQ_comment2]Black {answers}[/DhtmlXQ_comment2]\n[DhtmlXQ_move_0_2_1]70621927[/DhtmlXQ_move_0_2_1]\n[DhtmlXQ_move_1_3_2]7747[/DhtmlXQ_move_1_3_2]\n[DhtmlXQ_comment1_2]Or the horse[/DhtmlXQ_comment1_2]\n";

    #[test]
    fn a_file_in_the_table_and_found() {
        let d = std::env::temp_dir().join(format!("coxswain-xq-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("games.pgn");
        std::fs::write(&p, "[Game \"Chinese Chess\"]\n[Event \"Club\"]\n[Red \"Hu\"]\n[Black \"Lin\"]\n[Result \"1-0\"]\n\n1. h2e2 h9g7 2. h0g2 1-0\n\n[Game \"Chinese Chess\"]\n[Red \"Wang\"]\n[Black \"Zhao\"]\n\n1. 炮二平五 *\n").unwrap();
        assert_eq!(crate::chess::games::kind(&p), crate::chess::Format::Xiangqi);
        let lib = crate::chess::Library::open(&p).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(lib.format, crate::chess::Format::Xiangqi);
        let r = lib.row(0).unwrap();
        assert_eq!((r.white.as_str(), r.black.as_str(), r.moves, r.opening.as_str()), ("Hu", "Lin", 2, ""));
        assert_eq!(lib.game(1).unwrap().error, None);
        let text = crate::extract::text_of(&p, 1000, 1 << 20).unwrap();
        assert!(text.contains("Wang – Zhao") && !text.contains("h2e2"), "{text}");
        let (o, c) = crate::store::MARK;
        assert_eq!(crate::chess::games::game_of_hit(&p, &format!("{o}Zhao{c}")), Some(1));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_dhtml_file_in_the_table() {
        let d = std::env::temp_dir().join(format!("coxswain-xqd-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("0001-对兵互进右马局");
        std::fs::write(&p, DHTML).unwrap();
        assert_eq!(crate::chess::sniff(&p), Some(crate::chess::Format::Pgn));
        assert_eq!(crate::chess::games::kind(&p), crate::chess::Format::Xiangqi);
        let lib = crate::chess::Library::open(&p).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let r = lib.row(0).unwrap();
        assert_eq!((r.white.as_str(), r.black.as_str(), r.moves), ("布局圣手", "兰帝", 2));
        assert_eq!(lib.game(0).unwrap().error, None);
        // A name with a dot that is no file type's ending is sniffed too; a real ending is not.
        for name in ["001-1.古谱的启示", "002.Opening game", "003.a-b", "game.abc", "004.xq2009"] {
            let q = d.join(name);
            std::fs::write(&q, DHTML).unwrap();
            assert_eq!(crate::chess::sniff(&q), Some(crate::chess::Format::Pgn), "{name}");
        }
        for name in ["game.rs", "game.PNG", "game.json"] {
            let q = d.join(name);
            std::fs::write(&q, DHTML).unwrap();
            assert_eq!(crate::chess::sniff(&q), None, "{name}");
        }
        assert!(crate::chess::games::dhtml_name(".hidden") && crate::chess::games::dhtml_name("G.CHE") && !crate::chess::games::dhtml_name("x.json"));
        // Any other file with no ending is no game, and a PGN file stays one.
        let other = d.join("README");
        std::fs::write(&other, "[DhtmX").unwrap();
        assert_eq!(crate::chess::sniff(&other), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
