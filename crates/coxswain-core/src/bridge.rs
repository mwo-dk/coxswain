//! Bridge in PBN (docs/previews/bridge.md), for both apps: a PBN file's deals go through the
//! chess table (`chess::Library`), each deal shown as four hands round a table, its auction,
//! and its play trick by trick, the cards played taken out of the hands and each trick's winner
//! worked out from the contract's trumps. Reading only. The reader is bragd-gamefiles'
//! (`bragd_gamefiles::bridge`).

pub use bragd_gamefiles::bridge::*;

#[cfg(test)]
mod tests {
    const DEAL: &str = r#"[Event "Club pairs"]
[Site "Hangar 3"]
[Date "2026.05.20"]
[Board "1"]
[West "Ada"]
[North "Ben"]
[East "Cy"]
[South "Di"]
[Dealer "N"]
[Vulnerable "None"]
[Deal "N:AKQ5.T98.765.432 JT9.J765.432.AKQ 876.432.AKQJ.JT9 432.AKQ.T98.8765"]
[Scoring "MP"]
[Declarer "S"]
[Contract "3NT"]
[Result "9"]
[Auction "N"]
1C Pass 1D =1= Pass
3NT AP
[Note "1:Natural"]
[Play "W"]
HA H8 H5 H2
C5 C2 CA C9
S2 SA S9 S6
*
"#;

    #[test]
    fn a_file_in_the_table_and_found() {
        let d = std::env::temp_dir().join(format!("coxswain-pbn-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("club.pbn");
        let second = "[Event \"#\"]\n[Board \"2\"]\n[North \"Eve\"]\n[South \"Fay\"]\n[Contract \"4S\"]\n[Declarer \"N\"]\n[Result \"8\"]\n";
        std::fs::write(&p, format!("% PBN 2.1\n{DEAL}\n{second}")).unwrap();
        let lib = crate::chess::Library::open(&p).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(lib.progress().games, 2);
        let r = lib.row(0).unwrap();
        assert_eq!((r.white.as_str(), r.black.as_str(), r.opening.as_str(), r.result.as_str(), r.moves), ("Ben, Di", "Cy, Ada", "3NT S", "3NT S =", 3));
        let r = lib.row(1).unwrap();
        assert_eq!((r.event.as_str(), r.result.as_str()), ("Club pairs", "4♠ N −2"));
        assert_eq!(lib.game(0).unwrap().nodes.len(), 3);
        let text = crate::extract::text_of(&p, 5000, 1 << 20).unwrap();
        assert!(text.contains("Eve, Fay") && !text.contains("SA"), "{text}");
        let (o, c) = crate::store::MARK;
        assert_eq!(crate::chess::games::game_of_hit(&p, &format!("{o}Fay{c}")), Some(1));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
