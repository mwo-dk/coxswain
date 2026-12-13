//! The helpers against the limits, natively (the host's own check runs in coxswain-core's
//! tests, on the sample plugin built with them).

use super::*;

#[test]
fn clip_cuts_at_a_character() {
    assert_eq!(clip("abc".into(), 5), "abc");
    assert_eq!(clip("aéb".into(), 2), "a");
    assert_eq!(clip("aéb".into(), 3), "aé");
}

#[test]
fn a_note_keeps_within_64_kib() {
    let Block::Note(lines) = note(&"x\n".repeat(100_000)) else { panic!() };
    assert_eq!(lines.len(), MAX_LIST);
    let Block::Note(lines) = note(&"y".repeat(100_000)) else { panic!() };
    assert_eq!(lines[0][0].text.len(), MAX_SPAN);
}

#[test]
fn children_are_later_and_shares_add_up() {
    let mut v = ViewBuilder::new("t");
    let root = v.block(1, 0, split(true));
    for id in 2..5 {
        v.child(root, "", id, 0, note("a"));
    }
    let tabs_at = v.child(root, "", 5, 0, tabs()).unwrap();
    v.child(tabs_at, "First", 6, 0, note("b")).unwrap();
    assert_eq!(v.child(6, "", 7, 0, note("c")), None, "a note is no container");
    let v = v.finish();
    let Block::Split(s) = &v.blocks[0].block else { panic!() };
    assert_eq!(s.children, vec![1, 2, 3, 4]);
    assert_eq!(s.shares.iter().map(|&x| u32::from(x)).sum::<u32>(), 100);
    let Block::Tabs(t) = &v.blocks[4].block else { panic!() };
    assert_eq!((t.children.clone(), t.labels.clone()), (vec![5], vec!["First".to_string()]));
}

#[test]
fn a_row_has_one_cell_a_column() {
    assert_eq!(row_of(&["a".into()], 3).len(), 3);
    assert_eq!(row_of(&["a".into(), "b".into(), "c".into()], 2).len(), 2);
}

#[test]
fn texts_are_cut_to_their_limits() {
    let b = button(&"i".repeat(5000), "label");
    assert_eq!(b.id.len(), MAX_NAME);
    let l = link("x", "y".repeat(5000));
    assert_eq!(l.link.unwrap().len(), MAX_LINK);
    let Block::Fields(f) = fields((0..300).map(|i| (i.to_string(), "v"))) else { panic!() };
    assert_eq!(f.len(), MAX_LIST);
}

#[test]
fn a_split_takes_at_most_eight_and_nothing_is_left_unattached() {
    let mut v = ViewBuilder::new("t");
    let root = v.block(1, 0, split(true));
    for id in 0..8 {
        assert!(v.child(root, "", 10 + id, 0, note("a")).is_some());
    }
    assert_eq!(v.child(root, "", 99, 0, note("a")), None);
    assert_eq!(v.finish().blocks.len(), 9);
}
