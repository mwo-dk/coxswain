//! What old files hold, said the same way in both apps: an old picture's format, size and
//! colours, a tracker module's channels and samples, how many messages a mailbox has, how
//! many pages a comic, a dBase table's records and fields, what a local model holds
//! (`local_models::facts`), which part of a 7z split into parts a file is. The desktop app shows them under
//! the preview, the terminal app in Properties (**Alt+Enter**) and beside their preview blocks.
//! A neural network model's facts come from `neural`.

use std::path::Path;

use crate::t;

/// Which part a file named `name` is of an archive split into parts, as a facts line: a later
/// part of a 7z (`x.7z.002`) or an earlier one of a zip (`x.z01`).
pub fn part(name: &str) -> Option<(String, String)> {
    if let Some((n, first)) = crate::archive::part_of(name) {
        return Some((t!("facts.part"), t!("facts.part_of", "n" => n, "first" => first)));
    }
    let (n, last) = crate::archive::zip_part_of(name)?;
    Some((t!("facts.part"), t!("facts.zip_part_of", "n" => n, "last" => last)))
}

/// An archive whose files are mostly games (chess, Go, draughts, shogi, xiangqi, bridge): how
/// many of the first 2000 it lists, as a facts line, so the preview says to open it.
fn games(path: &Path) -> Option<(String, String)> {
    let (list, more) = crate::archive::list(path, 2000).ok()?;
    let files: Vec<_> = list.iter().filter(|e| !e.is_dir).collect();
    let n = files.iter().filter(|e| crate::chess::format(Path::new(&e.name)).is_some()).count();
    (n > 0 && n * 2 > files.len()).then(|| {
        let total = if more { format!("{}+", files.len()) } else { files.len().to_string() };
        (t!("facts.games"), t!("facts.games_in", "n" => n, "total" => total))
    })
}

/// The facts of `path` as (label, value) lines; `None` for a file of none of these kinds, and
/// for one only in the cloud (reading it would download it).
pub fn of(path: &Path) -> Option<Vec<(String, String)>> {
    if crate::cloud::unasked(path) {
        return None;
    }
    // A model; a Core ML package is a folder.
    #[cfg(feature = "neural_networks")]
    if crate::neural::named(path) {
        return crate::neural::read(path).map(|m| crate::neural::facts(&m));
    }
    // A part of an archive split into parts: by its name, nothing read (inside an archive too).
    if let Some(line) = part(&path.file_name()?.to_string_lossy()) {
        return Some(vec![line]);
    }
    if !path.is_file() {
        return None;
    }
    if crate::pictures::named(path) {
        return crate::pictures::facts(path);
    }
    if crate::music::named(path) {
        return crate::music::read(path).map(|m| crate::music::facts(&m));
    }
    if crate::archive::is_image(path) {
        return crate::container_image::facts(path);
    }
    if crate::archive::is_archive(path) {
        return games(path).map(|g| vec![g]);
    }
    if let Some(f) = crate::local_models::facts(path) {
        return Some(f);
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "mbox" => {
            // Counted, not listed: no message is read.
            let (n, more) = crate::extract::mail::count(path).ok()?;
            let n = if more { format!("{n}+") } else { n.to_string() };
            Some(vec![(t!("facts.messages"), n)])
        }
        "cbz" => Some(vec![(t!("facts.pages"), crate::archive::pages(path).ok()?.len().to_string())]),
        "dbf" => {
            let (_, tb) = crate::dbf::open(path)?;
            Some(vec![
                (t!("facts.format"), "dBase".into()),
                (t!("preview.db_rows"), tb.records.to_string()),
                (t!("facts.fields"), tb.fields.len().to_string()),
                (t!("facts.code_page"), tb.code_page.to_string()),
                (t!("facts.updated"), tb.updated.clone()),
            ])
        }
        _ => None,
    }
}

#[cfg(all(test, feature = "documents", feature = "old_formats"))]
mod tests {
    use super::*;

    #[test]
    fn facts_and_pages_of_old_files() {
        let d = crate::pictures::tests::folder("facts");
        let m = d.join("launch.mod");
        std::fs::write(&m, crate::music::tests::protracker_bytes()).unwrap();
        let f = of(&m).unwrap();
        assert!(f.iter().any(|(_, v)| v.starts_with("ProTracker")), "{f:?}");
        // Modula-2 source named .mod is no module: no facts, the viewer shows it.
        let src = d.join("Hello.mod");
        std::fs::write(&src, "MODULE Hello;\nEND Hello.\n").unwrap();
        assert!(of(&src).is_none());
        let dbf = d.join("fleet.dbf");
        std::fs::write(&dbf, crate::dbf::tests::table(&[(b"Ada", "1.00", "20261019", true)])).unwrap();
        assert_eq!(of(&dbf).unwrap()[1].1, "1");
        // A workbook: no text here, F3 shows its sheets as tables (`preview::tables`), its cells
        // in place where the sheet names none.
        let book = d.join("fuel.xlsx");
        crate::extract::tests::zip_file(&book, &[
            ("xl/workbook.xml", br#"<workbook><sheets><sheet name="Fuel" r:id="rId1"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
            ("xl/worksheets/sheet1.xml", br#"<worksheet><sheetData><row><c t="inlineStr"><is><t>Tank</t></is></c><c><v>1840</v></c></row></sheetData></worksheet>"#),
        ]);
        let g = crate::extract::sheet::grid(&book).unwrap();
        assert_eq!((g.sheets[0].name.as_str(), &g.sheets[0].cells[..]), ("Fuel", &[(0, 0, "Tank".to_string()), (0, 1, "1840".to_string())][..]));
        assert!(of(&d.join("notes.txt")).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
