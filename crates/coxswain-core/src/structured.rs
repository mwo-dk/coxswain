//! What the structured previews read (`preview::structured`): certificates and property lists
//! (the data module), calendars and address books, and a data file's tree (JSON, YAML, TOML).
//! Moved from the desktop app's own readers, so both apps show the same.

use crate::t;
#[cfg(feature = "data")]
use std::io::Read;
use std::path::Path;

type Res<T> = Result<T, String>;

/// One certificate, as the preview shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cert {
    pub subject: String,
    pub issuer: String,
    pub not_before: String,
    pub not_after: String,
    /// Seconds until expiry; negative once expired.
    pub expires_in: i64,
    pub names: Vec<String>,
    pub serial: String,
    pub is_ca: bool,
}

/// The data module left out of the build: no certificate reader (x509-parser).
#[cfg(not(feature = "data"))]
pub fn certs(_: &Path) -> Res<Vec<Cert>> {
    Err(crate::modules::not_built("data"))
}

#[cfg(feature = "data")]
pub fn certs(path: &Path) -> Res<Vec<Cert>> {
    use x509_parser::prelude::*;
    let data = whole(path)?;
    let now = ASN1Time::now().timestamp();
    let describe = |c: &X509Certificate| {
        let names = c
            .subject_alternative_name()
            .ok()
            .flatten()
            .map(|san| {
                san.value
                    .general_names
                    .iter()
                    .filter_map(|n| match n {
                        GeneralName::DNSName(d) => Some(d.to_string()),
                        GeneralName::RFC822Name(m) => Some(m.to_string()),
                        GeneralName::IPAddress(ip) if ip.len() == 4 => Some(ip.iter().map(u8::to_string).collect::<Vec<_>>().join(".")),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Cert {
            subject: c.subject().to_string(),
            issuer: c.issuer().to_string(),
            not_before: c.validity().not_before.to_string(),
            not_after: c.validity().not_after.to_string(),
            expires_in: c.validity().not_after.timestamp() - now,
            names,
            serial: c.raw_serial_as_string(),
            is_ca: c.is_ca(),
        }
    };
    if data.starts_with(b"-----BEGIN") || data.windows(10).any(|w| w == b"-----BEGIN") {
        let mut out = vec![];
        for pem in Pem::iter_from_buffer(&data).flatten() {
            if pem.label == "CERTIFICATE"
                && let Ok(c) = pem.parse_x509()
            {
                out.push(describe(&c));
            }
        }
        return if out.is_empty() { Err(t!("err.no_certificate")) } else { Ok(out) };
    }
    let (_, c) = parse_x509_certificate(&data).map_err(|e| e.to_string())?;
    Ok(vec![describe(&c)])
}

/// The whole file, when it is no larger than the preview reads whole (`viewers::MAX_WHOLE`):
/// a file merely named `.pem` or `.plist` may be a disk image of gigabytes.
#[cfg(feature = "data")]
fn whole(path: &Path) -> Res<Vec<u8>> {
    let max = crate::viewers::MAX_WHOLE;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() > max {
        return Err(t!("render.too_large"));
    }
    let mut v = vec![];
    f.take(max + 1).read_to_end(&mut v).map_err(|e| e.to_string())?;
    if v.len() as u64 > max {
        return Err(t!("render.too_large"));
    }
    Ok(v)
}

/// A macOS property list (binary or XML) as XML text.
/// The data module left out of the build: no property list reader (plist).
#[cfg(not(feature = "data"))]
pub fn plist_xml(_: &Path) -> Res<String> {
    Err(crate::modules::not_built("data"))
}

#[cfg(feature = "data")]
pub fn plist_xml(path: &Path) -> Res<String> {
    let max = crate::viewers::MAX_WHOLE;
    let data = whole(path)?;
    if !binary_plist_fits(&data, max) || !text_plist_fits(&data) {
        return Err(t!("render.too_large"));
    }
    let v = plist::Value::from_reader(std::io::Cursor::new(data)).map_err(|e| e.to_string())?;
    let mut out = vec![];
    v.to_writer_xml(&mut out).map_err(|e| e.to_string())?;
    // A binary list is smaller than its XML: the text shown has the same limit.
    if out.len() as u64 > max {
        return Err(t!("render.too_large"));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Whether an XML or ASCII property list nests no deeper than `binary_plist_fits` lets a
/// binary one. The `plist` crate builds any depth without recursion, but drops the tree by
/// recursion, also when it stops at a fault: 200,000 nested arrays, 3 MB of XML, overflow the
/// stack and end the app. The text is read here the way the crate reads it: as XML, and as
/// ASCII too unless the crate's XML reader would have started (it tries XML first, then ASCII).
#[cfg(feature = "data")]
fn text_plist_fits(d: &[u8]) -> bool {
    const DEPTH: usize = 512;
    if d.starts_with(b"bplist00") {
        return true;
    }
    // XML: the crate's own reader, set as the crate sets it; it stops where the crate stops.
    let mut xml = quick_xml::Reader::from_reader(d);
    let config = xml.config_mut();
    config.trim_text(false);
    config.check_end_names = true;
    config.expand_empty_elements = true;
    let (mut depth, mut buffer) = (0usize, vec![]);
    // Read as XML for sure once the crate's XML reader has started: a declaration, a doctype or
    // a list comes before anything it would stop at. Otherwise the crate may read ASCII.
    let mut xml_only = None;
    loop {
        let event = xml.read_event_into(&mut buffer);
        if xml_only.is_none() {
            use quick_xml::events::Event as X;
            match &event {
                Ok(X::Decl(_) | X::DocType(_)) => xml_only = Some(true),
                Ok(X::Start(e)) if matches!(e.local_name().as_ref(), "array" | "dict") => xml_only = Some(true),
                Ok(X::End(e)) if matches!(e.local_name().as_ref(), "array" | "dict") => xml_only = Some(true),
                Ok(X::Start(e)) if e.local_name().as_ref() == "plist" => {}
                Ok(X::Text(t)) if t.chars().all(char::is_whitespace) => {}
                Ok(X::PI(_) | X::Comment(_) | X::CData(_) | X::End(_)) => {}
                _ => xml_only = Some(false),
            }
        }
        match event {
            Ok(quick_xml::events::Event::Start(e)) if matches!(e.local_name().as_ref(), "array" | "dict") => {
                depth += 1;
                if depth > DEPTH {
                    return false;
                }
            }
            Ok(quick_xml::events::Event::End(e)) if matches!(e.local_name().as_ref(), "array" | "dict") => depth = depth.saturating_sub(1),
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
        buffer.clear();
    }
    if xml_only == Some(true) {
        return true;
    }
    // ASCII: `(` and `{` open, `)` and `}` close, outside quoted strings, comments and the
    // strings without quotes (which end at a delimiter, and may hold `/` and quotes).
    let (mut depth, mut i) = (0usize, 0);
    let ends = |c: u8| matches!(c, b' ' | b'(' | b')' | b'{' | b'}' | b'\r' | b'\n' | b'\t' | b';' | b',' | b'=');
    while let Some(&c) = d.get(i) {
        i += 1;
        match c {
            b'(' | b'{' => {
                depth += 1;
                if depth > DEPTH {
                    return false;
                }
            }
            b')' | b'}' => depth = depth.saturating_sub(1),
            b',' | b';' | b'=' | b' ' | b'\r' | b'\t' | b'\n' => {}
            b'"' | b'\'' => loop {
                match d.get(i) {
                    None => break,
                    Some(&b'\\') => i += 2,
                    Some(&q) => {
                        i += 1;
                        if q == c {
                            break;
                        }
                    }
                }
            },
            b'/' if d.get(i) == Some(&b'/') => i = d[i..].iter().position(|&c| c == b'\n').map_or(d.len(), |p| i + p),
            // As the crate reads it: a `*` and the character after it are taken together, so
            // `**/` does not end the comment.
            b'/' if d.get(i) == Some(&b'*') => {
                let mut latest = b' ';
                loop {
                    if latest == b'*' {
                        let Some(&c) = d.get(i) else { break };
                        i += 1;
                        if c == b'/' {
                            break;
                        }
                    }
                    let Some(&c) = d.get(i) else { break };
                    (latest, i) = (c, i + 1);
                }
            }
            _ => i = d[i..].iter().position(|&c| ends(c)).map_or(d.len(), |p| i + p),
        }
    }
    true
}

/// Whether a binary property list stays within `max` once built as a tree. Its objects are
/// shared by reference, and the `plist` crate refuses cycles only: a few kilobytes whose arrays
/// each name the next one twice grow exponentially. The objects are walked in the crate's own
/// order, each counted as often as it is reached (64 per object, a string's or data's bytes, a
/// container's references and slots), with one running total, so a fault the crate stops at
/// (`true`: it refuses the file) comes only after what it would have built is counted.
#[cfg(feature = "data")]
fn binary_plist_fits(d: &[u8], max: u64) -> bool {
    const NODE: u64 = 64;
    // Deeper than any real list; a deep tree is also dropped by recursion.
    const DEPTH: usize = 512;
    let per_ref = 8 + std::mem::size_of::<plist::Value>() as u64;
    if !d.starts_with(b"bplist00") || d.len() < 40 {
        return true;
    }
    let be = |at: usize, n: usize| -> Option<u64> { d.get(at..at.checked_add(n)?).map(|b| b.iter().fold(0u64, |a, &x| a << 8 | x as u64)) };
    let t = d.len() - 32;
    let (off_size, ref_size) = (d[t + 6] as usize, d[t + 7] as usize);
    let (Some(n), Some(top), Some(table)) = (be(t + 8, 8), be(t + 16, 8), be(t + 24, 8)) else { return true };
    if !(1..=8).contains(&off_size) || !(1..=8).contains(&ref_size) || top >= n {
        return true;
    }
    // More objects than could each be built once is too large already.
    if n > max / NODE {
        return false;
    }
    let n = n as usize;
    // An object's own cost, and for a container where its references start and how many.
    let object = |i: usize| -> Option<(u64, usize, usize, bool)> {
        let o = be(usize::try_from(table).ok()?.checked_add(i.checked_mul(off_size)?)?, off_size)? as usize;
        let marker = *d.get(o)?;
        let (count, head) = match marker & 0xf {
            0xf if matches!(marker >> 4, 0x4 | 0x5 | 0x6 | 0xa | 0xc | 0xd) => {
                // As the crate reads it: the size byte's two low bits.
                let size = 1usize << (*d.get(o + 1)? & 0x3);
                (be(o + 2, size)?, 2 + size)
            }
            c => (c as u64, 1),
        };
        let refs = match marker >> 4 {
            0x4 | 0x5 => return Some((NODE.saturating_add(count), 0, 0, false)),
            0x6 => return Some((NODE.saturating_add(count.saturating_mul(2)), 0, 0, false)),
            0xa | 0xc => count,
            0xd => count.checked_mul(2)?,
            _ => return Some((NODE, 0, 0, false)),
        };
        // The crate reads all of them before it builds the first: they must be in the file.
        let refs = usize::try_from(refs).ok()?;
        let start = o + head;
        d.get(start..start.checked_add(refs.checked_mul(ref_size)?)?)?;
        Some((NODE.saturating_add((refs as u64).saturating_mul(per_ref)), start, refs, marker >> 4 == 0xd))
    };
    let mut total = 0u64;
    let mut on_path = vec![false; n];
    // Each open container: itself, where its references start, the next one, how many, a dict.
    let mut stack: Vec<(usize, usize, usize, usize, bool)> = vec![];
    let mut next = Some(top as usize);
    loop {
        if let Some(k) = next.take() {
            if k >= n || on_path[k] {
                return true;
            }
            let Some((cost, start, refs, dict)) = object(k) else { return true };
            total = total.saturating_add(cost);
            if total > max || stack.len() >= DEPTH {
                return false;
            }
            if refs > 0 {
                on_path[k] = true;
                stack.push((k, start, 0, refs, dict));
            }
            continue;
        }
        let Some(open) = stack.last_mut() else { return true };
        let (k, start, j, refs, dict) = *open;
        if j == refs {
            on_path[k] = false;
            stack.pop();
            continue;
        }
        open.2 += 1;
        // A dict's keys come first in the file, its values after; the crate takes them in pairs.
        let at = if dict { if j % 2 == 0 { j / 2 } else { refs / 2 + j / 2 } } else { j };
        let Some(r) = be(start + at * ref_size, ref_size) else { return true };
        next = Some(usize::try_from(r).unwrap_or(usize::MAX));
    }
}

// ---------------------------------------------------------------- calendars and address books

/// RFC 5545 / 6350 content lines, unfolded: (name in capitals, value unescaped).
fn content_lines(src: &str) -> Vec<(String, String)> {
    let unfolded = src.replace("\r\n ", "").replace("\r\n\t", "").replace("\n ", "").replace("\n\t", "");
    unfolded
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (head, value) = l.split_once(':').unwrap_or((l, ""));
            let name = head.split(';').next().unwrap_or_default().to_uppercase();
            let mut v = String::with_capacity(value.len());
            let mut chars = value.chars();
            while let Some(c) = chars.next() {
                match (c, chars.clone().next()) {
                    ('\\', Some('n' | 'N')) => {
                        chars.next();
                        v.push('\n');
                    }
                    ('\\', Some(e @ (',' | ';' | '\\'))) => {
                        chars.next();
                        v.push(e);
                    }
                    _ => v.push(c),
                }
            }
            (name, v)
        })
        .collect()
}

/// 20260928T100000Z -> "2026-09-28 10:00 UTC"; all-day 20260928 -> "2026-09-28"; else as it is.
fn ical_date(v: &str) -> String {
    let b = v.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    if !digits(0..8) {
        return v.to_string();
    }
    let mut out = format!("{}-{}-{}", &v[0..4], &v[4..6], &v[6..8]);
    let time = b.get(8) == Some(&b'T') && digits(9..13);
    if time {
        out += &format!(" {}:{}", &v[9..11], &v[11..13]);
    }
    let zone_at = if time { 9 + v[9..].bytes().take_while(u8::is_ascii_digit).count() } else { 8 };
    if b.get(zone_at) == Some(&b'Z') {
        out += " UTC";
    }
    out
}

/// One event of a calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub title: String,
    pub start: String,
    pub end: String,
    pub place: String,
    pub note: String,
}

/// The events of an .ics file, in file order; a property's first value counts.
pub fn calendar(src: &str) -> Vec<Event> {
    let mut events = vec![];
    let mut cur: Option<Vec<(String, String)>> = None;
    for (name, value) in content_lines(src) {
        match (name.as_str(), &mut cur) {
            ("BEGIN", _) if value == "VEVENT" => cur = Some(vec![]),
            ("END", Some(_)) if value == "VEVENT" => events.push(cur.take().unwrap_or_default()),
            (_, Some(props)) => props.push((name, value)),
            _ => {}
        }
    }
    events
        .into_iter()
        .map(|props| {
            let get = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            Event {
                title: get("SUMMARY").unwrap_or_else(|| t!("render.no_title")),
                start: get("DTSTART").map(|d| ical_date(&d)).unwrap_or_default(),
                end: get("DTEND").map(|d| ical_date(&d)).unwrap_or_default(),
                place: get("LOCATION").unwrap_or_default(),
                note: get("DESCRIPTION").unwrap_or_default(),
            }
        })
        .collect()
}

/// One card of an address book.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Card {
    pub name: Option<String>,
    pub org: Option<String>,
    pub title: Option<String>,
    pub email: Vec<String>,
    pub tel: Vec<String>,
}

/// The cards of a .vcf file.
pub fn contacts(src: &str) -> Vec<Card> {
    let mut cards = vec![];
    let mut cur: Option<Card> = None;
    for (name, value) in content_lines(src) {
        match (name.as_str(), &mut cur) {
            ("BEGIN", _) if value.eq_ignore_ascii_case("VCARD") => cur = Some(Card::default()),
            ("END", Some(_)) => cards.push(cur.take().unwrap_or_default()),
            ("FN", Some(c)) => c.name = Some(value),
            ("ORG", Some(c)) => c.org = Some(value.replace(';', ", ")),
            ("TITLE", Some(c)) => c.title = Some(value),
            ("EMAIL", Some(c)) => c.email.push(value),
            ("TEL", Some(c)) => c.tel.push(value),
            _ => {}
        }
    }
    cards
}

// ---------------------------------------------------------------- a data file's tree

/// What a value of a data file is, for its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    String,
    Number,
    Bool,
    Null,
    /// A list of this many.
    List,
    /// A map of this many.
    Map,
}

/// A node of a data file's tree: its key (none for a list's item and the top), what it holds,
/// its value as shown (a string quoted, as JSON writes it), and its children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub key: Option<String>,
    pub value: Value,
    pub text: String,
    pub kids: Vec<u32>,
}

/// The most nodes of a tree: more than a file of the size read can hold.
const MOST_NODES: usize = 4_000_000;
/// The deepest a tree nests; deeper is no data file anyone writes.
const DEEPEST: usize = 512;

/// A tree made as a parser goes, with no recursion of its own: node 0 is the top.
#[derive(Default)]
struct Builder {
    nodes: Vec<Node>,
    /// The open containers, and for a map the key of its next value.
    open: Vec<(u32, Option<String>, bool)>,
}

impl Builder {
    fn add(&mut self, value: Value, text: String) -> Res<u32> {
        if self.nodes.len() >= MOST_NODES {
            return Err(t!("render.too_large"));
        }
        let n = self.nodes.len() as u32;
        let key = match self.open.last_mut() {
            Some((parent, key, _)) => {
                let k = key.take();
                self.nodes[*parent as usize].kids.push(n);
                k
            }
            None => None,
        };
        self.nodes.push(Node { key, value, text, kids: vec![] });
        Ok(n)
    }
    fn leaf(&mut self, value: Value, text: String) -> Res<()> {
        self.add(value, text).map(|_| ())
    }
    fn begin(&mut self, value: Value) -> Res<()> {
        if self.open.len() >= DEEPEST {
            return Err(t!("render.too_large"));
        }
        let n = self.add(value, String::new())?;
        self.open.push((n, None, value == Value::Map));
        Ok(())
    }
    fn end(&mut self) {
        self.open.pop();
    }
    /// The key of the next value, when a map is open.
    fn key(&mut self, k: String) {
        if let Some((_, key, true)) = self.open.last_mut() {
            *key = Some(k);
        }
    }
    fn done(mut self) -> Vec<Node> {
        // A container's text: how many it holds, as `[3]` or `{3}`.
        for n in &mut self.nodes {
            match n.value {
                Value::List => n.text = format!("[{}]", n.kids.len()),
                Value::Map => n.text = format!("{{{}}}", n.kids.len()),
                _ => {}
            }
        }
        self.nodes
    }
}

fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// A JSON value fed into the builder, map keys in their order.
struct Fed<'b>(&'b mut Builder);

impl<'de> serde::de::DeserializeSeed<'de> for Fed<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Fed<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a data value")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<(), E> {
        self.0.leaf(Value::Bool, v.to_string()).map_err(E::custom)
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<(), E> {
        self.0.leaf(Value::Number, v.to_string()).map_err(E::custom)
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<(), E> {
        self.0.leaf(Value::Number, v.to_string()).map_err(E::custom)
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<(), E> {
        self.0.leaf(Value::Number, v.to_string()).map_err(E::custom)
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<(), E> {
        self.0.leaf(Value::String, quoted(v)).map_err(E::custom)
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        self.0.leaf(Value::Null, "null".into()).map_err(E::custom)
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<(), E> {
        self.visit_unit()
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        use serde::de::Error;
        self.0.begin(Value::List).map_err(A::Error::custom)?;
        while seq.next_element_seed(Fed(&mut *self.0))?.is_some() {}
        self.0.end();
        Ok(())
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        use serde::de::Error;
        self.0.begin(Value::Map).map_err(A::Error::custom)?;
        while let Some(k) = map.next_key::<String>()? {
            self.0.key(k);
            map.next_value_seed(Fed(&mut *self.0))?;
        }
        self.0.end();
        Ok(())
    }
}

/// A YAML file's first document: its events, aliases shown as such, never expanded (a few lines
/// that name each other could make billions of nodes).
fn yaml(src: &str) -> Res<Vec<Node>> {
    use yaml_rust2::parser::{Event as E, EventReceiver, Parser};
    use yaml_rust2::scanner::TScalarStyle;
    struct R {
        b: Builder,
        docs: usize,
        err: Option<String>,
        /// Per open container: whether its next scalar is a key (a map's, between its values).
        keyed: Vec<bool>,
        maps: Vec<bool>,
        /// Inside a list or map used as a key (rare): how deep; its contents are left out.
        skip: usize,
    }
    impl R {
        fn key_taken(&mut self) {
            if let Some(k) = self.keyed.last_mut() {
                *k = false;
            }
        }
        fn at_key(&self) -> bool {
            self.keyed.last() == Some(&true)
        }
        /// A value went in: in a map, the next scalar is a key again.
        fn valued(&mut self) {
            if let (Some(k), Some(true)) = (self.keyed.last_mut(), self.maps.last()) {
                *k = true;
            }
        }
        fn fail(&mut self, r: Res<()>) {
            if let Err(e) = r {
                self.err.get_or_insert(e);
            }
        }
    }
    impl EventReceiver for R {
        fn on_event(&mut self, ev: E) {
            if self.err.is_some() || self.docs > 1 {
                return;
            }
            if self.skip > 0 {
                match ev {
                    E::SequenceStart(..) | E::MappingStart(..) => self.skip += 1,
                    E::SequenceEnd | E::MappingEnd => self.skip -= 1,
                    _ => {}
                }
                return;
            }
            match ev {
                E::DocumentStart => self.docs += 1,
                E::Alias(_) if self.at_key() => {
                    self.b.key("*alias".into());
                    self.key_taken();
                }
                E::Scalar(s, ..) if self.at_key() => {
                    // A key is its text as written.
                    self.b.key(s);
                    self.key_taken();
                }
                E::Alias(_) => {
                    let r = self.b.leaf(Value::Null, "*alias".into());
                    self.fail(r);
                    self.valued();
                }
                E::Scalar(s, style, ..) => {
                    let (value, text) = if style != TScalarStyle::Plain {
                        (Value::String, quoted(&s))
                    } else {
                        match s.as_str() {
                            "~" | "null" | "Null" | "NULL" | "" => (Value::Null, "null".into()),
                            "true" | "True" | "TRUE" | "false" | "False" | "FALSE" => (Value::Bool, s.to_lowercase()),
                            _ if s.parse::<f64>().is_ok() || s.parse::<i64>().is_ok() => (Value::Number, s),
                            _ => (Value::String, quoted(&s)),
                        }
                    };
                    let r = self.b.leaf(value, text);
                    self.fail(r);
                    self.valued();
                }
                E::SequenceStart(..) | E::MappingStart(..) => {
                    let map = matches!(ev, E::MappingStart(..));
                    // A list or map as a key (rare): shown as the key "?", the value after it.
                    if self.at_key() {
                        self.b.key("?".into());
                        self.key_taken();
                        self.skip = 1;
                        return;
                    }
                    let r = self.b.begin(if map { Value::Map } else { Value::List });
                    if r.is_err() {
                        return self.fail(r);
                    }
                    self.keyed.push(map);
                    self.maps.push(map);
                }
                E::SequenceEnd | E::MappingEnd => {
                    self.b.end();
                    self.keyed.pop();
                    self.maps.pop();
                    self.valued();
                }
                _ => {}
            }
        }
    }
    let mut r = R { b: Builder::default(), docs: 0, err: None, keyed: vec![], maps: vec![], skip: 0 };
    // Event by event: the parser's own `load` recurses once a level, and a file can nest deep.
    let mut p = Parser::new_from_str(src);
    loop {
        let (ev, _) = p.next_token().map_err(|e| e.to_string())?;
        if ev == E::StreamEnd || r.err.is_some() || r.docs > 1 {
            break;
        }
        r.on_event(ev);
    }
    if let Some(e) = r.err {
        return Err(e);
    }
    // Several documents in one file: shown as its source, as before.
    if r.docs > 1 {
        return Err("more than one document".into());
    }
    if r.b.nodes.is_empty() {
        r.b.leaf(Value::Null, "null".into())?;
    }
    Ok(r.b.done())
}

/// A TOML item into the builder: tables and inline tables as maps, arrays (of tables too) as
/// lists. Its depth is the parser's to limit.
fn toml_item(b: &mut Builder, item: &toml_edit::Item) -> Res<()> {
    use toml_edit::{Item, Value as V};
    fn value(b: &mut Builder, v: &V) -> Res<()> {
        match v {
            V::String(s) => b.leaf(Value::String, quoted(s.value())),
            V::Integer(i) => b.leaf(Value::Number, i.value().to_string()),
            V::Float(f) => b.leaf(Value::Number, f.value().to_string()),
            V::Boolean(x) => b.leaf(Value::Bool, x.value().to_string()),
            V::Datetime(d) => b.leaf(Value::String, d.value().to_string()),
            V::Array(a) => {
                b.begin(Value::List)?;
                for x in a.iter() {
                    value(b, x)?;
                }
                b.end();
                Ok(())
            }
            V::InlineTable(t) => {
                b.begin(Value::Map)?;
                for (k, x) in t.iter() {
                    b.key(k.to_string());
                    value(b, x)?;
                }
                b.end();
                Ok(())
            }
        }
    }
    match item {
        Item::None => Ok(()),
        Item::Value(v) => value(b, v),
        Item::Table(t) => {
            b.begin(Value::Map)?;
            for (k, x) in t.iter() {
                b.key(k.to_string());
                toml_item(b, x)?;
            }
            b.end();
            Ok(())
        }
        Item::ArrayOfTables(a) => {
            b.begin(Value::List)?;
            for t in a.iter() {
                b.begin(Value::Map)?;
                for (k, x) in t.iter() {
                    b.key(k.to_string());
                    toml_item(b, x)?;
                }
                b.end();
            }
            b.end();
            Ok(())
        }
    }
}

/// The tree of a data file's text, by its ending (`json`, `geojson`, `yaml`, `yml`, `toml`);
/// the parser's error when it does not parse.
pub fn tree(src: &str, ending: &str) -> Res<Vec<Node>> {
    let mut b = Builder::default();
    match ending {
        "json" | "geojson" => {
            use serde::de::DeserializeSeed;
            let mut de = serde_json::Deserializer::from_str(src);
            Fed(&mut b).deserialize(&mut de).map_err(|e| e.to_string())?;
            de.end().map_err(|e| e.to_string())?;
        }
        "toml" => {
            // toml_edit keeps the file's order (the `toml` crate here sorts keys).
            let doc = src.parse::<toml_edit::DocumentMut>().map_err(|e| e.to_string())?;
            toml_item(&mut b, doc.as_item())?;
        }
        "yaml" | "yml" => return yaml(src),
        _ => return Err(t!("render.no_tree", "ext" => ending)),
    }
    Ok(b.done())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// references.
    fn bplist(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut d = b"bplist00".to_vec();
        let mut offsets = vec![];
        for o in objects {
            offsets.push(u8::try_from(d.len()).expect("a fixture of one-byte offsets"));
            d.extend(o);
        }
        let table = d.len() as u64;
        d.extend(&offsets);
        d.extend([0, 0, 0, 0, 0, 0, 1, 1]);
        d.extend((offsets.len() as u64).to_be_bytes());
        d.extend(0u64.to_be_bytes());
        d.extend(table.to_be_bytes());
        d
    }

    #[cfg(feature = "data")]
    /// `depth` arrays from `from` on, each naming the next twice, and a string at the bottom:
    /// a few hundred bytes that build 2^depth strings. `long`: counts in the long form, with a
    /// size byte the crate reads by its two low bits only.
    fn doubling(from: u8, depth: u8, long: bool) -> Vec<Vec<u8>> {
        let mut v: Vec<Vec<u8>> = (from..from + depth).map(|i| if long { vec![0xaf, 0x14, 2, i + 1, i + 1] } else { vec![0xa2, i + 1, i + 1] }).collect();
        v.push(b"Ux1234".to_vec());
        v
    }

    #[cfg(feature = "data")]
    #[test]
    fn a_property_list_that_grows_when_built_is_refused() {
        let d = std::env::temp_dir().join(format!("coxswain-plist-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("x.plist");
        let text = |bytes: Vec<u8>| {
            std::fs::write(&file, bytes).unwrap();
            plist_xml(&file)
        };
        assert_eq!(text(bplist(&doubling(0, 3, false))).unwrap().matches("<string>x1234</string>").count(), 8, "a sane one is shown");
        assert_eq!(text(bplist(&doubling(0, 3, true))).unwrap().matches("<string>x1234</string>").count(), 8, "long counts as the crate reads them");
        assert_eq!(text(bplist(&doubling(0, 60, false))).unwrap_err(), t!("render.too_large"));
        assert_eq!(text(bplist(&doubling(0, 40, true))).unwrap_err(), t!("render.too_large"));
        // A fault after the bomb: the crate builds the bomb first, so it is counted first.
        let mut bad_after = vec![vec![0xa2, 1, 200]];
        bad_after.extend(doubling(1, 60, false));
        assert_eq!(text(bplist(&bad_after)).unwrap_err(), t!("render.too_large"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(feature = "data")]
    #[test]
    fn a_huge_certificate_or_list_is_not_read() {
        let d = std::env::temp_dir().join(format!("coxswain-whole-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let big = d.join("disk.pem");
        // Sparse: nothing is written, the size alone says it is too large.
        std::fs::File::create(&big).unwrap().set_len(crate::viewers::MAX_WHOLE + 1).unwrap();
        assert_eq!(certs(&big).err(), Some(t!("render.too_large")));
        std::fs::write(d.join("small.pem"), "-----BEGIN CERTIFICATE-----\nnot one\n-----END CERTIFICATE-----\n").unwrap();
        assert_eq!(certs(&d.join("small.pem")).err(), Some(t!("err.no_certificate")));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A song inside a zip, previewed from memory, has its facts read from those bytes.

    #[test]
    fn calendars_and_cards() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Launch\\, at last\r\nDTSTART:20260928T100000Z\r\nDTEND;VALUE=DATE:20260929\r\nLOCATION:Pad 39A\r\nDESCRIPTION:Go\\nfor launch\r\n  today\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let e = calendar(ics);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0], Event { title: "Launch, at last".into(), start: "2026-09-28 10:00 UTC".into(), end: "2026-09-29".into(), place: "Pad 39A".into(), note: "Go\nfor launch today".into() });
        assert_eq!(e[1].title, t!("render.no_title"));
        let vcf = "BEGIN:VCARD\nFN:Ada Lovelace\nORG:Analytical;Engines\nEMAIL;TYPE=work:ada@example.com\nTEL:+44 1\nEND:VCARD\nbegin:vcard\nEND:VCARD\n";
        let c = contacts(vcf);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].name.as_deref(), c[0].org.as_deref(), c[0].email.len(), c[0].tel.len()), (Some("Ada Lovelace"), Some("Analytical, Engines"), 1, 1));
        assert_eq!(c[1], Card::default());
    }

    #[test]
    fn trees_keep_their_order_and_refuse_what_grows() {
        let shown = |n: &[Node]| n.iter().map(|x| format!("{}={}", x.key.clone().unwrap_or_default(), x.text)).collect::<Vec<_>>();
        let j = tree(r#"{"z": 1, "a": [true, null, "x"], "m": {}}"#, "json").unwrap();
        assert_eq!(shown(&j), ["={3}", "z=1", "a=[3]", "=true", "=null", "=\"x\"", "m={0}"]);
        assert_eq!(j[0].kids, [1, 2, 6]);
        let t = tree("title = 'Rocket'\nwhen = 2026-09-28T10:00:00Z\n[stage]\nn = 2\n", "toml").unwrap();
        assert_eq!(shown(&t)[..4], ["={3}", "title=\"Rocket\"", "when=2026-09-28T10:00:00Z", "stage={1}"]);
        let y = tree("b: 1\na:\n  - x\n  - 'y'\n  - ~\nc: &k {p: q}\nd: *k\n", "yaml").unwrap();
        assert_eq!(shown(&y), ["={4}", "b=1", "a=[3]", "=\"x\"", "=\"y\"", "=null", "c={1}", "p=\"q\"", "d=*alias"]);
        // A few lines naming each other are no billion nodes: aliases are not expanded.
        let bomb = "a: &a [x, x]\nb: &b [*a, *a]\nc: &c [*b, *b]\nd: [*c, *c]\n";
        assert!(tree(bomb, "yaml").unwrap().len() < 20);
        assert!(tree("a: 1\n---\nb: 2\n", "yaml").is_err(), "several documents: the source");
        assert!(tree("{", "json").is_err());
        assert!(tree(&"[".repeat(100_000), "json").is_err(), "too deep");
        assert!(tree(&"- ".repeat(100_000), "yaml").is_err(), "too deep");
        assert!(tree("x", "ini").is_err());
    }

    #[test]
    #[cfg(feature = "data")]
    fn a_property_list_as_xml() {
        let d = std::env::temp_dir().join(format!("coxswain-plist-xml-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut dict = plist::Dictionary::new();
        dict.insert("Name".into(), "Coxswain".into());
        plist::Value::Dictionary(dict).to_file_binary(d.join("i.plist")).unwrap();
        let xml = plist_xml(&d.join("i.plist")).unwrap();
        assert!(xml.contains("<key>Name</key>") && xml.contains("<string>Coxswain</string>"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// 200,000 nested arrays, as XML and as ASCII, are refused before the crate builds them:
    /// on a thread with a small stack, dropping such a tree overflows it, also when the crate
    /// stops at a fault after the last close but one. 512 levels still show.
    #[test]
    #[cfg(feature = "data")]
    fn a_deeply_nested_property_list_is_refused() {
        let d = std::env::temp_dir().join(format!("coxswain-plist-deep-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let xml = |body: String| format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">{body}</plist>");
        let n = 200_000;
        let refused = [
            xml(format!("{}{}", "<array>".repeat(n), "</array>".repeat(n))),
            // A fault before the outermost close: the crate drops what it built.
            xml(format!("{}{}", "<array>".repeat(n), "</array>".repeat(n - 1))),
            // Closes the crate does not see: in a comment, a quoted value, CDATA.
            xml(format!("{}{}", "<array><!-- </array> -->".repeat(n), "</array>".repeat(n))),
            xml(format!("{}{}", "<x:array a='</array>'>".repeat(n), "</x:array>".repeat(n))),
            format!("{}{}", "(".repeat(n), ")".repeat(n)),
            format!("{}{}", "( \")\" /* ) */ a/b ".repeat(n), ")".repeat(n)),
            // The crate's comment goes on past `**/`.
            format!("{}{}", "( /* **/ ) */ ".repeat(n), ")".repeat(n)),
            xml(format!("{}{}", "<dict><key>k</key>".repeat(513), "</dict>".repeat(513))),
            format!("{}{}", "{k=".repeat(513), "}".repeat(513)),
        ];
        // A list of 600 strings that open a bracket is XML, not 600 levels of ASCII.
        let sad = xml(format!("<array>{}</array>", "<string>:(</string>".repeat(600)));
        let shown = [xml(format!("{}{}", "<array>".repeat(512), "</array>".repeat(512))), format!("{}{}", "(".repeat(512), ")".repeat(512)), sad];
        let files: Vec<_> = refused.iter().chain(&shown).enumerate().map(|(i, text)| {
            let f = d.join(format!("{i}.plist"));
            std::fs::write(&f, text).unwrap();
            f
        }).collect();
        let got = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || files.iter().map(|f| plist_xml(f).map(|x| x.matches("<array").count())).collect::<Vec<_>>())
            .unwrap()
            .join()
            .expect("no stack overflow");
        for (i, g) in got[..refused.len()].iter().enumerate() {
            assert_eq!(g, &Err(t!("render.too_large")), "case {i}");
        }
        assert_eq!(got[refused.len()..], [Ok(512), Ok(512), Ok(1)], "512 levels of XML and of ASCII still show, and the brackets in strings");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A list used as a key: shown as `?`, its value beside it, and the keys after it in place.
    #[test]
    fn a_yaml_list_as_a_key_keeps_the_keys_after_it() {
        let t = yaml("? [a, b]\n: v\nk2: v2\n").unwrap();
        let pairs: Vec<(Option<&str>, &str)> = t.iter().filter(|n| n.key.is_some()).map(|n| (n.key.as_deref(), n.text.as_str())).collect();
        assert_eq!(pairs, [(Some("?"), "\"v\""), (Some("k2"), "\"v2\"")], "{t:?}");
    }
}
