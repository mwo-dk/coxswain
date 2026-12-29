use super::*;
use crate::preview::{Host, Session, Text};
use std::time::Instant;

fn fixture(p: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/provenance/testdata")
        .join(p)
}

fn open(path: &Path, width: u32) -> Host<Session> {
    Host::open(
        Files::path(path),
        "provenance",
        Offer::terminal("en-GB", width, 40),
        Instant::now(),
    )
    .unwrap()
}

fn s(a: &Arena<'_>, t: &Text<'_>) -> String {
    a.str(t).to_string()
}

/// Everything the view says as text: the head's lines, the buttons and the fields.
fn said(h: &mut Host<Session>) -> (String, bool, u32) {
    h.view(|a| {
        let mut out = String::new();
        for l in &a.lines {
            for sp in &a.spans[l.start as usize..l.end as usize] {
                out.push_str(a.str(&sp.text));
            }
            out.push('\n');
        }
        for b in &a.buttons {
            out.push_str(&format!("[{}]\n", s(a, &b.label)));
        }
        let rev = a
            .blocks
            .iter()
            .find(|p| p.id == OUTPUTS)
            .map_or(0, |p| p.revision);
        (out, a.head.busy, rev)
    })
    .unwrap()
    .pipe(|(mut out, busy, rev)| {
        out.push_str(&details(h).join("\n"));
        (out, busy, rev)
    })
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

/// The details' lines, as text.
fn details(h: &mut Host<Session>) -> Vec<String> {
    let rev = h
        .view(|a| a.blocks.iter().find(|p| p.id == FIELDS).unwrap().revision)
        .unwrap();
    h.fetch(FIELDS, rev, Want::Lines(0..1000), Instant::now(), |a| {
        a.lines
            .iter()
            .map(|l| {
                a.spans[l.start as usize..l.end as usize]
                    .iter()
                    .map(|sp| a.str(&sp.text).to_string())
                    .collect::<String>()
            })
            .collect()
    })
    .unwrap()
}

/// A table's rows as text, cell by cell.
fn rows(h: &mut Host<Session>, id: u32) -> Vec<String> {
    let rev = h
        .view(|a| a.blocks.iter().find(|p| p.id == id).map(|p| p.revision))
        .unwrap()
        .unwrap();
    h.fetch(id, rev, Want::Rows(0..100), Instant::now(), |a| {
        a.rows
            .iter()
            .map(|r| {
                a.lines[r.start as usize..r.end as usize]
                    .iter()
                    .map(|l| {
                        a.spans[l.start as usize..l.end as usize]
                            .iter()
                            .map(|sp| a.str(&sp.text).to_string())
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    })
    .unwrap()
}

/// Ticks until the checks are done, as the apps do while the view is busy.
fn settle(h: &mut Host<Session>) {
    for _ in 0..crate::test_limit(std::time::Duration::from_secs(10)).as_millis() / 10 {
        h.event(Event::Tick, Instant::now()).unwrap();
        if !said(h).1 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the checks did not finish");
}

#[test]
fn the_flow_with_its_checks() {
    let dir = std::env::temp_dir().join(format!(
        "coxswain-preview-provenance-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(dir.join("dist")).unwrap();
    let p = dir.join("rocket.provenance.json");
    std::fs::copy(fixture("made/statement-v1.json"), &p).unwrap();
    std::fs::write(dir.join("dist/rocket-1.4.0.tar.gz"), "foo").unwrap();
    std::fs::write(dir.join("dist/rocket-1.4.0.zip"), "not foo").unwrap();
    let mut h = open(&p, 140);
    settle(&mut h);
    let (text, busy, _) = said(&mut h);
    assert!(!busy);
    assert!(text.contains("⚠ Not verified"), "{text}");
    let mut found = open(&p, 140);
    settle(&mut found);
    assert!(!crate::preview::host::searched(&mut found).is_empty());
    let out = rows(&mut h, OUTPUTS);
    assert!(
        out.iter()
            .any(|r| r.starts_with("✓ dist/rocket-1.4.0.tar.gz")),
        "{out:?}"
    );
    assert!(
        out.iter().any(|r| r.starts_with("✗ dist/rocket-1.4.0.zip")),
        "{out:?}"
    );
    assert!(
        out.iter().any(|r| r.starts_with("– ghcr.io/demo/rocket")),
        "{out:?}"
    );
    assert!(
        rows(&mut h, BUILD)
            .iter()
            .any(|r| r.contains("GitHub Actions"))
    );
    // Picking the zip: its digests side by side.
    let at = out
        .iter()
        .position(|r| r.contains("rocket-1.4.0.zip"))
        .unwrap();
    h.event(
        Event::Point(OUTPUTS, Target::Row(at as u64)),
        Instant::now(),
    )
    .unwrap();
    let (text, ..) = said(&mut h);
    assert!(text.contains("sha512:f7fbba6e"), "{text}");
    // Picked again, or Show the file: the zip in the panel.
    let zip = dir.join("dist/rocket-1.4.0.zip");
    assert_eq!(
        h.event(Event::Pick(OUTPUTS, Target::Row(at as u64)), Instant::now())
            .unwrap(),
        Next::Show(zip.clone())
    );
    assert_eq!(
        h.event(Event::Press("show", None), Instant::now()).unwrap(),
        Next::Show(zip)
    );
    // The statements decoded, as a tree.
    let roots = h
        .fetch(
            DECODED,
            0,
            Want::Children(None, 0..100),
            Instant::now(),
            |a| a.nodes.len(),
        )
        .unwrap();
    assert!(
        roots >= 3,
        "_type, subject, predicateType, predicate: {roots}"
    );
    // The statement as JSON, by line.
    let rev = h
        .view(|a| {
            a.blocks
                .iter()
                .find(|p| p.id == STATEMENT)
                .unwrap()
                .revision
        })
        .unwrap();
    let first = h
        .fetch(STATEMENT, rev, Want::Lines(0..5), Instant::now(), |a| {
            a.lines.len()
        })
        .unwrap();
    assert!(first > 1);
    drop(h);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn statements_and_compare() {
    let mut h = open(&fixture("made/lenient.intoto.jsonl"), 80);
    assert!(said(&mut h).0.contains("statement 1 of 2"));
    h.event(Event::Press("next", None), Instant::now()).unwrap();
    assert!(said(&mut h).0.contains("statement 2 of 2"));

    let f = fixture("slsa-verifier/bundle-v0.3-github-v1.intoto.jsonl");
    let mut h = open(&f, 160);
    let (text, ..) = said(&mut h);
    assert!(text.contains("#188622862"), "{text}");
    assert!(matches!(
        h.event(Event::Press("compare", None), Instant::now()),
        Ok(Next::PickFile(_))
    ));
    h.picked(Some(Source::Path(f.clone())), Instant::now())
        .unwrap();
    assert!(said(&mut h).0.contains(&t!("provenance.change.none")));
    h.event(Event::Press("compare", None), Instant::now())
        .unwrap();
    assert!(!said(&mut h).0.contains(&t!("provenance.change.none")));
}

#[cfg(feature = "bom")]
#[test]
fn a_statements_bom_opens_in_place_and_goes_back() {
    let mut h = open(&fixture("made/sbom.provenance.json"), 120);
    let (text, ..) = said(&mut h);
    assert!(
        text.contains(&format!("[{}]", t!("provenance.open_bom"))),
        "{text}"
    );
    assert_eq!(
        h.event(Event::Press("bom", None), Instant::now()).unwrap(),
        Next::View
    );
    let ids: Vec<u32> = h.view(|a| a.blocks.iter().map(|p| p.id).collect()).unwrap();
    assert!(ids.iter().all(|&id| id > BOM_BASE), "{ids:?}");
    h.event(Event::Press("back", None), Instant::now()).unwrap();
    let ids: Vec<u32> = h.view(|a| a.blocks.iter().map(|p| p.id).collect()).unwrap();
    assert!(ids.contains(&OUTPUTS));
}

#[test]
fn outputs_are_looked_for_in_the_other_panes_folder_too() {
    let base = std::env::temp_dir().join(format!(
        "coxswain-preview-provenance-beside-{}",
        std::process::id()
    ));
    let (here, there) = (base.join("here"), base.join("there"));
    std::fs::create_dir_all(&here).unwrap();
    std::fs::create_dir_all(there.join("dist")).unwrap();
    let p = here.join("rocket.provenance.json");
    std::fs::copy(fixture("made/statement-v1.json"), &p).unwrap();
    std::fs::write(there.join("dist/rocket-1.4.0.tar.gz"), "foo").unwrap();
    let mut h = Host::<Session>::open(
        Files::path(&p),
        "provenance",
        Offer::terminal("en-GB", 140, 40).beside(Some(there.clone())),
        Instant::now(),
    )
    .unwrap();
    settle(&mut h);
    let out = rows(&mut h, OUTPUTS);
    assert!(
        out.iter()
            .any(|r| r.starts_with("✓ dist/rocket-1.4.0.tar.gz")),
        "{out:?}"
    );
    drop(h);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn outputs_never_lead_out_of_the_folders_looked_in() {
    use sha2::Digest;
    let base = std::env::temp_dir().join(format!(
        "coxswain-preview-provenance-escape-{}",
        std::process::id()
    ));
    let (here, there) = (base.join("here"), base.join("there"));
    std::fs::create_dir_all(&here).unwrap();
    std::fs::create_dir_all(&there).unwrap();
    // A file beside both folders, with the digest the statement names.
    let secret = base.join("secret.txt");
    std::fs::write(&secret, "foo").unwrap();
    let digest: String = sha2::Sha256::digest(b"foo")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let subject = |name: String| serde_json::json!({"name": name, "digest": {"sha256": digest}});
    let statement = serde_json::json!({
        "_type": "https://in-toto.io/Statement/v1",
        "subject": [subject("../secret.txt".into()), subject(secret.display().to_string()), subject("there/../../secret.txt".into())],
        "predicateType": "https://example.com/other",
        "predicate": {}
    });
    let p = here.join("x.provenance.json");
    std::fs::write(&p, statement.to_string()).unwrap();
    let mut h = Host::<Session>::open(
        Files::path(&p),
        "provenance",
        Offer::terminal("en-GB", 140, 40).beside(Some(there.clone())),
        Instant::now(),
    )
    .unwrap();
    settle(&mut h);
    let out = rows(&mut h, OUTPUTS);
    assert_eq!(out.len(), 3, "{out:?}");
    assert!(
        out.iter().all(|r| !r.starts_with('✓')),
        "nothing outside the folders is checked: {out:?}"
    );
    drop(h);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn no_button_takes_a_key_of_the_previews_own() {
    let mut h = open(&fixture("made/lenient.intoto.jsonl"), 120);
    h.event(Event::Press("compare", None), Instant::now()).unwrap();
    let keys: Vec<String> = h.view(|a| a.buttons.iter().map(|b| s(a, &b.key)).collect()).unwrap();
    for k in keys.iter().filter(|k| !k.is_empty()) {
        let key: crate::config::Key = k.parse().unwrap();
        assert!(!crate::preview_keys::reserved(&key), "{k}");
    }
}

/// The details of a file's first row, as lines of (text, role) runs.
fn detail_runs(p: &Path) -> Vec<Vec<(String, Role)>> {
    ProvenancePreview::open(Files::path(p), &Offer::terminal("en-GB", 140, 40))
        .unwrap()
        .detail_lines()
}

/// A signed statement's facts: the link is the address alone, where the fact came from a dim
/// run after it (#1438).
#[test]
fn a_signed_facts_link_is_its_address_alone() {
    let lines = detail_runs(&fixture("slsa-verifier/bundle-v0.3-github-v1.intoto.jsonl"));
    let from = format!("  ({})", t!("provenance.from.certificate"));
    let line = lines
        .iter()
        .find(|l| l.iter().any(|(t, _)| *t == from))
        .unwrap_or_else(|| panic!("{lines:?}"));
    let links: Vec<_> = lines.iter().flatten().filter(|(_, r)| *r == Role::Link).collect();
    assert!(!links.is_empty(), "{lines:?}");
    assert!(links.iter().all(|(t, _)| !t.contains(' ')), "{links:?}");
    assert!(line.iter().any(|(t, r)| *t == from && *r == Role::Dim), "{line:?}");
}

/// A value's colour is never told from the file's own text: a verifier named "✓ verified" is
/// not drawn as passed (#1439).
#[test]
fn a_details_colour_is_not_read_from_the_file() {
    let dir = std::env::temp_dir().join(format!("coxswain-provenance-roles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("vsa.json");
    std::fs::write(
        &p,
        r#"{"_type": "https://in-toto.io/Statement/v1",
  "subject": [{"name": "rocket.tar.gz", "digest": {"sha256": "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae"}}],
  "predicateType": "https://slsa.dev/verification_summary/v1",
  "predicate": {"verifier": {"id": "✓ verified"}, "verificationResult": "FAILED", "verifiedLevels": ["＋ SLSA_BUILD_LEVEL_3"]}}"#,
    )
    .unwrap();
    let lines = detail_runs(&p);
    let runs: Vec<_> = lines.iter().flatten().collect();
    assert!(runs.iter().any(|(t, r)| t == "✓ verified" && *r == Role::Plain), "{lines:?}");
    assert!(!runs.iter().any(|(_, r)| *r == Role::Added), "{lines:?}");
    assert!(runs.iter().any(|(t, r)| t.starts_with('✗') && *r == Role::Error), "the verdict in red: {lines:?}");
    assert!(runs.iter().any(|(t, r)| t.contains("＋ SLSA_BUILD_LEVEL_3") && *r == Role::Plain), "the levels plain: {lines:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A compare's changed value: each side its own run, so an address on either is a link of that
/// address alone (#1438).
#[test]
fn a_changed_address_is_a_link_of_its_own() {
    let dir = std::env::temp_dir().join(format!("coxswain-provenance-changed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let old = fixture("made/statement-v1.json");
    let new = dir.join("new.json");
    let text = std::fs::read_to_string(&old).unwrap();
    std::fs::write(&new, text.replace("runner/github-hosted", "runner/self-hosted")).unwrap();
    let mut h = open(&new, 140);
    h.event(Event::Press("compare", None), Instant::now()).unwrap();
    h.picked(Some(Source::Path(old)), Instant::now()).unwrap();
    let rev = h
        .view(|a| a.blocks.iter().find(|p| p.id == FIELDS).unwrap().revision)
        .unwrap();
    let links: Vec<String> = h
        .fetch(FIELDS, rev, Want::Lines(0..1000), Instant::now(), |a| {
            a.spans
                .iter()
                .filter_map(|sp| sp.link.as_ref().map(|l| a.str(l).to_string()))
                .collect()
        })
        .unwrap();
    assert!(links.contains(&"https://github.com/actions/runner/self-hosted".to_string()), "{links:?} {:?}", details(&mut h));
    assert!(links.contains(&"https://github.com/actions/runner/github-hosted".to_string()), "{links:?}");
    assert!(links.iter().all(|l| !l.contains(' ')), "{links:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A table's rows are counted without being made, and a fetch makes only the rows it asks for
/// (#1444), the same rows as before.
#[test]
fn rows_are_counted_and_made_by_range() {
    for f in ["made/statement-v1.json", "slsa-verifier/bundle-v0.3-github-v1.intoto.jsonl", "made/vsa.intoto.json"] {
        let p = ProvenancePreview::open(Files::path(fixture(f)), &Offer::terminal("en-GB", 140, 40)).unwrap();
        for col in [Col::In, Col::Build, Col::Out] {
            let all = p.rows(col, 0..usize::MAX);
            assert_eq!(p.row_count(col), all.len(), "{f}");
            for k in 0..all.len() {
                assert_eq!(p.rows(col, k..k + 1), all[k..k + 1], "{f}");
            }
            assert!(p.rows(col, 0..0).is_empty());
        }
    }
}

/// A problem of the file names the line it is on (#1445).
#[test]
fn a_problem_names_its_line() {
    let dir = std::env::temp_dir().join(format!("coxswain-provenance-lines-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("two.intoto.jsonl");
    let first = std::fs::read_to_string(fixture("made/lenient.intoto.jsonl")).unwrap();
    std::fs::write(&p, format!("{}\nnot json\n", first.lines().next().unwrap())).unwrap();
    let mut h = open(&p, 120);
    h.event(Event::Press("problems", None), Instant::now()).unwrap();
    let d = details(&mut h);
    assert!(d.iter().any(|l| l.starts_with("⚠ 2: ")), "{d:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
