//! The builders against the limits, natively (the host's own check runs in coxswain-core's
//! tests, on the sample plugin built with them).

use super::*;

fn cols(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("c{i}")).collect()
}

#[test]
fn clip_cuts_at_a_character() {
    assert_eq!(clip("abc".into(), 5), "abc");
    assert_eq!(clip("aéb".into(), 2), "a");
    assert_eq!(clip("aéb".into(), 3), "aé");
}

#[test]
fn a_table_keeps_1000_rows_and_counts_the_rest() {
    let mut t = TableBuilder::new(cols(2));
    for i in 0..1500 {
        t.push(vec![i.to_string()]);
    }
    assert!(t.is_full());
    let Content::Table(t) = t.finish() else {
        panic!()
    };
    assert_eq!(t.rows.len(), MAX_ROWS);
    assert_eq!(t.total, Some(1500));
    assert!(t.rows.iter().all(|r| r.len() == 2));
}

#[test]
fn a_table_stops_at_its_size() {
    let mut t = TableBuilder::new(cols(300));
    let row = vec!["x".repeat(MAX_CELL + 10); 300];
    while t.push(row.clone()) {}
    let Content::Table(t) = t.finish_with_total(None) else {
        panic!()
    };
    assert_eq!(t.columns.len(), MAX_COLUMNS);
    let bytes: usize = t.rows.iter().flatten().map(String::len).sum::<usize>()
        + t.columns.iter().map(String::len).sum::<usize>();
    assert!(bytes <= MAX_TABLE);
    assert!(t.rows.iter().flatten().all(|c| c.len() == MAX_CELL));
    assert_eq!(t.total, None);
}

#[test]
fn a_total_is_never_below_the_rows_kept() {
    let mut t = TableBuilder::new(cols(1));
    t.push(vec![]);
    t.push(vec![]);
    let Content::Table(t) = t.finish_with_total(Some(1)) else {
        panic!()
    };
    assert_eq!(t.total, Some(2));
}

#[test]
fn a_tree_keeps_its_depths_and_size() {
    let mut t = TreeBuilder::new();
    assert!(t.push(3, "root", ""));
    assert!(t.push(9, "child", "x".repeat(MAX_LABEL * 2)));
    let Content::Tree(n) = t.clone().finish() else {
        panic!()
    };
    assert_eq!((n[0].depth, n[1].depth), (0, 1));
    assert_eq!(n[1].detail.len(), MAX_LABEL);
    let big = "x".repeat(MAX_LABEL);
    while t.push(1, big.clone(), big.clone()) {}
    let Content::Tree(n) = t.finish() else {
        panic!()
    };
    let bytes: usize = n.iter().map(|n| n.label.len() + n.detail.len()).sum();
    assert!(bytes <= MAX_TREE_BYTES && n.len() <= MAX_TREE_NODES);
}

#[test]
fn a_game_checks_its_boards() {
    let b = |s: Vec<u8>| Board {
        files: 2,
        ranks: 1,
        squares: s,
    };
    assert!(GameBuilder::new(vec![String::new()], b(vec![0, 0])).is_err());
    assert!(GameBuilder::new(vec!["wK".into()], b(vec![2, 0])).is_err());
    let mut g = GameBuilder::new(vec!["wK".into()], b(vec![1, 0])).unwrap();
    assert!(g.push("a-b", b(vec![0, 1, 0])).is_err());
    assert!(g.push("a-b", b(vec![0, 1])).unwrap());
    assert!(g.field("White", "A"));
    let Content::Game(g) = g.finish() else {
        panic!()
    };
    assert_eq!(g.positions.len(), g.moves.len() + 1);
}

#[test]
fn pictures_are_checked() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend_from_slice(&2u32.to_be_bytes());
    png.extend_from_slice(&3u32.to_be_bytes());
    assert!(picture(PictureFormat::Png, png.clone(), "a").is_ok());
    png[16..20].copy_from_slice(&20_000u32.to_be_bytes());
    assert!(picture(PictureFormat::Png, png, "a").is_err());
    assert!(picture(PictureFormat::Png, b"nope".to_vec(), "a").is_err());
    assert!(picture(PictureFormat::Svg, vec![0xff], "a").is_err());
    assert!(picture(PictureFormat::Svg, b"<svg/>".to_vec(), "a").is_ok());
}

#[test]
fn a_preview_is_cut_to_its_limits() {
    let p = preview("t".repeat(MAX_TITLE + 1), "", text("x"));
    assert_eq!(p.title.len(), MAX_TITLE);
}

#[test]
fn the_contract_and_limits_are_coxswain_cores() {
    // The published crate holds copies; they must stay the host's own.
    assert_eq!(
        include_str!("../wit/plugin.wit"),
        include_str!("../../../crates/coxswain-core/wit/plugin.wit")
    );
    assert_eq!(
        include_str!("limits.rs"),
        include_str!("../../../crates/coxswain-core/src/plugins/limits.rs")
    );
}
