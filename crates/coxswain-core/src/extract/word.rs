//! Word and OpenDocument text: .docx .docm .dotx (Office Open XML) and .odt .ott
//! (OpenDocument). Both are zip files of XML parts, and a few of the parts hold the text.
//!
//! The body is read first, then headers, footers, notes and comments: when the text is cut
//! at `MAX_TEXT`, it is the body that stays. The parts are unpacked one at a time, so no more
//! than one of them is in memory.
//!
//! The shared `xml_text` does not do here. A Word file has numbers between its tags that place
//! a picture, a table is to give one line for each row, and a text box, a note or a comment
//! stands in the middle of a paragraph without being part of its sentence.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

use quick_xml::name::QName;

use super::MAX_TEXT;

/// The most parts read of one file. Every section of a document can have headers and footers
/// of its own, and they mostly say the same.
const MAX_PARTS: usize = 100;

/// The most XML unpacked and parsed of one file, all parts together. A part can be all tags
/// and no text, and a tag costs the parser as much as a word: the time it takes to read a file
/// must not be the choice of who made the file. A document with this much XML has more text
/// than is kept, well before its end.
const MAX_XML: u64 = 16 * 1024 * 1024;
/// The most XML read of one file for the passages of the whole document (`super::whole_lines`),
/// read as it is unpacked; `TIME` stops it sooner.
const WHOLE_XML: u64 = 4 << 30;

/// The most runs and paragraphs inside each other kept track of: a document nests a few, a
/// crafted one opens millions and never closes them. Those deeper are counted, not kept.
const NESTED: usize = 256;

/// The longest style name kept, and the most styles: Word names a style in 253 characters at
/// most, and a document defines hundreds; a crafted one names thousands in megabytes each.
const STYLE_NAME: usize = 256;
const STYLES: usize = 1 << 16;

/// The most time one file is read for: what is read by then is its text. A file can make each
/// piece of text cost more than the last (runs opened and never closed, each asked whether it
/// hides its text), and the reader in the background must go on to the next file.
const TIME: std::time::Duration = std::time::Duration::from_secs(20);

type Zip = zip::ZipArchive<super::Metered>;

/// How a format keeps its text. An element is known by its name without the prefix, `w:p` by
/// `p`, as the prefix is the writer's choice. A name given with its prefix is that element
/// only: `dc:date` is when a comment was made, `text:date` is a date in the text.
struct Format {
    /// The parts that hold text, in the order they are read, without ".xml" and the number
    /// before it.
    parts: &'static [&'static str],
    /// Text counts inside these only.
    text: &'static [&'static str],
    /// These start a line and end one. Both, as what stands in the middle of a paragraph has
    /// paragraphs of its own, and "Before", "In the box", "after" are not one word.
    lines: &'static [&'static str],
    /// What these put into the text where they stand.
    signs: &'static [(&'static str, &'static str)],
    /// A cell of a table, which ends a word, and a row of one, which ends a line.
    cell: &'static str,
    row: &'static str,
    /// These are left out with all inside them.
    skip: &'static [&'static str],
}

/// Text is in `w:t`, and in `m:t` and `a:t` of formulas and drawings. Deleted text and field
/// codes are in elements of their own (`w:delText`, `w:instrText`), so they are never text.
/// A field to fill in (`w:sdt`) ends a line as a paragraph does: two of them side by side
/// are two answers, with nothing between them in the file. So does a run of a formula
/// (`m:r`): what stands over and under the line of a fraction has nothing between it.
static WORD: Format = Format {
    parts: &[
        "word/document",
        "word/header",
        "word/footer",
        "word/footnotes",
        "word/endnotes",
        "word/comments",
    ],
    text: &["t"],
    lines: &["p", "br", "cr", "sdt", "m:r"],
    signs: &[("tab", " "), ("ptab", " "), ("noBreakHyphen", "-")],
    cell: "tc",
    row: "tr",
    // Text that was moved away is read where it went. A text box is written twice, and the
    // second is a copy for older programs.
    skip: &["moveFrom", "Fallback"],
};

/// Text is in paragraphs and headings, and in the title and the description of a picture.
/// Headers and footers are in styles.xml.
static OPEN: Format = Format {
    parts: &["content", "styles"],
    text: &["p", "h", "title", "desc"],
    lines: &["p", "h", "title", "desc", "line-break"],
    signs: &[("tab", " "), ("s", " ")],
    cell: "table-cell",
    row: "table-row",
    // Deleted text, the number of a note, who made a comment and when (the initials have one
    // name in the standard and another in the files LibreOffice wrote before it), a picture
    // kept as text inside the document, and the code of a script set into the text.
    skip: &[
        "tracked-changes",
        "note-citation",
        "dc:creator",
        "dc:date",
        "creator-initials",
        "sender-initials",
        "binary-data",
        "script",
    ],
};

/// The text of a Word or OpenDocument file: its body, then its headers, footers, notes and
/// comments. `None` when the file is no such document, has no text, or is larger than `max`.
pub fn text(path: &Path, max: u64) -> Option<String> {
    let mut out = super::Text::new();
    read_into(path, max, &mut out)?;
    let out = out.end();
    (!out.trim().is_empty()).then_some(out)
}

/// `text` onto `out`. When `out` goes to a sink (`Text::to`), the whole document is read, as
/// far as `TIME` allows: its parts go to the sink as they are read, but the styles' headers.
pub(super) fn read_into(path: &Path, max: u64, out: &mut super::Text) -> Option<()> {
    let mut zip = super::open_zip(path, max)?;
    // An OpenDocument file with a password keeps its parts under their names, as ciphertext.
    if unpack(&mut zip, "META-INF/manifest.xml", 1 << 20)
        .is_some_and(|manifest| String::from_utf8_lossy(&manifest).contains("encryption-data"))
    {
        return None;
    }
    // A chart or a formula set into an OpenDocument text is a document of its own, in a
    // folder of its own, read after the styles as a presentation reads it.
    let mut parts: Vec<(usize, Option<&Format>, String)> = zip
        .file_names()
        .filter_map(Result::ok)
        .filter_map(|name| {
            let (at, format) = match part(&name) {
                Some((at, format)) => (at, Some(format)),
                None if name.ends_with("/content.xml") => (OPEN.parts.len(), None),
                None => return None,
            };
            Some((at, format, name.into_owned()))
        })
        .collect();
    parts.sort_by_cached_key(|(at, _, name)| (*at, super::natural(name)));
    let whole = out.whole();
    let mut room = if whole { WHOLE_XML } else { MAX_XML };
    // The styles first, to know which of them hide their text.
    // Read for `TIME` at most, the sink's time not counted (`Text::late`).
    out.until = Some(super::now() + super::reading_time(TIME));
    let mut styles = Styles::default();
    for (name, format) in [("word/styles.xml", &WORD), ("styles.xml", &OPEN)] {
        // What a broken part defined is forgotten, as if it had not been read.
        let before = (styles.by.clone(), styles.paragraph.clone(), styles.all);
        let mut none = super::Text::new();
        none.until = out.until;
        if let Some(read) = stream(&mut zip, name, room, |xml| read(xml, format, &mut none, &mut styles)) {
            room -= read;
        } else {
            (styles.by, styles.paragraph, styles.all) = before;
        }
    }
    for (_, format, name) in parts.iter().take(MAX_PARTS) {
        if out.len() >= MAX_TEXT || room == 0 {
            break;
        }
        // Read straight onto `out` when it goes to a sink: a part cut off by a fault in the zip
        // gives what it gave until then. Else held until the part is whole.
        let direct = whole && name != "styles.xml";
        let mut text = super::Text::new();
        (text.waited, text.until) = (out.waited, out.until);
        let onto = if direct { &mut *out } else { &mut text };
        let Some(read) = stream(&mut zip, name, room, |xml| match format {
            Some(format) => read(xml, format, onto, &mut styles),
            None => {
                let (lines, skip) = super::slides::OPENDOCUMENT;
                super::xml_text_onto(xml, lines, skip, onto);
            }
        }) else {
            continue;
        };
        room -= read;
        out.late |= text.late;
        let mut text = text.end();
        // The styles of an OpenDocument file hold a header and a footer for every kind of page,
        // used or not, and a watermark is in all ten of them: each line of them once.
        if name == "styles.xml" {
            let mut seen = HashSet::new();
            text = text
                .lines()
                .filter(|line| seen.insert(*line))
                .collect::<Vec<_>>()
                .join("\n");
        }
        keep(out, &text);
        keep(out, "\n");
    }
    Some(())
}

/// Whether the parts of the Word or OpenDocument file at `path` that `read_into` reads unpack
/// to more than `MAX_XML`, as its zip's directory says: its text kept for search by words may
/// stop there, well before `MAX_TEXT`, while `super::whole_lines` reads on to its end (#746).
/// Nothing is unpacked; a size the directory lies about only makes the file read whole, and
/// that reading has bounds of its own (`WHOLE_XML`, `TIME`).
pub(crate) fn past_xml(path: &Path) -> bool {
    let Some(zip) = super::open_zip(path, u64::MAX) else { return false };
    let mut xml = 0u64;
    for i in 0..zip.len() {
        // From the directory alone: nothing of the entry is read.
        let Ok(file) = zip.by_index_data(i) else { continue };
        let Ok(name) = file.name() else { continue };
        let name: &str = &name;
        if part(name).is_some() || name.ends_with("/content.xml") || name == "word/styles.xml" {
            xml = xml.saturating_add(file.size());
        }
    }
    xml > MAX_XML
}

/// One part of the zip, no more than `room` bytes of it, handed to `parse` as it is unpacked,
/// as far as it is UTF-8; a part cut off there is read as far as it goes. How many bytes it
/// unpacked to, or `None` when it is not there or a fault in the zip broke it off, and what
/// `parse` made of it is to be dropped.
fn stream(zip: &mut Zip, name: &str, room: u64, parse: impl FnOnce(&mut dyn std::io::BufRead)) -> Option<u64> {
    let mut xml = super::Utf8::new(zip.by_name(name).ok()?.take(room));
    parse(&mut xml);
    let xml = xml.finish();
    (!xml.failed).then_some(xml.read)
}

/// One part of the zip, unpacked, no more than `room` bytes of it.
fn unpack(zip: &mut Zip, name: &str, room: u64) -> Option<Vec<u8>> {
    let mut bytes = vec![];
    zip.by_name(name)
        .ok()?
        .take(room)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Where a part of the zip comes in the order of reading, and its format. `None` for a part
/// that holds no text.
fn part(name: &str) -> Option<(usize, &'static Format)> {
    let kind = name
        .strip_suffix(".xml")?
        .trim_end_matches(|c: char| c.is_ascii_digit());
    [&WORD, &OPEN]
        .into_iter()
        .find_map(|format| Some((format.parts.iter().position(|part| *part == kind)?, format)))
}

/// Whether the element is one of `names`.
fn among(names: &[&str], name: QName) -> bool {
    names
        .iter()
        .any(|n| *n == name.as_ref() || *n == name.local_name().as_ref())
}

/// Adds `text` to `out`, as much of it as `MAX_TEXT` leaves room for.
fn keep(out: &mut super::Text, text: &str) {
    super::keep_within(out, text, MAX_TEXT);
}

/// The styles of a document, by name: the one each is based on, and whether it hides its text
/// (`w:vanish`, `text:display="none"`) or shows it, when it says.
#[derive(Default)]
struct Styles {
    by: HashMap<String, (Option<String>, Option<bool>)>,
    /// Word's paragraph style for paragraphs that name none, and its defaults for all text.
    paragraph: Option<String>,
    all: Option<bool>,
}

impl Styles {
    /// Whether the style hides its text, as it or the nearest style it is based on says.
    fn hidden<'a>(&'a self, mut name: &'a str) -> Option<bool> {
        for _ in 0..32 {
            // No style is named at this length; looking one up would cost the file's choice.
            if name.len() > 256 {
                return None;
            }
            let (based, hides) = self.by.get(name)?;
            if hides.is_some() {
                return *hides;
            }
            name = based.as_deref()?;
        }
        None
    }
}

/// A run of a Word document being read: whether it says itself it is hidden, and its style.
struct Run {
    direct: Option<bool>,
    style: Option<String>,
}

/// Adds the text of one part to `out`, read as it comes: as far as it is UTF-8. What is left of a broken part is
/// still read. The styles it defines go into `styles`.
fn read(xml: impl std::io::BufRead, format: &Format, out: &mut super::Text, styles: &mut Styles) {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(super::Bounded::new(xml));
    let mut buf = vec![];
    // An end without a start, or an "&" on its own, is no reason to stop reading.
    let config = reader.config_mut();
    (
        config.check_end_names,
        config.allow_unmatched_ends,
        config.allow_dangling_amp,
    ) = (false, true, true);
    // How deep the reader is in what is left out, in elements of text and in cells of tables.
    // Counted, not called: a document nested a million deep costs no more than a flat one.
    let (mut skipping, mut inside, mut cells) = (0usize, 0usize, 0usize);
    // How many ends of lines are to be left out: a drop cap is a paragraph of its own, of the
    // first letters of the paragraph after it, so it ends no line and the next starts none.
    let mut joins = 0usize;
    // Inside the list of a drop-down field: which entry is chosen, and how many were seen.
    let mut list: Option<(usize, usize)> = None;
    // Hidden text, which the page does not show, is no text: a Word run marked `w:vanish`, or
    // of a style that is (its own, its paragraph's, the defaults'), and in OpenDocument what a
    // style or a section says is not displayed. `props` counts the properties of a paragraph
    // mark and those a run had before a tracked change: a `w:vanish` there hides no text.
    let (mut runs, mut paragraphs, mut props) = (Vec::<Run>::new(), Vec::<Option<String>>::new(), 0usize);
    let (mut deeper_runs, mut deeper_paragraphs) = (0usize, 0usize);
    // The style being defined, and whether the reader is in Word's defaults.
    let (mut style, mut defaults) = (None::<String>, false);
    // A style's name, unless it is longer than any style is named (`Styles::hidden` finds none).
    let style_name = |e: &quick_xml::events::BytesStart, key: &str| super::attr(e, key).filter(|v| v.len() <= STYLE_NAME);
    let off = |e: &quick_xml::events::BytesStart| {
        matches!(super::attr(e, "val").as_deref(), Some("0" | "false" | "off"))
    };
    // Work done, and when the clock is next looked at: every 64 Ki events or runs asked.
    let (mut work, mut check) = (0usize, 0usize);
    while out.len() < MAX_TEXT {
        work += 1;
        if work >= check {
            check = work + (1 << 16);
            // The time the text's sink took is not reading: the model working on the passages
            // of a document kept whole would cut it off at `TIME`.
            if out.late() {
                break;
            }
        }
        buf.clear();
        reader.get_mut().next_event();
        let event = match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) | Err(_) => break,
            Ok(event) => event,
        };
        let (element, name, opens, closes) = match &event {
            Event::Start(e) => (Some(e), e.name(), true, false),
            Event::Empty(e) => (Some(e), e.name(), true, true),
            Event::End(e) => (None, e.name(), false, true),
            _ if skipping > 0 || inside == 0 => continue,
            _ if !runs.is_empty() && {
                work += runs.len();
                let paragraph = paragraphs.last().and_then(|p| p.as_deref()).or(styles.paragraph.as_deref());
                let by_paragraph = paragraph.and_then(|p| styles.hidden(p));
                runs.iter().any(|r| {
                    r.direct
                        .or_else(|| r.style.as_deref().and_then(|s| styles.hidden(s)))
                        .or(by_paragraph)
                        .or(styles.all)
                        .unwrap_or(false)
                })
            } => continue,
            Event::Text(t) => {
                keep(out, t);
                continue;
            }
            Event::CData(t) => {
                keep(out, t);
                continue;
            }
            // &amp; and &#233; arrive on their own. An entity the document made up is dropped:
            // none is ever looked up or unfolded, so none can grow without end.
            Event::GeneralRef(r) => {
                match r.resolve_char_ref() {
                    Ok(Some(c)) => keep(out, c.encode_utf8(&mut [0; 4])),
                    _ => keep(out, quick_xml::escape::resolve_xml_entity(r).unwrap_or("")),
                }
                continue;
            }
            _ => continue,
        };
        if let Some(e) = element {
            match name.local_name().as_ref() {
                "style" => {
                    style = style_name(e, "styleId").or_else(|| style_name(e, "name"));
                    if let Some(id) = &style {
                        let default = matches!(super::attr(e, "default").as_deref(), Some("1" | "true"));
                        if default && super::attr(e, "type").as_deref() == Some("paragraph") {
                            styles.paragraph = Some(id.clone());
                        }
                        if styles.by.len() < STYLES {
                            styles.by.insert(id.clone(), (style_name(e, "parent-style-name"), None));
                        }
                    }
                    if closes {
                        style = None;
                    }
                }
                "basedOn" => {
                    if let Some(entry) = style.as_ref().and_then(|s| styles.by.get_mut(s)) {
                        entry.0 = style_name(e, "val");
                    }
                }
                "docDefaults" => defaults = !closes,
                "vanish" | "specVanish" => {
                    if let Some(entry) = style.as_ref().and_then(|s| styles.by.get_mut(s)) {
                        entry.1 = Some(!off(e));
                    } else if defaults {
                        styles.all = Some(!off(e));
                    } else if let (Some(run), 0) = (runs.last_mut(), props) {
                        run.direct = Some(!off(e));
                    }
                }
                "rStyle" if props == 0 => {
                    if let Some(run) = runs.last_mut() {
                        run.style = style_name(e, "val");
                    }
                }
                "pStyle" => {
                    if let Some(p) = paragraphs.last_mut() {
                        *p = style_name(e, "val");
                    }
                }
                "text-properties" => {
                    let shown = match super::attr(e, "display").as_deref() {
                        Some("none") => Some(false),
                        Some("true") => Some(true),
                        _ => None,
                    };
                    if let (Some(shown), Some(entry)) = (shown, style.as_ref().and_then(|s| styles.by.get_mut(s))) {
                        entry.1 = Some(!shown);
                    }
                }
                _ => {}
            }
        }
        let undisplayed = element.filter(|_| std::ptr::eq(format, &OPEN)).is_some_and(|e| {
            super::attr(e, "display").as_deref() == Some("none")
                || super::attr(e, "style-name").is_some_and(|s| styles.hidden(&s) == Some(true))
        });
        if skipping > 0 || among(format.skip, name) || undisplayed {
            match (opens, closes) {
                (true, false) => skipping += 1,
                (false, true) => skipping = skipping.saturating_sub(1),
                _ => {}
            }
            continue;
        }
        let (text, cell) = (
            among(format.text, name) as usize,
            among(&[format.cell], name) as usize,
        );
        if among(format.lines, name) {
            if joins > 0 {
                joins -= 1;
            } else {
                // Inside a cell a line ends as a word does: the row is the line.
                keep(out, if cells > 0 { " " } else { "\n" });
            }
        }
        if let Some(element) = element {
            if let Some((_, sign)) = format
                .signs
                .iter()
                .find(|(element, _)| among(&[element], name))
            {
                keep(out, sign);
            }
            match name.local_name().as_ref() {
                "r" if !closes && runs.len() < NESTED => runs.push(Run { direct: None, style: None }),
                "r" if !closes => deeper_runs += 1,
                "p" if !closes && paragraphs.len() < NESTED => paragraphs.push(None),
                "p" if !closes => deeper_paragraphs += 1,
                "pPr" | "rPrChange" if !closes => props += 1,
                "framePr" if super::attr(element, "dropCap").is_some() => joins = 2,
                // A watermark, and WordArt, is a shape whose words are an attribute.
                "textpath" => {
                    if let Some(words) = super::attr(element, "string") {
                        keep(out, &format!("\n{words}\n"));
                    }
                }
                // A drop-down field of the older kind: its entries are attributes, and the
                // page shows the chosen one.
                "ddList" if !closes => list = Some((0, 0)),
                "result" if list.is_some() => {
                    list = super::attr(element, "val")
                        .and_then(|v| v.parse().ok())
                        .map(|chosen| (chosen, 0))
                }
                "listEntry" => {
                    if let Some((chosen, seen)) = list.as_mut() {
                        if chosen == seen {
                            keep(
                                out,
                                &format!(" {} ", super::attr(element, "val").unwrap_or_default()),
                            );
                        }
                        *seen += 1;
                    }
                }
                _ => {}
            }
            if !closes {
                inside += text;
                cells += cell;
            }
        }
        if closes {
            if !opens {
                inside = inside.saturating_sub(text);
                cells = cells.saturating_sub(cell);
                match name.local_name().as_ref() {
                    "ddList" => list = None,
                    "style" => style = None,
                    "pPr" | "rPrChange" => props = props.saturating_sub(1),
                    "r" if deeper_runs > 0 => deeper_runs -= 1,
                    "r" => drop(runs.pop()),
                    "p" if deeper_paragraphs > 0 => deeper_paragraphs -= 1,
                    "p" => drop(paragraphs.pop()),
                    _ => {}
                }
            }
            if cell > 0 {
                keep(out, " ");
            }
            if among(&[format.row], name) {
                keep(out, "\n");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::tests::{folder, zip_file};
    use crate::extract::tidy;

    /// The main part of a Word file with this body.
    fn word(body: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
             xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\">\
             <w:body>{body}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/></w:sectPr></w:body></w:document>"
        )
    }

    /// The main part of an OpenDocument file with this body.
    fn open(body: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
             xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\">\
             <office:body><office:text>{body}</office:text></office:body></office:document-content>"
        )
    }

    /// A paragraph of a Word file.
    fn p(text: &str) -> String {
        format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Normal\"/></w:pPr><w:r><w:rPr></w:rPr><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>"
        )
    }

    /// What the reader makes of a file with these parts, as the store gets it.
    fn read_file(name: &str, parts: &[(&str, &str)]) -> Option<String> {
        let d = folder(name);
        let parts: Vec<(&str, &[u8])> = parts
            .iter()
            .map(|(name, xml)| (*name, xml.as_bytes()))
            .collect();
        zip_file(&d.join(name), &parts);
        let text = text(&d.join(name), u64::MAX).map(|t| tidy(&t));
        let _ = std::fs::remove_dir_all(d);
        text
    }

    #[test]
    fn word_gives_the_body_then_headers_footers_notes_and_comments() {
        let part =
            |root: &str, text: &str| format!("<w:{root} xmlns:w=\"w\">{}</w:{root}>", p(text));
        let text = read_file(
            "parts.docx",
            &[
                ("word/comments.xml", &part("comments", "A comment")),
                (
                    "word/commentsExtended.xml",
                    &part("commentsEx", "Not a part with text"),
                ),
                ("word/endnotes.xml", &part("endnotes", "An endnote")),
                ("word/footer1.xml", &part("ftr", "A footer")),
                ("word/footnotes.xml", &part("footnotes", "A footnote")),
                ("word/header10.xml", &part("hdr", "Header ten")),
                ("word/header2.xml", &part("hdr", "Header two")),
                ("word/styles.xml", &part("styles", "A style")),
                (
                    "word/glossary/document.xml",
                    &part("glossaryDocument", "A building block"),
                ),
                (
                    "docProps/core.xml",
                    "<cp:coreProperties><dc:title>A title</dc:title></cp:coreProperties>",
                ),
                ("word/document.xml", &word(&p("The body"))),
            ],
        );
        assert_eq!(
            text.as_deref(),
            Some("The body\nHeader two\nHeader ten\nA footer\nA footnote\nAn endnote\nA comment")
        );
        // The main part has a number in its name when the document was saved on the web.
        assert_eq!(
            read_file(
                "second.docm",
                &[("word/document2.xml", &word(&p("The body")))]
            )
            .as_deref(),
            Some("The body")
        );
    }

    #[test]
    fn word_keeps_a_word_whole_and_two_words_apart() {
        let body = [
            "<w:p><w:r><w:t xml:space=\"preserve\">A word with </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r>\
             <w:proofErr w:type=\"spellStart\"/><w:r><w:t>ness</w:t></w:r><w:bookmarkStart w:id=\"0\" w:name=\"here\"/>\
             <w:r><w:lastRenderedPageBreak/><w:t xml:space=\"preserve\"> inside.</w:t></w:r></w:p>",
            &p("Blåbærgrød på æblet, a café, שלום and 你好世界."),
            &p("Fuel &amp; fire &lt;&#233;&#x41;&gt; &made-up;<![CDATA[<kept>]]> R & D"),
            "<w:p><w:pPr><w:tabs><w:tab w:val=\"left\" w:pos=\"720\"/></w:tabs></w:pPr><w:r><w:t>Tab</w:t><w:tab/><w:t>separated, line</w:t>\
             <w:br/><w:t>broken, page</w:t><w:br w:type=\"page\"/><w:t>broken, non</w:t><w:noBreakHyphen/><w:t>breaking, hy</w:t>\
             <w:softHyphen/><w:t>phen.</w:t></w:r></w:p>",
            "<w:p><w:hyperlink r:id=\"rId2\"><w:r><w:t>Linked</w:t></w:r></w:hyperlink><w:r><w:t xml:space=\"preserve\"> words.</w:t></w:r></w:p>",
            // Two fields to fill in, side by side as LibreOffice writes them.
            "<w:p><w:sdt><w:sdtPr><w:alias w:val=\"Not text\"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>Postal code</w:t></w:r></w:sdtContent>\
             </w:sdt><w:r><w:rPr></w:rPr></w:r><w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>City</w:t></w:r></w:sdtContent></w:sdt></w:p>",
        ]
        .concat();
        let text = read_file("words.docx", &[("word/document.xml", &word(&body))]).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "A word with boldness inside.");
        assert_eq!(lines[1], "Blåbærgrød på æblet, a café, שלום and 你好世界.");
        assert_eq!(lines[2], "Fuel & fire <éA> <kept> R & D");
        assert_eq!(
            lines[3..],
            [
                "Tab separated, line",
                "broken, page",
                "broken, non-breaking, hyphen.",
                "Linked words.",
                "Postal code",
                "City"
            ]
        );
    }

    #[test]
    fn word_keeps_a_text_box_apart_from_the_paragraph_it_stands_in() {
        // As LibreOffice and Word write it: the box twice, and numbers that place it.
        let body = "<w:p><w:r><w:t>Before</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires=\"wps\"><w:drawing><wp:anchor>\
                    <wp:positionH relativeFrom=\"column\"><wp:posOffset>123456</wp:posOffset></wp:positionH>\
                    <wp:positionV><wp:align>center</wp:align></wp:positionV><wp:docPr id=\"1\" name=\"Frame1\"/>\
                    <a:graphic><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>In the box.</w:t></w:r></w:p></w:txbxContent>\
                    </wps:txbx></wps:wsp></a:graphicData></a:graphic>\
                    <wp14:sizeRelH relativeFrom=\"margin\"><wp14:pctWidth>40000</wp14:pctWidth></wp14:sizeRelH></wp:anchor></w:drawing></mc:Choice>\
                    <mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>In the box.</w:t></w:r></w:p></w:txbxContent>\
                    </v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r><w:r><w:t>after</w:t></w:r></w:p>";
        assert_eq!(
            read_file("box.docx", &[("word/document.xml", &word(body))]).as_deref(),
            Some("Before\nIn the box.\nafter")
        );
    }

    #[test]
    fn word_leaves_out_deleted_and_moved_text_and_field_codes() {
        let body = "<w:p><w:r><w:t>Kept</w:t></w:r><w:del w:id=\"0\" w:author=\"Someone\"><w:r><w:delText>Deleted</w:delText></w:r></w:del>\
                    <w:ins w:id=\"1\"><w:r><w:t xml:space=\"preserve\"> and added</w:t></w:r></w:ins></w:p>\
                    <w:p><w:moveFrom w:id=\"2\"><w:r><w:t>Moved</w:t></w:r></w:moveFrom>\
                    <w:r><w:rPr><w:moveFrom w:id=\"3\"/></w:rPr><w:t>Stayed</w:t></w:r></w:p>\
                    <w:p><w:moveTo w:id=\"4\"><w:r><w:t>Moved</w:t></w:r></w:moveTo></w:p>\
                    <w:p><w:r><w:t xml:space=\"preserve\">Page </w:t></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>\
                    <w:r><w:instrText xml:space=\"preserve\"> PAGE \\* MERGEFORMAT </w:instrText></w:r>\
                    <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>";
        assert_eq!(
            read_file("changes.docx", &[("word/document.xml", &word(body))]).as_deref(),
            Some("Kept and added\nStayed\nMoved\nPage 2")
        );
    }

    #[test]
    fn a_table_gives_a_line_for_each_row_and_a_word_for_each_cell() {
        let cell = |text: &[&str]| {
            format!(
                "<w:tc><w:tcPr><w:tcW w:w=\"3212\"/></w:tcPr>{}</w:tc>",
                text.iter().map(|t| p(t)).collect::<String>()
            )
        };
        let row = |cells: &[String]| format!("<w:tr><w:trPr></w:trPr>{}</w:tr>", cells.concat());
        let table = format!(
            "{}<w:tbl><w:tblGrid><w:gridCol w:w=\"3212\"/></w:tblGrid>{}{}</w:tbl>{}",
            p("Before"),
            row(&[cell(&["Item"]), cell(&["Cost"]), cell(&["Note"])]),
            row(&[
                cell(&["Fuel"]),
                cell(&["1200"]),
                cell(&["Largest", "Two paragraphs"])
            ]),
            p("After")
        );
        let lines = "Before\nItem Cost Note\nFuel 1200 Largest Two paragraphs\nAfter";
        assert_eq!(
            read_file("table.docx", &[("word/document.xml", &word(&table))]).as_deref(),
            Some(lines)
        );

        let paragraphs = |text: &[&str]| {
            text.iter()
                .map(|t| format!("<text:p>{t}</text:p>"))
                .collect::<String>()
        };
        let cell = |text: &[&str]| {
            format!(
                "<table:table-cell office:value-type=\"string\">{}</table:table-cell>",
                paragraphs(text)
            )
        };
        let row =
            |cells: &[String]| format!("<table:table-row>{}</table:table-row>", cells.concat());
        let table = format!(
            "<text:p>Before</text:p><table:table table:name=\"Costs\"><table:table-column table:number-columns-repeated=\"3\"/>\
             {}{}</table:table><text:p>After</text:p>",
            row(&[cell(&["Item"]), cell(&["Cost"]), cell(&["Note"])]),
            row(&[
                cell(&["Fuel"]),
                cell(&["1200"]),
                cell(&["Largest", "Two paragraphs"])
            ]),
        );
        assert_eq!(
            read_file("table.odt", &[("content.xml", &open(&table))]).as_deref(),
            Some(lines)
        );
    }

    #[test]
    fn opendocument_gives_the_body_then_headers_and_footers() {
        let body = "<text:sequence-decls><text:sequence-decl text:name=\"Table\"/></text:sequence-decls>\
                    <text:table-of-content><text:table-of-content-source>\
                    <text:index-title-template>Not text</text:index-title-template></text:table-of-content-source>\
                    <text:index-body><text:p>Rocket debrief<text:tab/>1</text:p></text:index-body></text:table-of-content>\
                    <text:h text:outline-level=\"1\">Rocket debrief</text:h>\
                    <text:p>A word with <text:span text:style-name=\"T1\">bold</text:span>ness<text:bookmark text:name=\"here\"/>\
                    <text:soft-page-break/> inside.</text:p>\
                    <text:p>Blåbærgrød på æblet, a café, שלום and 你好世界.</text:p>\
                    <text:p>Tab<text:tab/>separated, line<text:line-break/>broken, three<text:s text:c=\"3\"/>spaces, one<text:s/>space.</text:p>\
                    <text:p>A <text:a xlink:href=\"https://example.com/\">linked</text:a> word, written \
                    <text:date text:date-value=\"2026-09-29\">29 September</text:date>.</text:p>\
                    <text:list><text:list-item><text:p>First of a list</text:p></text:list-item>\
                    <text:list-item><text:p>Second of a list</text:p></text:list-item></text:list>";
        let styles = "<office:document-styles><office:styles><text:notes-configuration>\
                      <text:note-continuation-notice-forward>Not text</text:note-continuation-notice-forward>\
                      </text:notes-configuration></office:styles><office:master-styles><style:master-page style:name=\"Standard\">\
                      <style:header><text:p>A header</text:p></style:header>\
                      <style:footer><text:p>Page <text:page-number text:select-page=\"current\">2</text:page-number></text:p></style:footer>\
                      </style:master-page></office:master-styles></office:document-styles>";
        let text = read_file(
            "parts.ott",
            &[
                (
                    "mimetype",
                    "application/vnd.oasis.opendocument.text-template",
                ),
                ("styles.xml", styles),
                (
                    "meta.xml",
                    "<office:document-meta><office:meta><dc:title>A title</dc:title></office:meta></office:document-meta>",
                ),
                (
                    "Object 1/content.xml",
                    &open("<text:p>A document inside the document</text:p>"),
                ),
                ("content.xml", &open(body)),
            ],
        );
        let lines = [
            "Rocket debrief 1",
            "Rocket debrief",
            "A word with boldness inside.",
            "Blåbærgrød på æblet, a café, שלום and 你好世界.",
            "Tab separated, line",
            "broken, three spaces, one space.",
            "A linked word, written 29 September.",
            "First of a list",
            "Second of a list",
            "A header",
            "Page 2",
            "A document inside the document",
        ];
        assert_eq!(text.unwrap().lines().collect::<Vec<_>>(), lines);
    }

    #[test]
    fn a_formula_set_into_an_opendocument_text_is_read() {
        let formula = r#"<math><semantics><mrow><mi>speed</mi><mo>=</mo><mfrac><mi>distance</mi><mi>time</mi></mfrac></mrow></semantics></math>"#;
        let text = read_file(
            "formula.odt",
            &[
                ("content.xml", &open("<text:p>Before</text:p>")),
                ("Object 1/content.xml", formula),
            ],
        );
        assert_eq!(text.as_deref(), Some("Before\nspeed\n=\ndistance\ntime"));
    }

    #[test]
    fn word_leaves_out_hidden_runs_and_keeps_a_hidden_paragraph_mark_s_text() {
        let body = "<w:p><w:r><w:t xml:space=\"preserve\">Seen </w:t></w:r><w:r><w:rPr><w:b/><w:vanish/></w:rPr>\
                    <w:t>Secret instructions</w:t></w:r><w:r><w:t xml:space=\"preserve\"> and seen.</w:t></w:r></w:p>\
                    <w:p><w:r><w:rPr><w:specVanish/></w:rPr><w:t>Also hidden</w:t></w:r>\
                    <w:r><w:rPr><w:vanish w:val=\"0\"/></w:rPr><w:t>Not hidden</w:t></w:r></w:p>\
                    <w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr><w:r><w:rPr><w:rPrChange w:id=\"1\"><w:rPr><w:vanish/></w:rPr>\
                    </w:rPrChange></w:rPr><w:t>Mark hidden, text shown</w:t></w:r></w:p>";
        assert_eq!(
            read_file("hidden.docx", &[("word/document.xml", &word(body))]).as_deref(),
            Some("Seen and seen.\nNot hidden\nMark hidden, text shown")
        );
    }

    #[test]
    fn word_leaves_out_what_its_styles_hide() {
        let styles = "<w:styles xmlns:w=\"w\"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val=\"22\"/></w:rPr></w:rPrDefault></w:docDefaults>\
                      <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>\
                      <w:style w:type=\"character\" w:styleId=\"Secret\"><w:rPr><w:vanish/></w:rPr></w:style>\
                      <w:style w:type=\"character\" w:styleId=\"SecretChild\"><w:basedOn w:val=\"Secret\"/><w:rPr><w:b/></w:rPr></w:style>\
                      <w:style w:type=\"character\" w:styleId=\"ShownChild\"><w:basedOn w:val=\"Secret\"/><w:rPr><w:vanish w:val=\"false\"/></w:rPr></w:style>\
                      <w:style w:type=\"paragraph\" w:styleId=\"HiddenPara\"><w:basedOn w:val=\"Normal\"/><w:rPr><w:specVanish/></w:rPr></w:style></w:styles>";
        let body = "<w:p><w:r><w:t xml:space=\"preserve\">Seen </w:t></w:r><w:r><w:rPr><w:rStyle w:val=\"Secret\"/></w:rPr><w:t>Bystyle</w:t></w:r>\
                    <w:r><w:rPr><w:rStyle w:val=\"SecretChild\"/></w:rPr><w:t>Bybase</w:t></w:r>\
                    <w:r><w:rPr><w:rStyle w:val=\"ShownChild\"/></w:rPr><w:t xml:space=\"preserve\">shown </w:t></w:r>\
                    <w:r><w:rPr><w:rStyle w:val=\"Secret\"/><w:vanish w:val=\"0\"/></w:rPr><w:t>too.</w:t></w:r></w:p>\
                    <w:p><w:pPr><w:pStyle w:val=\"HiddenPara\"/></w:pPr><w:r><w:t>Byparagraph</w:t></w:r></w:p>\
                    <w:p><w:r><w:t>End.</w:t></w:r></w:p>";
        assert_eq!(
            read_file("styled.docx", &[("word/styles.xml", styles), ("word/document.xml", &word(body))]).as_deref(),
            Some("Seen shown too.\nEnd.")
        );
        // Defaults that hide everything hide what says nothing else.
        let all = "<w:styles xmlns:w=\"w\"><w:docDefaults><w:rPrDefault><w:rPr><w:vanish/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>";
        let body = "<w:p><w:r><w:t>Hidden by default</w:t></w:r><w:r><w:rPr><w:vanish w:val=\"off\"/></w:rPr><w:t>Shown</w:t></w:r></w:p>";
        assert_eq!(
            read_file("defaults.docx", &[("word/styles.xml", all), ("word/document.xml", &word(body))]).as_deref(),
            Some("Shown")
        );
    }

    #[test]
    fn opendocument_follows_the_styles_its_automatic_styles_are_based_on() {
        let styles = "<office:document-styles xmlns:office=\"o\" xmlns:style=\"s\" xmlns:text=\"t\"><office:styles>\
                      <style:style style:name=\"Secret\" style:family=\"text\"><style:text-properties text:display=\"none\"/></style:style>\
                      <style:style style:name=\"SecretPara\" style:family=\"paragraph\"><style:text-properties text:display=\"none\"/></style:style>\
                      </office:styles></office:document-styles>";
        let content = "<office:document-content xmlns:office=\"o\" xmlns:text=\"t\" xmlns:style=\"s\">\
             <office:automatic-styles><style:style style:name=\"T1\" style:family=\"text\" style:parent-style-name=\"Secret\">\
             <style:text-properties fo:font-weight=\"bold\"/></style:style>\
             <style:style style:name=\"T2\" style:family=\"text\" style:parent-style-name=\"Secret\"><style:text-properties text:display=\"true\"/></style:style>\
             </office:automatic-styles><office:body><office:text>\
             <text:p>Seen <text:span text:style-name=\"T1\">Byparent</text:span><text:span text:style-name=\"Secret\">Bycommon</text:span>\
             <text:span text:style-name=\"T2\">shown</text:span>.</text:p>\
             <text:p text:style-name=\"SecretPara\">Byparagraph</text:p><text:p>End.</text:p></office:text></office:body></office:document-content>";
        assert_eq!(
            read_file("styled.odt", &[("styles.xml", styles), ("content.xml", content)]).as_deref(),
            Some("Seen shown.\nEnd.")
        );
    }

    #[test]
    fn opendocument_leaves_out_text_its_styles_or_sections_do_not_display() {
        let content = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <office:document-content xmlns:office=\"o\" xmlns:text=\"t\" xmlns:style=\"s\">\
             <office:automatic-styles><style:style style:name=\"T1\" style:family=\"text\">\
             <style:text-properties text:display=\"none\"/></style:style>\
             <style:style style:name=\"T2\" style:family=\"text\"><style:text-properties fo:font-weight=\"bold\"/></style:style>\
             </office:automatic-styles><office:body><office:text>\
             <text:p>Seen <text:span text:style-name=\"T1\">Secret instructions</text:span>and <text:span text:style-name=\"T2\">bold</text:span>.</text:p>\
             <text:section text:name=\"S\" text:display=\"none\"><text:p>Hidden section</text:p></text:section>\
             <text:p>End.</text:p></office:text></office:body></office:document-content>";
        assert_eq!(
            read_file("hidden.odt", &[("content.xml", content)]).as_deref(),
            Some("Seen and bold.\nEnd.")
        );
    }

    #[test]
    fn opendocument_keeps_notes_comments_and_frames_apart_and_leaves_out_deleted_text() {
        let body = "<text:tracked-changes><text:changed-region text:id=\"ct1\"><text:deletion><office:change-info>\
                    <dc:creator>Who deleted</dc:creator><dc:date>2026-09-01T10:00:00</dc:date></office:change-info>\
                    <text:p>Deleted</text:p></text:deletion></text:changed-region></text:tracked-changes>\
                    <text:p>Kept<text:change text:change-id=\"ct1\"/> after it.</text:p>\
                    <text:p>Noted<text:note text:id=\"ftn1\" text:note-class=\"footnote\"><text:note-citation>1</text:note-citation>\
                    <text:note-body><text:p>A footnote.</text:p></text:note-body></text:note> and on.</text:p>\
                    <text:p>Remarked<office:annotation><dc:creator>Who remarked</dc:creator><dc:date>2026-09-02T11:00:00</dc:date>\
                    <meta:creator-initials>WR</meta:creator-initials><text:p>A comment.</text:p></office:annotation> and on.</text:p>\
                    <text:p>Before<draw:frame draw:name=\"Frame1\" text:anchor-type=\"as-char\"><draw:text-box>\
                    <text:p>In the box.</text:p></draw:text-box></draw:frame>after.</text:p>\
                    <text:p>Shown<draw:frame draw:name=\"Image1\"><draw:image>\
                    <office:binary-data>iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB</office:binary-data></draw:image>\
                    <svg:title>A rocket</svg:title><svg:desc>On the pad</svg:desc></draw:frame>here.</text:p>";
        let text = read_file("apart.odt", &[("content.xml", &open(body))]).unwrap();
        let lines = [
            "Kept after it.",
            "Noted",
            "A footnote.",
            "and on.",
            "Remarked",
            "A comment.",
            "and on.",
            "Before",
            "In the box.",
            "after.",
            "Shown",
            "A rocket",
            "On the pad",
            "here.",
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), lines);
    }

    #[test]
    fn a_file_that_is_no_document_gives_none() {
        let d = folder("none");
        let read = |name: &str, bytes: &[u8]| {
            std::fs::write(d.join(name), bytes).unwrap();
            text(&d.join(name), u64::MAX)
        };
        assert_eq!(read("empty.docx", b""), None);
        assert_eq!(
            read("text.odt", b"Plain text with the name of a document."),
            None
        );
        assert_eq!(read("start.docx", b"PK\x03\x04 and no more of a zip"), None);
        // An older Word file, and one with a password, is no zip at all.
        assert_eq!(
            read(
                "older.docx",
                b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1\0\0\0\0\0\0\0\0"
            ),
            None
        );
        assert_eq!(text(&d.join("missing.docx"), u64::MAX), None);
        assert_eq!(text(&d, u64::MAX), None, "a folder");

        zip_file(
            &d.join("other.docx"),
            &[
                ("xl/workbook.xml", b"<workbook><t>Not this</t></workbook>"),
                ("word/media/document.png", b"<w:t>Nor this</w:t>"),
            ],
        );
        assert_eq!(
            text(&d.join("other.docx"), u64::MAX),
            None,
            "a zip without the parts of a document"
        );
        zip_file(
            &d.join("tags.docx"),
            &[(
                "word/document.xml",
                word("<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr></w:p>").as_bytes(),
            )],
        );
        assert_eq!(
            text(&d.join("tags.docx"), u64::MAX),
            None,
            "a document without text"
        );

        zip_file(
            &d.join("large.docx"),
            &[("word/document.xml", word(&p("The body")).as_bytes())],
        );
        let size = std::fs::metadata(d.join("large.docx")).unwrap().len();
        assert_eq!(
            text(&d.join("large.docx"), size - 1),
            None,
            "larger than allowed"
        );
        assert!(text(&d.join("large.docx"), size).is_some());
        let _ = std::fs::remove_dir_all(d);
    }

    /// Bytes that look like chance and are the same every time.
    fn noise(length: usize, mut seed: u32) -> Vec<u8> {
        let next = |seed: &mut u32| {
            *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (*seed >> 24) as u8
        };
        (0..length).map(|_| next(&mut seed)).collect()
    }

    #[test]
    fn a_broken_file_gives_none_or_what_is_left_and_never_a_panic() {
        let d = folder("broken");
        let path = d.join("broken.docx");
        for seed in 0..50 {
            std::fs::write(&path, noise(3000, seed)).unwrap();
            assert_eq!(text(&path, u64::MAX), None, "chance, seed {seed}");
            // Chance behind the first bytes of a zip, and as the parts of one.
            std::fs::write(
                &path,
                [&b"PK\x03\x04\x14\0\0\0\x08\0"[..], &noise(3000, seed)].concat(),
            )
            .unwrap();
            assert_eq!(text(&path, u64::MAX), None, "chance in a zip, seed {seed}");
            let parts = [
                noise(3000, seed),
                noise(3000, seed + 100),
                noise(3000, seed + 200),
            ];
            zip_file(
                &path,
                &[
                    ("word/document.xml", &parts[0]),
                    ("content.xml", &parts[1]),
                    ("styles.xml", &parts[2]),
                ],
            );
            let _ = text(&path, u64::MAX);
        }

        // A file cut off anywhere, and one with a byte changed anywhere.
        let body = word(
            &[
                p("The first paragraph."),
                p("The second, of a café &amp; 你好."),
            ]
            .concat(),
        );
        zip_file(
            &path,
            &[
                ("word/document.xml", body.as_bytes()),
                ("word/footnotes.xml", body.as_bytes()),
            ],
        );
        let whole = std::fs::read(&path).unwrap();
        assert!(text(&path, u64::MAX).is_some());
        for cut in (0..whole.len()).step_by(3) {
            std::fs::write(&path, &whole[..cut]).unwrap();
            let _ = text(&path, u64::MAX);
        }
        for at in (0..whole.len()).step_by(3) {
            let mut changed = whole.clone();
            changed[at] = !changed[at];
            std::fs::write(&path, changed).unwrap();
            let _ = text(&path, u64::MAX);
        }
        let _ = std::fs::remove_dir_all(d);

        // The same for the parts themselves, at every byte.
        let content = open(
            "<text:p>The first<text:s/>paragraph.</text:p><table:table><table:table-row><table:table-cell>\
             <text:p>A caf&#233;</text:p></table:table-cell></table:table-row></table:table>",
        );
        for (xml, format) in [(body.as_bytes(), &WORD), (content.as_bytes(), &OPEN)] {
            for at in 0..xml.len() {
                read(&xml[..at], format, &mut crate::extract::Text::new(), &mut Styles::default());
                for with in [b'<', b'>', b'&', b'/', b'"', 0, 0xFF] {
                    let mut changed = xml.to_vec();
                    changed[at] = with;
                    read(crate::extract::utf8(&changed).as_bytes(), format, &mut crate::extract::Text::new(), &mut Styles::default());
                }
            }
        }
        let mut left = crate::extract::Text::new();
        read(
            &body.as_bytes()[..body.find("paragraph").unwrap()],
            &WORD,
            &mut left,
            &mut Styles::default(),
        );
        assert_eq!(
            tidy(&left),
            "The first",
            "what is left of a part that is cut off"
        );

        // An end without a start counts nothing below zero, and the text after it is read.
        let mut out = crate::extract::Text::new();
        read(
            &b"</w:tc></w:t></w:moveFrom></w:p><w:p><w:t>Still read</w:t>"[..],
            &WORD,
            &mut out,
            &mut Styles::default(),
        );
        assert_eq!(tidy(&out), "Still read");
    }

    /// Runs opened and never closed make each piece of text cost more than the last: the file
    /// is read for `TIME` at most, not for hours.
    #[test]
    fn a_document_of_runs_never_closed_is_read_within_its_time() {
        let n = 200_000;
        let xml = format!("<w:p>{}<w:t>{}</w:t></w:p>", "<w:r>".repeat(n), "x<b/>".repeat(n));
        let mut out = crate::extract::Text::new();
        out.until = Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        let began = std::time::Instant::now();
        read(xml.as_bytes(), &WORD, &mut out, &mut Styles::default());
        assert!(began.elapsed() < crate::test_limit(std::time::Duration::from_secs(10)), "{:?}", began.elapsed());
    }

    /// A document kept whole goes to a model a batch of passages at a time as it is read: the
    /// time the model takes is not reading, so a slow one gets the whole document, not what
    /// was read within `TIME`.
    #[test]
    fn the_time_a_sink_takes_is_not_reading_time() {
        let n = 50_000;
        let xml: String = (0..n).map(|i| format!("<w:p><w:r><w:t>Report {i} of the mission control room</w:t></w:r></w:p>")).collect();
        // The reader's clock stands still but for the sink, which takes an hour the first time:
        // a minute's reading time is long gone by the clock, and none of it was reading.
        let start = std::time::Instant::now();
        super::super::CLOCK.set(Some(start));
        let (mut lines, mut first) = (0, true);
        let mut sink = |chunk: &str| {
            if std::mem::take(&mut first) {
                super::super::CLOCK.set(Some(start + std::time::Duration::from_secs(3600)));
            }
            lines += chunk.lines().filter(|l| l.starts_with("Report")).count();
        };
        let mut out = crate::extract::Text::to(&mut sink);
        out.until = Some(start + std::time::Duration::from_secs(60));
        read(xml.as_bytes(), &WORD, &mut out, &mut Styles::default());
        assert_eq!((out.late, out.waited), (false, std::time::Duration::from_secs(3600)), "the sink's hour was waited, not read");
        out.end();
        assert_eq!(lines, n);
    }

    #[test]
    fn a_document_nested_deep_or_full_of_entities_is_read_within_the_limits() {
        let deep = 200_000;
        let nested = format!(
            "{}<w:t>At the bottom</w:t>{}",
            "<w:tbl><w:tr><w:tc><w:p>".repeat(deep),
            "</w:p></w:tc></w:tr></w:tbl>".repeat(deep)
        );
        let mut out = crate::extract::Text::new();
        read(nested.as_bytes(), &WORD, &mut out, &mut Styles::default());
        assert_eq!(tidy(&out), "At the bottom");

        let laughs = "<!DOCTYPE l [<!ENTITY a \"ha\"><!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;\">]><w:p><w:r><w:t>Said &b;&b;&b; once</w:t></w:r></w:p>";
        let mut out = crate::extract::Text::new();
        read(laughs.as_bytes(), &WORD, &mut out, &mut Styles::default());
        assert_eq!(
            tidy(&out),
            "Said once",
            "entities of the document's own are never unfolded"
        );

        // More text than is kept: the body fills it, and the part after it is not read.
        let long = "é".repeat(MAX_TEXT / 2 - 100);
        let body = word(&[p("The start"), p(&long), p(&long), p(&long)].concat());
        let text = read_file(
            "long.docx",
            &[
                ("word/document.xml", &body),
                ("word/header1.xml", &p("A header")),
            ],
        )
        .unwrap();
        assert!(
            text.len() <= MAX_TEXT && text.len() > MAX_TEXT - 4,
            "{} bytes",
            text.len()
        );
        assert!(text.starts_with("The start\né") && text.ends_with('é'));
    }

    #[test]
    fn word_joins_a_drop_cap_to_the_paragraph_it_starts() {
        // As Word and OnlyOffice write it: the first letters in a paragraph of their own.
        let body = "<w:p><w:pPr><w:keepNext/><w:framePr w:dropCap=\"drop\" w:lines=\"3\" w:hSpace=\"113\" w:wrap=\"around\" w:hAnchor=\"text\" \
                    w:vAnchor=\"text\"/><w:spacing w:after=\"0\" w:line=\"720\" w:lineRule=\"exact\"/></w:pPr><w:r><w:rPr><w:sz w:val=\"72\"/></w:rPr>\
                    <w:t xml:space=\"preserve\">Y</w:t></w:r></w:p><w:p><w:r><w:t xml:space=\"preserve\">esterday the ascent was nominal.</w:t></w:r></w:p>\
                    <w:p><w:pPr><w:framePr w:w=\"2000\" w:hAnchor=\"page\"/></w:pPr><w:r><w:t>A frame that is no drop cap</w:t></w:r></w:p>";
        let text = read_file("dropcap.docx", &[("word/document.xml", &word(body))]);
        assert_eq!(
            text.as_deref(),
            Some("Yesterday the ascent was nominal.\nA frame that is no drop cap")
        );
    }

    #[test]
    fn word_keeps_the_words_of_a_watermark_and_the_chosen_entry_of_a_drop_down() {
        // A watermark, as LibreOffice and Word write it: a shape whose words are an attribute.
        let header = "<w:hdr xmlns:w=\"w\" xmlns:v=\"v\"><w:p><w:r><w:pict><v:shape id=\"PowerPlusWaterMarkObject\" type=\"_x0000_t136\">\
                      <v:path textpathok=\"t\"/><v:textpath on=\"t\" fitshape=\"t\" string=\"Strictly &amp; confidential\" \
                      style=\"font-family:&quot;Liberation Sans&quot;;font-size:1pt\" trim=\"t\"/></v:shape></w:pict></w:r></w:p></w:hdr>";
        // A drop-down field of the older kind, as a file that has been .doc keeps it.
        let body = "<w:p><w:r><w:t xml:space=\"preserve\">Choose </w:t></w:r><w:r><w:fldChar w:fldCharType=\"begin\"><w:ffData><w:name w:val=\"Gas\"/>\
                    <w:enabled/><w:ddList><w:result w:val=\"1\"/><w:listEntry w:val=\"Oxygen\"/><w:listEntry w:val=\"Nitrogen\"/>\
                    <w:listEntry w:val=\"Argon\"/></w:ddList></w:ffData></w:fldChar></w:r><w:r><w:instrText xml:space=\"preserve\"> FORMDROPDOWN </w:instrText>\
                    </w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r><w:r><w:t xml:space=\"preserve\"> now.</w:t></w:r></w:p>\
                    <w:p><w:r><w:fldChar w:fldCharType=\"begin\"><w:ffData><w:ddList><w:listEntry w:val=\"First\"/><w:listEntry w:val=\"Second\"/></w:ddList>\
                    </w:ffData></w:fldChar></w:r><w:r><w:t xml:space=\"preserve\"> is chosen when none is.</w:t></w:r></w:p>";
        let text = read_file(
            "fields.docx",
            &[
                ("word/document.xml", &word(body)),
                ("word/header1.xml", header),
            ],
        );
        assert_eq!(
            text.as_deref(),
            Some("Choose Nitrogen now.\nFirst is chosen when none is.\nStrictly & confidential")
        );
    }

    #[test]
    fn word_keeps_the_parts_of_a_formula_apart() {
        // As LibreOffice exports "velocity = {distance} over {elapsed}".
        let body = "<w:p><w:r><w:t xml:space=\"preserve\">Velocity is </w:t></w:r>\
                    <m:oMath xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"><m:r><m:t xml:space=\"preserve\">velocity</m:t></m:r>\
                    <m:r><m:t xml:space=\"preserve\">=</m:t></m:r><m:f><m:num><m:r><m:t xml:space=\"preserve\">distance</m:t></m:r></m:num>\
                    <m:den><m:r><m:t xml:space=\"preserve\">elapsed</m:t></m:r></m:den></m:f></m:oMath></w:p>";
        let text = read_file("formula.docx", &[("word/document.xml", &word(body))]).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            ["Velocity is", "velocity", "=", "distance", "elapsed"]
        );
    }

    #[test]
    fn opendocument_leaves_out_the_initials_of_a_comment_and_the_code_of_a_script() {
        // A comment as LibreOffice writes it for ODF 1.2 Extended, and a script set into the text.
        let body = "<text:p>Vibration<office:annotation loext:resolved=\"false\"><dc:creator>Bo Jensen</dc:creator><dc:date>2026-09-02T11:00:00</dc:date>\
                    <loext:sender-initials>BJ</loext:sender-initials><text:p>Recheck the accelerometer.</text:p></office:annotation> peaked at liftoff.</text:p>\
                    <text:p>Beforehand<text:script script:language=\"JavaScript\">var scriptsecret = 42;</text:script> and afterwards stand apart.</text:p>\
                    <text:p>A long com\u{AD}pound noun.</text:p>";
        let text = read_file("comment.odt", &[("content.xml", &open(body))]).unwrap();
        let lines = [
            "Vibration",
            "Recheck the accelerometer.",
            "peaked at liftoff.",
            "Beforehand and afterwards stand apart.",
            "A long compound noun.",
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), lines);
        // The soft hyphen as OnlyOffice writes it into a Word file: the word stays whole there too.
        assert_eq!(
            read_file(
                "soft.docx",
                &[(
                    "word/document.xml",
                    &word(&p("A long com\u{AD}pound noun."))
                )]
            )
            .as_deref(),
            Some("A long compound noun.")
        );
    }

    #[test]
    fn opendocument_reads_the_same_header_once_and_a_locked_file_not_at_all() {
        let page = |name: &str, header: &str| {
            format!(
                "<style:master-page style:name=\"{name}\"><style:header><text:p>{header}</text:p></style:header></style:master-page>"
            )
        };
        let styles = format!(
            "<office:document-styles><office:master-styles>{}{}{}{}</office:master-styles></office:document-styles>",
            page("Standard", "Strictly confidential"),
            page("First_20_Page", "Strictly confidential"),
            page("Envelope", "Strictly confidential"),
            page("Index", "The index")
        );
        let text = read_file(
            "watermark.odt",
            &[
                (
                    "content.xml",
                    &open("<text:p>Body under a watermark.</text:p>"),
                ),
                ("styles.xml", &styles),
            ],
        );
        assert_eq!(
            text.as_deref(),
            Some("Body under a watermark.\nStrictly confidential\nThe index")
        );

        // A file with a password keeps its parts under their names, as ciphertext, and says so
        // in its manifest. Its content.xml here is readable, so that only the manifest counts.
        let manifest = "<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\">\
                        <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\" manifest:size=\"3456\">\
                        <manifest:encryption-data manifest:checksum-type=\"SHA1/1K\" manifest:checksum=\"abc=\"><manifest:algorithm \
                        manifest:algorithm-name=\"http://www.w3.org/2001/04/xmlenc#aes256-cbc\" manifest:initialisation-vector=\"abc=\"/>\
                        </manifest:encryption-data></manifest:file-entry></manifest:manifest>";
        let content = open("<text:p>Would be ciphertext.</text:p>");
        assert_eq!(
            read_file(
                "locked.odt",
                &[
                    ("META-INF/manifest.xml", manifest),
                    ("content.xml", &content)
                ]
            ),
            None
        );
        let plain = manifest
            .replace("<manifest:encryption-data", "<manifest:other")
            .replace("</manifest:encryption-data>", "</manifest:other>");
        assert_eq!(
            read_file(
                "open.odt",
                &[("META-INF/manifest.xml", &plain), ("content.xml", &content)]
            )
            .as_deref(),
            Some("Would be ciphertext.")
        );
    }

    #[test]
    fn a_file_of_tags_alone_is_read_within_its_limits() {
        let d = folder("bounds");
        // What zip reads of a file is metered, whatever it looks for.
        std::fs::write(d.join("short.docx"), b"0123456789").unwrap();
        let mut metered = crate::extract::Metered {
            file: std::fs::File::open(d.join("short.docx")).unwrap(),
            left: 7,
        };
        let mut read = String::new();
        assert!(metered.read_to_string(&mut read).is_err());
        assert_eq!(read, "0123456");

        // A part that is all tags: the parser's work is bounded, not only the text it gives.
        let tag = format!("<w:x w:val=\"{}\"/>", "a".repeat(1000));
        let tags = tag.repeat(MAX_XML as usize / tag.len() + 1);
        let body = word(&format!("{tags}{}", p("Behind the limit")));
        zip_file(
            &d.join("tags.docx"),
            &[
                ("word/document.xml", body.as_bytes()),
                ("word/header1.xml", p("A header").as_bytes()),
            ],
        );
        assert_eq!(
            text(&d.join("tags.docx"), u64::MAX),
            None,
            "neither the text behind the limit nor the part after it"
        );
        let body = word(&format!("{}{}", tag.repeat(1000), p("Within the limit")));
        zip_file(
            &d.join("fewer.docx"),
            &[
                ("word/document.xml", body.as_bytes()),
                ("word/header1.xml", p("A header").as_bytes()),
            ],
        );
        assert_eq!(
            text(&d.join("fewer.docx"), u64::MAX)
                .map(|t| tidy(&t))
                .as_deref(),
            Some("Within the limit\nA header")
        );
        let _ = std::fs::remove_dir_all(d);
    }

    /// Runs and paragraphs opened by the million and never closed are kept track of only so
    /// deep: the text inside and after them is read as ever.
    #[test]
    fn runs_and_paragraphs_nested_past_the_limit_still_close() {
        let n = 3 * NESTED;
        let xml = format!(
            "{}{}<w:t>deep</w:t>{}{}<w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r><w:r><w:t>after</w:t></w:r></w:p>",
            "<w:p>".repeat(n),
            "<w:r>".repeat(n),
            "</w:r>".repeat(n),
            "</w:p>".repeat(n)
        );
        let mut out = crate::extract::Text::new();
        read(xml.as_bytes(), &WORD, &mut out, &mut Styles::default());
        assert_eq!(tidy(&out), "deep\nafter");
    }

    /// Styles named in megabytes, and more styles than any document has, are not kept: the
    /// bytes held for styles stay small whatever the file says.
    #[test]
    fn styles_named_past_any_real_name_are_not_kept() {
        let long = "s".repeat(10 * STYLE_NAME);
        let xml: String = (0..50)
            .map(|i| format!("<w:style w:styleId=\"{long}{i}\"><w:basedOn w:val=\"{long}\"/></w:style>"))
            .chain((0..STYLES + 10).map(|i| format!("<w:style w:styleId=\"s{i}\"/>")))
            .collect();
        let mut styles = Styles::default();
        read(xml.as_bytes(), &WORD, &mut crate::extract::Text::new(), &mut styles);
        assert_eq!(styles.by.len(), STYLES);
        assert!(styles.by.keys().all(|k| k.len() <= STYLE_NAME));
        let p = format!("<w:p><w:pPr><w:pStyle w:val=\"{long}\"/></w:pPr><w:r><w:rPr><w:rStyle w:val=\"{long}\"/></w:rPr><w:t>kept</w:t></w:r></w:p>");
        let mut out = crate::extract::Text::new();
        read(p.as_bytes(), &WORD, &mut out, &mut Styles::default());
        assert_eq!(tidy(&out), "kept");
    }
}
