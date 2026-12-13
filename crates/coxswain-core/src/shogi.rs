//! Shogi (docs/previews/shogi.md), for both apps: KIF (`.kif`, `.kifu`) and CSA (`.csa`)
//! files go through the chess table (`chess::Library`), each game played out on its 9×9 board
//! with the pieces each side holds in hand. The reader is bragd-gamefiles'
//! (`bragd_gamefiles::shogi`).

pub use bragd_gamefiles::shogi::*;

#[cfg(test)]
mod tests {
    const KIF: &str = "# ---- Kifu for Windows ----\n開始日時：2020/01/02 10:00\n棋戦：テスト\n手合割：平手\n先手：羽生\n後手：佐藤\n手数----指手---------消費時間--\n   1 ７六歩(77)   ( 0:01/00:00:01)\n   2 ３四歩(33)   ( 0:01/00:00:01)\n*角道を開ける\n   3 ２二角成(88)   ( 0:01/00:00:02)+\n   4 同　銀(31)   ( 0:01/00:00:02)\n   5 ４五角打   ( 0:01/00:00:03)\n   6 投了\nまで5手で先手の勝ち\n\n変化：3手\n   3 ２六歩(27)\n   4 ８四歩(83)\n";

    #[test]
    fn files_in_the_table_and_found() {
        let d = std::env::temp_dir().join(format!("coxswain-shogi-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // A KIF file in Shift_JIS, as Kifu for Windows writes them.
        let kif = d.join("g.kif");
        std::fs::write(&kif, encoding_rs::SHIFT_JIS.encode(KIF).0).unwrap();
        let csa = d.join("g.csa");
        std::fs::write(&csa, "N+Habu\nN-Sato\nPI\n+\n+7776FU\n%TORYO\n/\nN+Kato\nN-Oyama\nPI\n+\n+2726FU\n-8384FU\n").unwrap();
        for (p, games, first) in [(&kif, 1, "羽生"), (&csa, 2, "Habu")] {
            let lib = crate::chess::Library::open(p).unwrap();
            while !lib.progress().done {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert_eq!(lib.progress().games, games);
            assert_eq!(lib.row(0).unwrap().white, first);
            assert_eq!(lib.game(games as u32 - 1).unwrap().error, None);
        }
        let lib = crate::chess::Library::open(&csa).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!((lib.row(1).unwrap().black.as_str(), lib.row(1).unwrap().moves), ("Oyama", 2));
        let text = crate::extract::text_of(&kif, 1000, 1 << 20).unwrap();
        assert!(text.contains("羽生 – 佐藤"), "{text}");
        let (o, c) = crate::store::MARK;
        assert_eq!(crate::chess::games::game_of_hit(&csa, &format!("{o}Oyama{c}")), Some(1));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
