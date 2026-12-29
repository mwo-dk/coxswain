use super::*;
use crate::preview::{Got as G, Host, Text};
use std::time::Instant;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/bom/testdata")
        .join(name)
}

fn open(path: &Path) -> Host<crate::preview::Session> {
    Host::open(
        Files::path(path),
        "bom",
        Offer::terminal("en-GB", 120, 40),
        Instant::now(),
    )
    .unwrap()
}

fn s(a: &Arena<'_>, t: &Text<'_>) -> String {
    a.str(t).to_string()
}

/// The view's buttons (label, id), its fields and its blocks' ids and revisions.
struct Seen {
    buttons: Vec<(String, String)>,
    blocks: Vec<(u32, u32)>,
    status: String,
    regions: usize,
}

fn seen(h: &mut Host<crate::preview::Session>) -> Seen {
    h.view(|a| Seen {
        buttons: a
            .buttons
            .iter()
            .map(|b| (s(a, &b.label), s(a, &b.id)))
            .collect(),
        blocks: a.blocks.iter().map(|p| (p.id, p.revision)).collect(),
        status: s(a, &a.head.status),
        regions: a.regions.len(),
    })
    .unwrap()
}

/// The details' lines, as text.
fn details(h: &mut Host<crate::preview::Session>) -> Vec<String> {
    let r = rev(&seen(h), FIELDS);
    h.fetch(FIELDS, r, Want::Lines(0..1000), Instant::now(), |a| {
        a.lines
            .iter()
            .map(|l| {
                a.spans[l.start as usize..l.end as usize]
                    .iter()
                    .map(|sp| s(a, &sp.text))
                    .collect::<String>()
            })
            .collect()
    })
    .unwrap()
}

fn rev(v: &Seen, id: u32) -> u32 {
    v.blocks.iter().find(|b| b.0 == id).unwrap().1
}

/// A node's children: (id, label, cells).
fn children(
    h: &mut Host<crate::preview::Session>,
    parent: Option<u64>,
) -> Vec<(u64, String, Vec<String>)> {
    let r = rev(&seen(h), TREE);
    h.fetch(
        TREE,
        r,
        Want::Children(parent, 0..1000),
        Instant::now(),
        |a| {
            a.nodes
                .iter()
                .map(|n| {
                    let label: String = a.spans[n.label.start as usize..n.label.end as usize]
                        .iter()
                        .map(|sp| s(a, &sp.text))
                        .collect();
                    let cells = a.texts[n.cells.start as usize..n.cells.end as usize]
                        .iter()
                        .map(|t| s(a, t))
                        .collect();
                    (n.id, label, cells)
                })
                .collect()
        },
    )
    .unwrap()
}

fn press(h: &mut Host<crate::preview::Session>, id: &str, text: Option<&str>) -> Next {
    h.event(Event::Press(id, text), Instant::now()).unwrap()
}

#[test]
fn the_tree_by_range_with_ratings_details_and_filters() {
    let mut h = open(&fixture("cbomkit/keycloak.cdx.json"));
    let v = seen(&mut h);
    assert!(
        v.buttons.iter().any(|(l, _)| l == "Disallowed 3"),
        "{:?}",
        v.buttons
    );
    // The root is picked first: its rating and why.
    let d = details(&mut h);
    assert!(
        d.iter()
            .any(|x| x.contains("The worst below it is DSA: Disallowed")),
        "{d:?}"
    );
    // Its reason names DSA: a button goes there, and the details are DSA's.
    let goto = seen(&mut h)
        .buttons
        .into_iter()
        .find(|(l, _)| l == "→ DSA")
        .map(|(_, id)| id)
        .unwrap();
    press(&mut h, &goto, None);
    let d = details(&mut h);
    assert!(
        d.iter()
            .any(|x| x.contains("DSA (2048-bit key): Disallowed")),
        "{d:?}"
    );
    press(&mut h, "goto:0", None);
    let roots = children(&mut h, None);
    assert_eq!(roots.len(), 1);
    assert!(roots[0].1.contains("keycloak"));
    // A group is rated too: the worst below it, as its dot (#1573).
    assert_eq!(roots[0].2[0], "Disallowed");

    // 2 keeps what is disallowed; hidden, only that and what it sits in.
    press(&mut h, "s1", None);
    press(&mut h, "hide", None);
    let mut found = None;
    let mut todo = vec![0u64];
    while let Some(p) = todo.pop() {
        for (id, label, cells) in children(&mut h, Some(p)) {
            assert!(!label.contains("RSA-2048"), "hidden: {label}");
            if label == "● DSA" {
                assert_eq!(cells[0], "Disallowed");
                found = Some(id);
            }
            todo.push(id);
        }
    }
    let dsa = found.expect("DSA is kept");
    let v = seen(&mut h);
    let tree = rev(&v, TREE);
    h.event(Event::Point(TREE, Target::Node(dsa)), Instant::now())
        .unwrap();
    let v = seen(&mut h);
    assert_eq!(
        rev(&v, TREE),
        tree,
        "the cursor resting on a row keeps the tree's rows"
    );
    let text = details(&mut h);
    assert!(
        text.iter()
            .any(|l| l.contains("DSA (2048-bit key): Disallowed")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|l| l.contains("Source: FIPS 186-5")),
        "{text:?}"
    );
    assert!(text.iter().any(|l| l.starts_with("What to do")), "{text:?}");
    assert!(
        text.iter().any(|l| l.contains("(Not next to this BOM)")),
        "{text:?}"
    );

    // Not next to this BOM: nothing to show, so the app opens or closes the row itself.
    assert_eq!(
        h.event(Event::Pick(TREE, Target::Node(dsa)), Instant::now())
            .unwrap(),
        Next::Same
    );

    // A search finds nothing: said on the status line; clear takes everything back.
    press(&mut h, "search", Some("no such thing"));
    assert_eq!(seen(&mut h).status, "Nothing matches the filters.");
    press(&mut h, "clear", None);
    assert!(seen(&mut h).status.is_empty());
    // A stale revision is said, not served.
    assert!(matches!(
        h.fetch(
            TREE,
            tree,
            Want::Children(None, 0..10),
            Instant::now(),
            |_| ()
        ),
        Err(Error::Stale)
    ));
    assert!(!crate::preview::host::searched(&mut open(&fixture("cbomkit/keycloak.cdx.json"))).is_empty());

}

#[test]
fn the_sunburst_is_a_picture_with_arcs_to_pick() {
    let mut h = open(&fixture("cbomkit/keycloak.cdx.json"));
    let v = seen(&mut h);
    assert!(v.regions > 0);
    let png = h
        .fetch(
            SUNBURST,
            rev(&v, SUNBURST),
            Want::Tile(0, 0, 0),
            Instant::now(),
            |a| match a.got {
                G::Tile(p) => p.to_vec(),
                _ => vec![],
            },
        )
        .unwrap();
    let img = image::load_from_memory(&png).unwrap();
    assert_eq!((img.width(), img.height()), (SUN, SUN));
    // Picking the first arc zooms into it; zoom out goes back.
    h.event(Event::Pick(SUNBURST, Target::Region(0)), Instant::now())
        .unwrap();
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    assert_ne!(b.zoom, 0);
    assert_eq!(b.selected, b.zoom);
    press(&mut h, "zoom_out", None);
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    assert_eq!(b.zoom, 0);
    // A merged "n more" arc can be picked too: it zooms into what it sits in, and says how many
    // it stands for (#1445).
    let mut b = BomPreview::open(Files::path(fixture("cbomkit/keycloak.cdx.json"))).unwrap();
    let parent = (1..b.l.tree.len() as u32).find(|&i| !b.children(i).is_empty()).unwrap();
    b.arcs = vec![bv::Arc { node: None, parent, count: 3, status: Status::Safe, depth: 2, a0: 0.0, a1: 10.0 }];
    b.regions = vec![0];
    let mut a = Arena::default();
    b.view(&mut a);
    assert!(a.regions.iter().any(|r| a.str(&r.tip).starts_with("3 more")));
    drop(a);
    assert_eq!(b.event(Event::Pick(SUNBURST, Target::Region(0))).unwrap(), Next::View);
    assert_eq!((b.selected, b.zoom), (parent, parent));
    // Merged arcs around the middle: nothing further to zoom into.
    b.arcs = vec![bv::Arc { node: None, parent, count: 3, status: Status::Safe, depth: 1, a0: 0.0, a1: 10.0 }];
    b.regions = vec![0];
    assert_eq!(b.event(Event::Pick(SUNBURST, Target::Region(0))).unwrap(), Next::Same);
}

/// The kind and family buttons: one per kind and family the BOM has, with its count, several
/// on at once (#1445).
#[test]
fn kinds_and_families_are_chips_with_counts() {
    let mut h = open(&fixture("cbomkit/keycloak.cdx.json"));
    let chips: Vec<(String, String)> = seen(&mut h).buttons.into_iter().filter(|(_, id)| id.starts_with("kind:") || id.starts_with("family:")).collect();
    assert!(chips.iter().any(|(l, id)| id.starts_with("kind:") && l.starts_with("Algorithms ")), "{chips:?}");
    assert!(chips.iter().any(|(l, id)| id.starts_with("family:") && l.chars().last().unwrap().is_ascii_digit()), "{chips:?}");
    let kinds: Vec<&String> = chips.iter().filter(|(_, id)| id.starts_with("kind:")).map(|(_, id)| id).collect();
    assert!(kinds.len() >= 2, "{chips:?}");
    press(&mut h, kinds[0], None);
    press(&mut h, kinds[1], None);
    let on: Vec<String> = seen(&mut h).buttons.into_iter().filter(|(l, id)| id.starts_with("kind:") && l.starts_with('✓')).map(|(_, id)| id).collect();
    assert_eq!(on, [kinds[0].clone(), kinds[1].clone()]);
    press(&mut h, kinds[0], None);
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    assert_eq!(b.filter.kind.len(), 1, "pressed again: off");
    press(&mut h, "clear", None);
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    assert!(b.filter.kind.is_empty());
}

#[test]
fn compare_with_an_older_version_picked_as_a_file() {
    let dir =
        std::env::temp_dir().join(format!("coxswain-test-preview-bom-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut doc: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("cbomkit/keycloak.cdx.json")).unwrap(),
    )
    .unwrap();
    // A month ago there was no DSA, nor the two keys for it.
    let dsa = |c: &serde_json::Value| {
        c["name"] == "DSA"
            || c["evidence"]["occurrences"][0]["location"]
                .as_str()
                .is_some_and(|l| l.ends_with("DSAKeyValueType.java"))
    };
    doc["components"]
        .as_array_mut()
        .unwrap()
        .retain(|c| !dsa(c));
    let old = dir.join("old.cdx.json");
    std::fs::write(&old, doc.to_string()).unwrap();

    let mut h = open(&fixture("cbomkit/keycloak.cdx.json"));
    assert!(matches!(press(&mut h, "compare", None), Next::PickFile(_)));
    h.picked(Some(Source::Path(old.clone())), Instant::now())
        .unwrap();
    let v = seen(&mut h);
    assert!(
        v.buttons.iter().any(|(l, _)| l == "3 new risks"),
        "{:?}",
        v.buttons
    );
    // Only the new risks: the DSA and its two keys, and what they sit in.
    press(&mut h, "risk", None);
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    let changed: Vec<&str> = (0..b.l.tree.len())
        .filter(|&i| b.matches[i])
        .map(|i| b.l.node(i as u32).label.as_str())
        .collect();
    assert_eq!(
        changed,
        [
            "key@b627000e-ed4e-449c-acb9-4e9547d6ee93",
            "DSA",
            "key@58af0705-bf7c-4abc-9f49-5b3ed8dd31ca"
        ]
    );
    // Another grouping compares again, with the same file.
    h.event(Event::Choose("mode", 1), Instant::now()).unwrap();
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    assert!(
        matches!(&b.compare, Some(Compared { result: Ok(d), .. }) if d.change.len() == b.l.tree.len())
    );
    press(&mut h, "compare", None);
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    assert!(b.compare.is_none());
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A plain SBOM rates nothing: its rows say no rating, not "Not rated" on every one (#1573).
#[test]
fn a_plain_sbom_names_no_rating() {
    let dir = std::env::temp_dir().join(format!("coxswain-test-preview-sbom-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("bom.cdx.json");
    std::fs::write(
        &f,
        r#"{"bomFormat":"CycloneDX","specVersion":"1.6","components":[{"type":"library","name":"serde","version":"1.0.0"},{"type":"library","name":"rand","version":"0.9.0"}]}"#,
    )
    .unwrap();
    let mut h = open(&f);
    let mut todo = vec![None];
    let mut rows = 0;
    while let Some(p) = todo.pop() {
        for (id, label, cells) in children(&mut h, p) {
            assert_eq!(cells[0], "", "{label}");
            rows += 1;
            todo.push(Some(id));
        }
    }
    assert!(rows >= 2, "{rows} rows");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_is_no_bom_says_why() {
    let dir = std::env::temp_dir().join(format!(
        "coxswain-test-preview-nobom-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("bom.json");
    std::fs::write(&f, "{}").unwrap();
    let r = Host::<crate::preview::Session>::open(
        Files::path(&f),
        "bom",
        Offer::terminal("en-GB", 80, 24),
        Instant::now(),
    );
    assert!(matches!(r, Err(Error::Failed(_))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shares_add_up_to_a_hundred() {
    for s in [&[8u8, 5, 4, 50, 30][..], &[8, 50, 30], &[1]] {
        assert_eq!(
            fit_shares(s).iter().map(|&x| u32::from(x)).sum::<u32>(),
            100
        );
    }
}

#[test]
fn a_row_picked_again_shows_its_file() {
    // A repository with its CBOM at the top, as CBOMkit leaves it.
    let dir = std::env::temp_dir().join(format!(
        "coxswain-test-preview-bomfile-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let src = [
        "core", "src", "main", "java", "org", "keycloak", "jose", "jwk",
    ]
    .iter()
    .fold(dir.clone(), |p, s| p.join(s));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("JWKParser.java"), "class JWKParser {}\n").unwrap();
    let bom = dir.join("cbom.json");
    std::fs::copy(fixture("cbomkit/keycloak.cdx.json"), &bom).unwrap();
    let mut h = open(&bom);
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    let rsa = b.labels.iter().position(|l| l == "RSA-2048").unwrap() as u64;
    assert_eq!(
        h.event(Event::Point(TREE, Target::Node(rsa)), Instant::now())
            .unwrap(),
        Next::View
    );
    assert!(seen(&mut h).buttons.iter().any(|(_, id)| id == "show"));
    let shown = src.join("JWKParser.java");
    assert_eq!(
        h.event(Event::Pick(TREE, Target::Node(rsa)), Instant::now())
            .unwrap(),
        Next::Show(shown.clone())
    );
    assert_eq!(press(&mut h, "show", None), Next::Show(shown.clone()));
    // Each place under "Found in" is a link to its file (#1445).
    let rev = h.view(|a| a.blocks.iter().find(|p| p.id == FIELDS).unwrap().revision).unwrap();
    let links: Vec<String> = h
        .fetch(FIELDS, rev, Want::Lines(0..1000), Instant::now(), |a| {
            a.spans.iter().filter_map(|sp| sp.link.as_ref().map(|l| a.str(l).to_string())).collect()
        })
        .unwrap();
    let place = links.iter().find(|l| l.contains("JWKParser.java")).unwrap_or_else(|| panic!("{links:?}"));
    assert_eq!(h.event(Event::Follow(place), Instant::now()).unwrap(), Next::Show(shown));
    assert_eq!(h.event(Event::Follow("../../etc/passwd"), Instant::now()).unwrap(), Next::Same, "only a place the node is found in");
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_tree_opens_two_levels_and_to_a_node_a_link_names() {
    let mut h = open(&fixture("cbomkit/keycloak.cdx.json"));
    let first = h
        .view(|a| {
            (
                a.head.reveal,
                a.head.follow,
                a.opens.iter().map(|o| o.node).collect::<Vec<_>>(),
            )
        })
        .unwrap();
    assert!(first.1, "the details follow the cursor");
    assert!(
        first.2.contains(&0) && first.2.len() > 1,
        "the root and its children: {:?}",
        first.2
    );
    let goto = seen(&mut h)
        .buttons
        .into_iter()
        .find(|(l, _)| l == "→ DSA")
        .map(|(_, id)| id)
        .unwrap();
    press(&mut h, &goto, None);
    let Some(crate::preview::Session::Bom(b)) = h.session() else {
        unreachable!()
    };
    let dsa = b.selected;
    let parents: Vec<u64> = std::iter::successors(b.l.tree.parent[dsa as usize], |&p| {
        b.l.tree.parent[p as usize]
    })
    .map(u64::from)
    .collect();
    let (reveal, opens, cursor) = h
        .view(|a| {
            (
                a.head.reveal,
                a.opens.iter().map(|o| o.node).collect::<Vec<_>>(),
                a.head.cursor,
            )
        })
        .unwrap();
    assert!(reveal > first.0);
    assert!(
        parents.iter().all(|p| opens.contains(p)),
        "{parents:?} in {opens:?}"
    );
    let (_, parent, index) = cursor.unwrap();
    assert_eq!(parent, parents.first().copied());
    let kids = children(&mut h, parent);
    assert_eq!(kids[index as usize].0, dsa as u64, "the cursor is on DSA");
}

#[test]
fn no_button_takes_a_key_of_the_previews_own() {
    let mut h = open(&fixture("cbomkit/keycloak.cdx.json"));
    let keys: Vec<String> = h.view(|a| a.buttons.iter().map(|b| s(a, &b.key)).collect()).unwrap();
    for k in keys.iter().filter(|k| !k.is_empty()) {
        let key: crate::config::Key = k.parse().unwrap();
        assert!(!crate::preview_keys::reserved(&key), "{k}");
    }
}

/// The details are made once per revision of their block, not on every view and fetch (#1444).
#[test]
fn the_details_are_made_once_per_selection() {
    let mut b = BomPreview::open(Files::path(fixture("cbomkit/keycloak.cdx.json"))).unwrap();
    for _ in 0..3 {
        b.view(&mut Arena::default());
        b.fetch(b.id(FIELDS), b.raw_revision + b.revision, Want::Lines(0..50)).unwrap();
    }
    assert_eq!(b.details_made.get(), 1);
    b.select(1);
    b.view(&mut Arena::default());
    assert_eq!(b.details_made.get(), 2, "another node: its details");
}

/// Wide, the details sit beside the tree, as the old window had them; narrow, below (#1573).
#[test]
fn the_details_sit_beside_the_tree_when_wide() {
    let path = fixture("cbomkit/keycloak.cdx.json");
    for (offer, beside) in [
        (Offer::terminal("en-GB", 120, 40), true),
        (Offer::terminal("en-GB", 60, 40), false),
        (Offer::desktop("en-GB", 1200, 700), true),
        (Offer::desktop("en-GB", 340, 700), false),
    ] {
        let mut h = Host::<crate::preview::Session>::open(Files::path(&path), "bom", offer.clone(), Instant::now()).unwrap();
        let split = h
            .view(|a| {
                a.blocks.iter().find(|p| p.id == BESIDE).map(|p| match &p.block {
                    Block::Split { across, children, .. } => (*across, a.children[children.start as usize..children.end as usize].to_vec()),
                    _ => panic!("{p:?}"),
                })
            })
            .unwrap();
        match split {
            Some((across, kids)) => {
                assert!(beside && across, "{offer:?}");
                let ids = h.view(|a| kids.iter().map(|&k| a.blocks[k as usize].id).collect::<Vec<_>>()).unwrap();
                assert_eq!(ids, [MAIN, DETAILS], "{offer:?}");
            }
            None => assert!(!beside, "{offer:?}"),
        }
    }
}
