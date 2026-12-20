//! A plugin's manifest, `plugin.toml` (#1191): who made it, what it reads, where it runs.
//!
//! The manifest is a trust boundary. Its texts are shown in the install dialog, so nothing in
//! them may pass for something else (control, bidirectional or invisible characters); its `id`
//! and `entry` become names on disk, so they are plain names only. Everything not named here is
//! refused, never ignored.
//!
//! ```toml
//! [plugin]
//! id = "foo-reader"
//! name = "Foo reader"
//! publisher = "Example Ltd"
//! version = "1.2.0"
//! contract = "0.2"        # the major.minor of wit/preview.wit it was built against
//! kind = "wasm"           # or "program"
//! entry = "foo.wasm"      # the file in the package that runs
//! kinds = ["web", "blocks"] # the views it gives; left out: ["blocks"]
//! edits = false           # whether it may propose changes to files
//! systems = ["linux"]     # left out: every system
//! arch = ["x86_64"]       # programs only, and required for them
//! permissions = ["cache"] # a private cache store
//!
//! [[reads]]
//! id = "foo"
//! name = "Foo drawings"
//! extensions = ["foo"]
//! magic = [{ offset = 0, bytes = "464f4f21" }]
//! companions = ["*.fooidx"]
//! ```

use serde::Deserialize;
use std::fmt;

/// A manifest larger than this is refused before it is parsed.
pub const MAX_BYTES: usize = 64 * 1024;
/// The contract this Coxswain speaks: `wit/preview.wit`'s `major.minor`.
pub const CONTRACT: (u32, u32) = (0, 2);

/// The systems a plugin may name, as Rust's `std::env::consts::OS` spells them.
pub const SYSTEMS: &[&str] = &[
    "freebsd",
    "dragonfly",
    "openbsd",
    "netbsd",
    "illumos",
    "solaris",
    "linux",
    "android",
    "macos",
    "windows",
];
/// The architectures a program may name, as `std::env::consts::ARCH` spells them.
pub const ARCHES: &[&str] = &[
    "x86_64",
    "aarch64",
    "x86",
    "arm",
    "riscv64",
    "powerpc64",
    "loongarch64",
    "s390x",
];

const MAX_ID: usize = 64;
const MAX_SHOWN: usize = 128;
const MAX_ENTRY: usize = 128;
const MAX_READS: usize = 32;
const MAX_EXTENSIONS: usize = 64;
const MAX_EXTENSION: usize = 16;
const MAX_MAGIC: usize = 8;
const MAX_MAGIC_OFFSET: u32 = 4096;
const MAX_MAGIC_BYTES: usize = 64;
const MAX_COMPANIONS: usize = 16;
const MIN_MAGIC_ALONE: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A sealed WebAssembly component.
    Wasm,
    /// A separate program over stdin/stdout, installed only with a trust warning.
    Program,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    /// A private cache store, handed in as a handle (#863 decision 13).
    Cache,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub contract: (u32, u32),
    pub kind: Kind,
    pub entry: String,
    /// None: every system.
    pub systems: Option<Vec<String>>,
    /// Empty for WebAssembly.
    pub arch: Vec<String>,
    pub permissions: Vec<Permission>,
    pub reads: Vec<Read>,
    /// The version of what it gives Find and Ask, 1 and up: raising it reads the plugin's types
    /// of file again in every store (`readers.plugin.<id>`); a new version that reads the same
    /// leaves it, so nothing is read again.
    pub content: u32,
    /// The kinds of view it gives (`preview::Kind`), in the order written: never empty. A plugin
    /// with `web` alone is for the desktop app only; one with `web` has a `web/` folder.
    pub kinds: Vec<crate::preview::Kind>,
    /// Whether it may propose changes to files (`preview.wit`'s `propose`); a proposal from one
    /// that says no is refused.
    pub edits: bool,
}

impl Manifest {
    /// Whether it gives no view the terminal app draws: "desktop app only".
    pub fn desktop_only(&self) -> bool {
        !self.kinds.contains(&crate::preview::Kind::Blocks)
    }
}

/// One file type a plugin reads. A file matches when its extension is one of `extensions` (or
/// there are none) and, when `magic` is given, any one of its entries matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub id: String,
    pub name: String,
    /// Lower case, without the dot.
    pub extensions: Vec<String>,
    pub magic: Vec<Magic>,
    /// The companions' extensions, lower case, without the dot (written `*.ext`): the file's own
    /// name with that extension, in the same folder.
    pub companions: Vec<String>,
}

impl Read {
    /// Whether one file could be taken by both: their first bytes do not rule it out.
    pub(super) fn may_share(&self, other: &Read) -> bool {
        let clash = |a: &Magic, b: &Magic| {
            let at = |m: &Magic, i: u64| i.checked_sub(u64::from(m.offset)).and_then(|i| m.bytes.get(i as usize).copied());
            let from = u64::from(a.offset);
            (from..from + a.bytes.len() as u64).any(|i| at(b, i).is_some_and(|y| at(a, i) != Some(y)))
        };
        self.magic.is_empty() || other.magic.is_empty() || self.magic.iter().any(|a| other.magic.iter().any(|b| !clash(a, b)))
    }
}

/// Bytes the file has at an offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Magic {
    pub offset: u32,
    pub bytes: Vec<u8>,
}

/// Why a manifest is refused, and which field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// As `plugin.id` or `reads[2].extensions[0]`; empty for the file as a whole.
    pub field: String,
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    TooLarge,
    NotUtf8,
    /// TOML's own message (an unknown field, a missing one, a wrong type), with the characters
    /// that could disguise it replaced.
    Syntax(String),
    Empty,
    TooLong(usize),
    TooMany(usize),
    /// A control, bidirectional, invisible character, or space at either end.
    Disguised,
    /// Not of the form the field takes.
    Form(&'static str),
    Duplicate,
    UnknownSystem,
    UnknownArch,
    Contract,
    /// `arch` on WebAssembly, or none on a program.
    Arch,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why = match &self.why {
            Why::TooLarge => format!("larger than {} KiB", MAX_BYTES / 1024),
            Why::NotUtf8 => "not UTF-8".into(),
            Why::Syntax(m) => m.clone(),
            Why::Empty => "empty".into(),
            Why::TooLong(n) => format!("longer than {n} bytes"),
            Why::TooMany(n) => format!("more than {n}"),
            Why::Disguised => {
                "holds control, invisible or direction characters, or spaces at an end".into()
            }
            Why::Form(f) => format!("must be {f}"),
            Why::Duplicate => "named twice".into(),
            Why::UnknownSystem => format!("not one of {}", SYSTEMS.join(", ")),
            Why::UnknownArch => format!("not one of {}", ARCHES.join(", ")),
            Why::Contract => format!(
                "not a contract this Coxswain speaks ({}.{})",
                CONTRACT.0, CONTRACT.1
            ),
            Why::Arch => "required for a program, and not allowed for WebAssembly".into(),
        };
        if self.field.is_empty() {
            write!(f, "plugin.toml: {why}")
        } else {
            write!(f, "plugin.toml, {}: {why}", self.field)
        }
    }
}

impl std::error::Error for Refusal {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    plugin: RawPlugin,
    reads: Vec<RawRead>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlugin {
    id: String,
    name: String,
    publisher: String,
    version: String,
    contract: String,
    kind: Kind,
    entry: String,
    systems: Option<Vec<String>>,
    arch: Option<Vec<String>>,
    #[serde(default)]
    permissions: Vec<Permission>,
    #[serde(default = "first_content")]
    content: u32,
    kinds: Option<Vec<String>>,
    #[serde(default)]
    edits: bool,
}

fn first_content() -> u32 {
    1
}

/// The largest `content` a manifest may give.
const MAX_CONTENT: u32 = 1_000_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRead {
    id: String,
    name: String,
    #[serde(default)]
    extensions: Vec<String>,
    #[serde(default)]
    magic: Vec<RawMagic>,
    #[serde(default)]
    companions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMagic {
    offset: u32,
    bytes: String,
}

fn refuse<T>(field: impl Into<String>, why: Why) -> Result<T, Refusal> {
    Err(Refusal {
        field: field.into(),
        why,
    })
}

/// Characters that make a text look like something it is not: format and invisible characters,
/// direction marks and overrides, fillers that draw as nothing.
pub(crate) fn disguising(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
            | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFC}' | '\u{2800}' | '\u{13430}'..='\u{1343F}'
            | '\u{16FE4}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D159}' | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
            // Private use: drawn as whatever the font puts there (a Nerd Font's padlock).
            | '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}')
}

/// At most this many combining marks on one letter: more overdraw the lines around it.
const MAX_MARKS: usize = 4;

/// A text the user is shown.
fn shown(field: &str, s: &str) -> Result<(), Refusal> {
    if s.is_empty() {
        return refuse(field, Why::Empty);
    }
    if s.len() > MAX_SHOWN {
        return refuse(field, Why::TooLong(MAX_SHOWN));
    }
    // Spaces only single and inside, so no run of them pushes text into another column.
    let spaced = s.starts_with(' ')
        || s.ends_with(' ')
        || s.contains("  ")
        || s.chars().any(|c| c.is_whitespace() && c != ' ');
    if s.chars().any(disguising) || spaced {
        return refuse(field, Why::Disguised);
    }
    let mut marks = 0;
    for (i, c) in s.chars().enumerate() {
        marks = if unicode_normalization::char::is_combining_mark(c) {
            marks + 1
        } else {
            0
        };
        if marks > 0 && (i == 0 || marks > MAX_MARKS) {
            return refuse(field, Why::Disguised);
        }
    }
    Ok(())
}

/// Names Windows keeps for devices, whatever their extension: never a folder or file of ours.
fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
}

/// An id: also a folder name.
fn id(field: &str, s: &str) -> Result<(), Refusal> {
    const FORM: &str = "lower-case letters, digits and '-', starting with a letter or digit";
    if s.is_empty() {
        return refuse(field, Why::Empty);
    }
    if s.len() > MAX_ID {
        return refuse(field, Why::TooLong(MAX_ID));
    }
    let ok = s
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-');
    if !ok || reserved(s) {
        return refuse(field, Why::Form(FORM));
    }
    Ok(())
}

/// Whether `s` is a plugin id: the folder name an installed plugin has.
pub fn is_id(s: &str) -> bool {
    id("", s).is_ok()
}

fn entry(field: &str, s: &str, kind: Kind) -> Result<(), Refusal> {
    const FORM: &str = "a plain file name: letters, digits, '.', '_' and '-', starting with a letter, digit or '_', not ending with '.'";
    if s.is_empty() {
        return refuse(field, Why::Empty);
    }
    if s.len() > MAX_ENTRY {
        return refuse(field, Why::TooLong(MAX_ENTRY));
    }
    let ok = s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && (s.as_bytes()[0].is_ascii_alphanumeric() || s.starts_with('_'))
        && !s.ends_with('.')
        && !s.eq_ignore_ascii_case("plugin.toml");
    if !ok || reserved(s) {
        return refuse(field, Why::Form(FORM));
    }
    if kind == Kind::Wasm && !s.ends_with(".wasm") {
        return refuse(field, Why::Form("a .wasm file for a WebAssembly plugin"));
    }
    Ok(())
}

fn extension(field: &str, s: &str) -> Result<(), Refusal> {
    if s.is_empty() {
        return refuse(field, Why::Empty);
    }
    if s.len() > MAX_EXTENSION {
        return refuse(field, Why::TooLong(MAX_EXTENSION));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return refuse(
            field,
            Why::Form("lower-case letters and digits, without the dot"),
        );
    }
    Ok(())
}

/// Whether `s` is an extension as a read may give it: lower case, without the dot.
pub fn is_extension(s: &str) -> bool {
    extension("", s).is_ok()
}

/// A number without leading zeros.
fn number(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 9
        && p.bytes().all(|b| b.is_ascii_digit())
        && (p.len() == 1 || !p.starts_with('0'))
}

/// `1.2.3`: three numbers without leading zeros.
fn version(field: &str, s: &str) -> Result<(), Refusal> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|p| number(p)) {
        return refuse(field, Why::Form("three numbers, as 1.2.3"));
    }
    Ok(())
}

/// `major.minor`, spoken by this Coxswain: before 1.0 the same minor, from 1.0 the same major and
/// a minor not newer than ours.
fn contract(field: &str, s: &str) -> Result<(u32, u32), Refusal> {
    let mut it = s.split('.');
    let num = |p: Option<&str>| p.filter(|p| number(p)).and_then(|p| p.parse::<u32>().ok());
    let (Some(major), Some(minor), None) = (num(it.next()), num(it.next()), it.next()) else {
        return refuse(field, Why::Form("two numbers, as 0.2"));
    };
    let speaks = if CONTRACT.0 == 0 {
        (major, minor) == CONTRACT
    } else {
        major == CONTRACT.0 && minor <= CONTRACT.1
    };
    if !speaks {
        return refuse(field, Why::Contract);
    }
    Ok((major, minor))
}

fn unique<'a>(field: &str, items: impl IntoIterator<Item = &'a str>) -> Result<(), Refusal> {
    let mut seen = std::collections::HashSet::new();
    for (i, s) in items.into_iter().enumerate() {
        if !seen.insert(s) {
            return refuse(format!("{field}[{i}]"), Why::Duplicate);
        }
    }
    Ok(())
}

fn at_most<T>(field: &str, v: &[T], max: usize) -> Result<(), Refusal> {
    if v.len() > max {
        refuse(field, Why::TooMany(max))
    } else {
        Ok(())
    }
}

/// TOML's message for the user, with nothing in it that could disguise it.
fn syntax(e: toml::de::Error) -> Refusal {
    let mut m: String = e
        .message()
        .chars()
        .map(|c| if disguising(c) { '\u{FFFD}' } else { c })
        .collect();
    if m.len() > 512 {
        let mut cut = 512;
        while !m.is_char_boundary(cut) {
            cut -= 1;
        }
        m.truncate(cut);
    }
    Refusal {
        field: String::new(),
        why: Why::Syntax(m),
    }
}

/// Parse and check a manifest; every rule above, or a refusal naming the field.
pub fn parse(bytes: &[u8]) -> Result<Manifest, Refusal> {
    if bytes.len() > MAX_BYTES {
        return refuse("", Why::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Refusal {
        field: String::new(),
        why: Why::NotUtf8,
    })?;
    let raw: RawFile = toml::from_str(text).map_err(syntax)?;
    let p = raw.plugin;

    id("plugin.id", &p.id)?;
    shown("plugin.name", &p.name)?;
    shown("plugin.publisher", &p.publisher)?;
    version("plugin.version", &p.version)?;
    let contract = contract("plugin.contract", &p.contract)?;
    entry("plugin.entry", &p.entry, p.kind)?;

    if let Some(systems) = &p.systems {
        if systems.is_empty() {
            return refuse("plugin.systems", Why::Empty);
        }
        for (i, s) in systems.iter().enumerate() {
            if !SYSTEMS.contains(&s.as_str()) {
                return refuse(format!("plugin.systems[{i}]"), Why::UnknownSystem);
            }
        }
        unique("plugin.systems", systems.iter().map(String::as_str))?;
    }
    let arch = match (p.kind, p.arch) {
        (Kind::Wasm, None) => Vec::new(),
        (Kind::Program, Some(a)) if !a.is_empty() => {
            for (i, s) in a.iter().enumerate() {
                if !ARCHES.contains(&s.as_str()) {
                    return refuse(format!("plugin.arch[{i}]"), Why::UnknownArch);
                }
            }
            unique("plugin.arch", a.iter().map(String::as_str))?;
            a
        }
        _ => return refuse("plugin.arch", Why::Arch),
    };
    if !(1..=MAX_CONTENT).contains(&p.content) {
        return refuse("plugin.content", Why::Form("a whole number from 1 to 1000000"));
    }
    let mut seen = std::collections::HashSet::new();
    for (i, perm) in p.permissions.iter().enumerate() {
        if !seen.insert(*perm) {
            return refuse(format!("plugin.permissions[{i}]"), Why::Duplicate);
        }
    }

    let kinds = match &p.kinds {
        None => vec![crate::preview::Kind::Blocks],
        Some(k) if k.is_empty() => return refuse("plugin.kinds", Why::Empty),
        Some(k) => {
            unique("plugin.kinds", k.iter().map(String::as_str))?;
            let mut kinds = Vec::with_capacity(k.len());
            for (i, s) in k.iter().enumerate() {
                kinds.push(match s.as_str() {
                    "blocks" => crate::preview::Kind::Blocks,
                    "web" => crate::preview::Kind::Web,
                    _ => return refuse(format!("plugin.kinds[{i}]"), Why::Form("\"blocks\" or \"web\"")),
                });
            }
            kinds
        }
    };

    if raw.reads.is_empty() {
        return refuse("reads", Why::Empty);
    }
    at_most("reads", &raw.reads, MAX_READS)?;
    let mut reads: Vec<Read> = Vec::with_capacity(raw.reads.len());
    for (r, read) in raw.reads.into_iter().enumerate() {
        let at = |f: &str| format!("reads[{r}].{f}");
        id(&at("id"), &read.id)?;
        if reads.iter().any(|seen| seen.id == read.id) {
            return refuse(at("id"), Why::Duplicate);
        }
        shown(&at("name"), &read.name)?;
        if read.extensions.is_empty() && read.magic.is_empty() {
            return refuse(
                at("extensions"),
                Why::Form("given, or magic bytes, or both"),
            );
        }
        at_most(&at("extensions"), &read.extensions, MAX_EXTENSIONS)?;
        for (i, e) in read.extensions.iter().enumerate() {
            extension(&format!("{}[{i}]", at("extensions")), e)?;
        }
        unique(
            &at("extensions"),
            read.extensions.iter().map(String::as_str),
        )?;

        at_most(&at("magic"), &read.magic, MAX_MAGIC)?;
        let mut magic = Vec::with_capacity(read.magic.len());
        for (i, m) in read.magic.iter().enumerate() {
            let field = format!("{}[{i}]", at("magic"));
            if m.offset > MAX_MAGIC_OFFSET {
                return refuse(format!("{field}.offset"), Why::Form("at most 4096"));
            }
            let hex = m.bytes.as_bytes();
            let digit = |b: u8| (b as char).to_digit(16);
            if hex.is_empty()
                || hex.len() % 2 != 0
                || hex.len() > 2 * MAX_MAGIC_BYTES
                || !hex.iter().all(|b| b.is_ascii_hexdigit())
            {
                return refuse(
                    format!("{field}.bytes"),
                    Why::Form("1 to 64 bytes in hexadecimal, as \"89504e47\""),
                );
            }
            let bytes = hex
                .chunks(2)
                .map(|c| (digit(c[0]).unwrap() * 16 + digit(c[1]).unwrap()) as u8)
                .collect();
            magic.push(Magic {
                offset: m.offset,
                bytes,
            });
        }

        at_most(&at("companions"), &read.companions, MAX_COMPANIONS)?;
        let mut companions = Vec::with_capacity(read.companions.len());
        for (i, c) in read.companions.iter().enumerate() {
            let field = format!("{}[{i}]", at("companions"));
            let Some(ext) = c.strip_prefix("*.") else {
                return refuse(
                    field,
                    Why::Form("*.ext: the file's own name with another extension"),
                );
            };
            extension(&field, ext)?;
            companions.push(ext.to_string());
        }
        unique(&at("companions"), companions.iter().map(String::as_str))?;
        // Without an extension, magic bytes alone pick the files: too few would claim most of them.
        if read.extensions.is_empty() && !magic.iter().all(|m| m.bytes.len() >= MIN_MAGIC_ALONE) {
            return refuse(
                at("magic"),
                Why::Form("at least 4 bytes in every entry when no extension is given"),
            );
        }
        // Two reads of one extension are told apart only by their magic bytes.
        for (i, e) in read.extensions.iter().enumerate() {
            if reads.iter().any(|o| {
                o.extensions.contains(e)
                    && (o.magic.is_empty() || magic.is_empty() || o.magic == magic)
            }) {
                return refuse(format!("{}[{i}]", at("extensions")), Why::Duplicate);
            }
        }
        reads.push(Read {
            id: read.id,
            name: read.name,
            extensions: read.extensions,
            magic,
            companions,
        });
    }

    Ok(Manifest {
        id: p.id,
        name: p.name,
        publisher: p.publisher,
        version: p.version,
        contract,
        kind: p.kind,
        entry: p.entry,
        systems: p.systems,
        arch,
        permissions: p.permissions,
        reads,
        content: p.content,
        kinds,
        edits: p.edits,
    })
}

impl Manifest {
    /// Whether the plugin names this system and, for a program, this architecture (#863
    /// decision 16).
    pub fn runs_here(&self) -> bool {
        self.systems
            .as_ref()
            .is_none_or(|s| s.iter().any(|s| s == std::env::consts::OS))
            && (self.kind == Kind::Wasm || self.arch.iter().any(|a| a == std::env::consts::ARCH))
    }
}

/// How many bytes of a file's start `Read::matches` may look at: every magic lies inside them.
pub const HEAD: usize = MAX_MAGIC_OFFSET as usize + MAX_MAGIC_BYTES;

impl Read {
    /// Whether a file of this name, starting with `head` (its first `HEAD` bytes, or all of a
    /// shorter file), is one this read takes.
    pub fn matches(&self, name: &str, head: &[u8]) -> bool {
        // As the panels see it: `.foo` has no extension, `a.` an empty one.
        let ext = std::path::Path::new(name)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        (self.extensions.is_empty() || self.extensions.contains(&ext))
            && (self.magic.is_empty()
                || self.magic.iter().any(|m| {
                    head.get(m.offset as usize..)
                        .is_some_and(|h| h.starts_with(&m.bytes))
                }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WASM: &str = r#"
[plugin]
id = "foo-reader"
name = "Foo reader"
publisher = "Example Ltd"
version = "1.2.0"
contract = "0.2"
kind = "wasm"
entry = "foo.wasm"
permissions = ["cache"]

[[reads]]
id = "foo"
name = "Foo drawings"
extensions = ["foo", "foox"]
magic = [{ offset = 0, bytes = "464f4f21" }]
companions = ["*.fooidx"]

[[reads]]
id = "bar"
name = "Bar tables"
magic = [{ offset = 128, bytes = "42415221" }]
"#;

    #[test]
    fn content_is_one_unless_given_and_never_zero() {
        assert_eq!(parse(WASM.as_bytes()).unwrap().content, 1);
        let with = |c: &str| parse(WASM.replace("kind = \"wasm\"", &format!("kind = \"wasm\"\ncontent = {c}")).as_bytes());
        assert_eq!(with("3").unwrap().content, 3);
        assert_eq!(with("0").unwrap_err().field, "plugin.content");
        assert!(with("1000001").is_err() && with("\"2\"").is_err());
    }

    #[test]
    fn kinds_are_blocks_unless_given_and_edits_are_off_unless_said() {
        use crate::preview::Kind as V;
        let m = parse(WASM.as_bytes()).unwrap();
        assert_eq!((m.kinds.clone(), m.edits, m.desktop_only()), (vec![V::Blocks], false, false));
        let with = |extra: &str| parse(WASM.replace("kind = \"wasm\"", &format!("kind = \"wasm\"\n{extra}")).as_bytes());
        let web = with("kinds = [\"web\"]\nedits = true").unwrap();
        assert_eq!((web.kinds.clone(), web.edits, web.desktop_only()), (vec![V::Web], true, true));
        assert_eq!(with("kinds = [\"web\", \"blocks\"]").unwrap().kinds, vec![V::Web, V::Blocks]);
        assert_eq!(with("kinds = []").unwrap_err().field, "plugin.kinds");
        assert_eq!(with("kinds = [\"blocks\", \"blocks\"]").unwrap_err().field, "plugin.kinds[1]");
        assert_eq!(with("kinds = [\"terminal\"]").unwrap_err().field, "plugin.kinds[0]");
        assert!(with("edits = \"yes\"").is_err());
    }

    #[test]
    fn a_read_matches_by_extension_and_magic() {
        let m = parse(WASM.as_bytes()).unwrap();
        let (foo, bar) = (&m.reads[0], &m.reads[1]);
        assert!(foo.matches("a.FOO", b"FOO!rest"));
        assert!(!foo.matches("a.foo", b"BAR!"));
        assert!(!foo.matches("a.txt", b"FOO!"));
        assert!(!foo.matches("foo", b"FOO!"));
        assert!(!foo.matches(".foo", b"FOO!") && !foo.matches("a.", b"FOO!"));
        let mut head = vec![0; 128];
        head.extend_from_slice(b"BAR!");
        assert!(bar.matches("any.name", &head));
        assert!(!bar.matches("any.name", &head[..130]));
    }

    const PROGRAM: &str = r#"
[plugin]
id = "j-reader"
name = "J reader"
publisher = "Someone"
version = "0.0.1"
contract = "0.2"
kind = "program"
entry = "j-reader.exe"
systems = ["windows", "linux"]
arch = ["x86_64", "aarch64"]

[[reads]]
id = "j"
name = "J files"
extensions = ["j"]
"#;

    #[test]
    fn a_webassembly_manifest_reads_whole() {
        let m = parse(WASM.as_bytes()).unwrap();
        assert_eq!(
            (m.id.as_str(), m.kind, m.contract),
            ("foo-reader", Kind::Wasm, (0, 2))
        );
        assert_eq!(m.systems, None);
        assert!(m.arch.is_empty());
        assert_eq!(m.permissions, vec![Permission::Cache]);
        assert_eq!(m.reads.len(), 2);
        assert_eq!(
            m.reads[0].magic,
            vec![Magic {
                offset: 0,
                bytes: b"FOO!".to_vec()
            }]
        );
        assert_eq!(m.reads[0].companions, vec!["fooidx"]);
        assert!(m.runs_here());
    }

    #[test]
    fn a_program_manifest_names_its_systems_and_arches() {
        let m = parse(PROGRAM.as_bytes()).unwrap();
        assert_eq!(m.kind, Kind::Program);
        assert_eq!(
            m.systems.as_deref(),
            Some(&["windows".to_string(), "linux".to_string()][..])
        );
        assert_eq!(m.arch, vec!["x86_64", "aarch64"]);
        let here = (std::env::consts::OS == "windows" || std::env::consts::OS == "linux")
            && (std::env::consts::ARCH == "x86_64" || std::env::consts::ARCH == "aarch64");
        assert_eq!(m.runs_here(), here);
    }

    #[test]
    fn a_webassembly_plugin_may_narrow_its_systems() {
        let other = if std::env::consts::OS == "freebsd" {
            "linux"
        } else {
            "freebsd"
        };
        let m = parse(
            WASM.replace(
                "kind = \"wasm\"",
                &format!("kind = \"wasm\"\nsystems = [\"{other}\"]"),
            )
            .as_bytes(),
        )
        .unwrap();
        assert!(!m.runs_here());
    }

    /// `from` with its first `line` replaced by `with`.
    fn changed(from: &str, line: &str, with: &str) -> String {
        assert!(from.contains(line), "{line}");
        from.replacen(line, with, 1)
    }

    fn refused(text: &str) -> Refusal {
        match parse(text.as_bytes()) {
            Ok(m) => panic!("accepted: {m:?}\n{text}"),
            Err(r) => r,
        }
    }

    #[test]
    fn each_rule_refuses_and_names_its_field() {
        let id = "id = \"foo-reader\"";
        let name = "name = \"Foo reader\"";
        let entry = "entry = \"foo.wasm\"";
        let read_name = "name = \"Foo drawings\"";
        const ID: &str = "lower-case letters";
        const ENTRY: &str = "a plain file name";
        const VERSION: &str = "three numbers";
        const EXT: &str = "lower-case letters and digits";
        const HEX: &str = "hexadecimal";
        const COMPANION: &str = "*.ext";
        let cases: Vec<(String, &str, Why)> = vec![
            (changed(WASM, id, "id = \"\""), "plugin.id", Why::Empty),
            (
                changed(WASM, id, "id = \"../etc\""),
                "plugin.id",
                Why::Form(ID),
            ),
            (
                changed(WASM, id, "id = \"Foo\""),
                "plugin.id",
                Why::Form(ID),
            ),
            (
                changed(WASM, id, "id = \"-foo\""),
                "plugin.id",
                Why::Form(ID),
            ),
            (
                changed(WASM, id, "id = \"foo-\""),
                "plugin.id",
                Why::Form(ID),
            ),
            (
                changed(WASM, id, "id = \"con\""),
                "plugin.id",
                Why::Form(ID),
            ),
            (
                changed(WASM, id, "id = \"lpt1\""),
                "plugin.id",
                Why::Form(ID),
            ),
            (
                changed(WASM, id, &format!("id = \"{}\"", "a".repeat(65))),
                "plugin.id",
                Why::TooLong(MAX_ID),
            ),
            (
                changed(WASM, name, "name = \"Foo\u{202E}redaer\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo\u{200B}reader\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo\\u0007\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo\\nreader\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \" Foo\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo \""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo  reader\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo\u{00A0}reader\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo\u{3000}reader\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"\u{2800}\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo\u{FFFC}\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"Foo\u{1D173}\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"\u{0338}Foo\""),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(
                    WASM,
                    name,
                    &format!("name = \"Fo{}o\"", "\u{0301}".repeat(5)),
                ),
                "plugin.name",
                Why::Disguised,
            ),
            (
                changed(WASM, name, "name = \"\""),
                "plugin.name",
                Why::Empty,
            ),
            (
                changed(WASM, name, &format!("name = \"{}\"", "é".repeat(65))),
                "plugin.name",
                Why::TooLong(MAX_SHOWN),
            ),
            (
                changed(
                    WASM,
                    "publisher = \"Example Ltd\"",
                    "publisher = \"Example\u{2066}Ltd\"",
                ),
                "plugin.publisher",
                Why::Disguised,
            ),
            (
                changed(
                    WASM,
                    "publisher = \"Example Ltd\"",
                    "publisher = \"Example Ltd \u{F023}\"",
                ),
                "plugin.publisher",
                Why::Disguised,
            ),
            (
                changed(WASM, "version = \"1.2.0\"", "version = \"1.2\""),
                "plugin.version",
                Why::Form(VERSION),
            ),
            (
                changed(WASM, "version = \"1.2.0\"", "version = \"01.2.0\""),
                "plugin.version",
                Why::Form(VERSION),
            ),
            (
                changed(WASM, "version = \"1.2.0\"", "version = \"1.2.0-beta\""),
                "plugin.version",
                Why::Form(VERSION),
            ),
            (
                changed(WASM, "contract = \"0.2\"", "contract = \"0.1\""),
                "plugin.contract",
                Why::Contract,
            ),
            (
                changed(WASM, "contract = \"0.2\"", "contract = \"1.0\""),
                "plugin.contract",
                Why::Contract,
            ),
            (
                changed(WASM, "contract = \"0.2\"", "contract = \"0.1.0\""),
                "plugin.contract",
                Why::Form("two numbers"),
            ),
            (
                changed(WASM, "contract = \"0.2\"", "contract = \"00.01\""),
                "plugin.contract",
                Why::Form("two numbers"),
            ),
            (
                changed(WASM, entry, "entry = \"../foo.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"sub/foo.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"sub\\\\foo.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \".foo.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"-rf.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"/foo.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"C:foo.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"nul.wasm\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"foo.wasm.\""),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"foo.exe\""),
                "plugin.entry",
                Why::Form("a .wasm file"),
            ),
            (
                changed(
                    PROGRAM,
                    "entry = \"j-reader.exe\"",
                    "entry = \"PLUGIN.toml\"",
                ),
                "plugin.entry",
                Why::Form(ENTRY),
            ),
            (
                changed(WASM, entry, "entry = \"foo.wasm\"\nsystems = []"),
                "plugin.systems",
                Why::Empty,
            ),
            (
                changed(WASM, entry, "entry = \"foo.wasm\"\nsystems = [\"plan9\"]"),
                "plugin.systems[0]",
                Why::UnknownSystem,
            ),
            (
                changed(
                    WASM,
                    entry,
                    "entry = \"foo.wasm\"\nsystems = [\"linux\", \"linux\"]",
                ),
                "plugin.systems[1]",
                Why::Duplicate,
            ),
            (
                changed(WASM, entry, "entry = \"foo.wasm\"\narch = [\"x86_64\"]"),
                "plugin.arch",
                Why::Arch,
            ),
            (
                changed(PROGRAM, "arch = [\"x86_64\", \"aarch64\"]", ""),
                "plugin.arch",
                Why::Arch,
            ),
            (
                changed(PROGRAM, "arch = [\"x86_64\", \"aarch64\"]", "arch = []"),
                "plugin.arch",
                Why::Arch,
            ),
            (
                changed(
                    PROGRAM,
                    "arch = [\"x86_64\", \"aarch64\"]",
                    "arch = [\"vax\"]",
                ),
                "plugin.arch[0]",
                Why::UnknownArch,
            ),
            (
                changed(
                    PROGRAM,
                    "arch = [\"x86_64\", \"aarch64\"]",
                    "arch = [\"x86_64\", \"x86_64\"]",
                ),
                "plugin.arch[1]",
                Why::Duplicate,
            ),
            (
                changed(
                    WASM,
                    "permissions = [\"cache\"]",
                    "permissions = [\"cache\", \"cache\"]",
                ),
                "plugin.permissions[1]",
                Why::Duplicate,
            ),
            (
                changed(WASM, "id = \"foo\"", "id = \"Foo\""),
                "reads[0].id",
                Why::Form(ID),
            ),
            (
                changed(WASM, read_name, "name = \"Foo\u{202E}drawings\""),
                "reads[0].name",
                Why::Disguised,
            ),
            (
                changed(
                    WASM,
                    "extensions = [\"foo\", \"foox\"]",
                    "extensions = [\"FOO\"]",
                ),
                "reads[0].extensions[0]",
                Why::Form(EXT),
            ),
            (
                changed(
                    WASM,
                    "extensions = [\"foo\", \"foox\"]",
                    "extensions = [\".foo\"]",
                ),
                "reads[0].extensions[0]",
                Why::Form(EXT),
            ),
            (
                changed(
                    WASM,
                    "extensions = [\"foo\", \"foox\"]",
                    "extensions = [\"foo\", \"foo\"]",
                ),
                "reads[0].extensions[1]",
                Why::Duplicate,
            ),
            (
                changed(
                    WASM,
                    "extensions = [\"foo\", \"foox\"]",
                    "extensions = [\"abcdefghijklmnopq\"]",
                ),
                "reads[0].extensions[0]",
                Why::TooLong(MAX_EXTENSION),
            ),
            (
                changed(WASM, "magic = [{ offset = 128, bytes = \"42415221\" }]", ""),
                "reads[1].extensions",
                Why::Form("given, or magic"),
            ),
            (
                changed(WASM, "bytes = \"42415221\"", "bytes = \"424152\""),
                "reads[1].magic",
                Why::Form("at least 4 bytes"),
            ),
            (
                changed(
                    WASM,
                    "bytes = \"42415221\" }]",
                    "bytes = \"42415221\" }, { offset = 0, bytes = \"00\" }]",
                ),
                "reads[1].magic",
                Why::Form("at least 4 bytes"),
            ),
            (
                changed(
                    WASM,
                    "magic = [{ offset = 128, bytes = \"42415221\" }]",
                    "extensions = [\"foo\"]\nmagic = [{ offset = 0, bytes = \"464f4f21\" }]",
                ),
                "reads[1].extensions[0]",
                Why::Duplicate,
            ),
            (
                changed(
                    WASM,
                    "magic = [{ offset = 128, bytes = \"42415221\" }]",
                    "extensions = [\"foox\"]",
                ),
                "reads[1].extensions[0]",
                Why::Duplicate,
            ),
            (
                changed(WASM, "offset = 128", "offset = 4097"),
                "reads[1].magic[0].offset",
                Why::Form("at most 4096"),
            ),
            (
                changed(WASM, "bytes = \"42415221\"", "bytes = \"42415\""),
                "reads[1].magic[0].bytes",
                Why::Form(HEX),
            ),
            (
                changed(WASM, "bytes = \"42415221\"", "bytes = \"\""),
                "reads[1].magic[0].bytes",
                Why::Form(HEX),
            ),
            (
                changed(WASM, "bytes = \"42415221\"", "bytes = \"zz\""),
                "reads[1].magic[0].bytes",
                Why::Form(HEX),
            ),
            (
                changed(
                    WASM,
                    "bytes = \"42415221\"",
                    &format!("bytes = \"{}\"", "00".repeat(65)),
                ),
                "reads[1].magic[0].bytes",
                Why::Form(HEX),
            ),
            (
                changed(
                    WASM,
                    "companions = [\"*.fooidx\"]",
                    "companions = [\"../*.fooidx\"]",
                ),
                "reads[0].companions[0]",
                Why::Form(COMPANION),
            ),
            (
                changed(
                    WASM,
                    "companions = [\"*.fooidx\"]",
                    "companions = [\"*.foo/x\"]",
                ),
                "reads[0].companions[0]",
                Why::Form(EXT),
            ),
            (
                changed(WASM, "companions = [\"*.fooidx\"]", "companions = [\"*\"]"),
                "reads[0].companions[0]",
                Why::Form(COMPANION),
            ),
            (
                changed(
                    WASM,
                    "companions = [\"*.fooidx\"]",
                    "companions = [\"*.a\", \"*.a\"]",
                ),
                "reads[0].companions[1]",
                Why::Duplicate,
            ),
            (
                changed(WASM, "id = \"bar\"", "id = \"foo\""),
                "reads[1].id",
                Why::Duplicate,
            ),
        ];
        for (text, field, why) in cases {
            let r = refused(&text);
            assert_eq!(r.field, field, "{r}\n{text}");
            match (&r.why, &why) {
                (Why::Form(got), Why::Form(want)) => {
                    assert!(got.contains(want), "{r}: wanted {want:?}\n{text}")
                }
                _ => assert_eq!(r.why, why, "{r}\n{text}"),
            }
            assert!(!r.to_string().is_empty());
        }
    }

    #[test]
    fn the_edges_of_each_limit_are_accepted() {
        let at_most = changed(
            WASM,
            "id = \"foo-reader\"",
            &format!("id = \"{}\"", "a".repeat(MAX_ID)),
        );
        let at_most = changed(
            &at_most,
            "name = \"Foo reader\"",
            &format!("name = \"{}\"", "a".repeat(MAX_SHOWN)),
        );
        let at_most = changed(&at_most, "offset = 128", "offset = 4096");
        let at_most = changed(
            &at_most,
            "companions = [\"*.fooidx\"]",
            "companions = [\"*.fooidx\"]\nmagic = [{ offset = 0, bytes = \"00\" }]",
        );
        let at_most = at_most.replacen("magic = [{ offset = 0, bytes = \"464f4f21\" }]\n", "", 1);
        let at_most = at_most
            + &(2..MAX_READS)
                .map(|i| {
                    format!("[[reads]]\nid = \"r{i}\"\nname = \"R\"\nextensions = [\"r{i}\"]\n")
                })
                .collect::<String>();
        let m = parse(at_most.as_bytes()).unwrap_or_else(|r| panic!("{r}"));
        assert_eq!(m.reads.len(), MAX_READS);
        // A short magic is fine beside an extension; spaces and accents inside a name too.
        let m = parse(
            changed(
                WASM,
                "name = \"Foo reader\"",
                "name = \"Fôó reader for ünïcode\"",
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(m.name, "Fôó reader for ünïcode");
        // Exactly the size limit is still read.
        let full = format!("{WASM}#{}", "x".repeat(MAX_BYTES - WASM.len() - 1));
        assert_eq!(full.len(), MAX_BYTES);
        assert!(parse(full.as_bytes()).is_ok());
    }

    #[test]
    fn the_contract_constant_is_the_wit_packages_version() {
        let wit = include_str!("../../wit/preview.wit");
        assert!(wit.contains(&format!(
            "package coxswain:preview@{}.{}.",
            CONTRACT.0, CONTRACT.1
        )));
    }

    #[test]
    fn what_toml_cannot_take_is_refused_whole() {
        for text in [
            changed(
                WASM,
                "permissions = [\"cache\"]",
                "permissions = [\"network\"]",
            ),
            changed(WASM, "kind = \"wasm\"", "kind = \"dll\""),
            changed(WASM, "kind = \"wasm\"", ""),
            changed(
                WASM,
                "entry = \"foo.wasm\"",
                "entry = \"foo.wasm\"\nsigned = true",
            ),
            changed(
                WASM,
                "companions = [\"*.fooidx\"]",
                "companions = [\"*.fooidx\"]\nicon = \"x.png\"",
            ),
            changed(WASM, "offset = 0", "offset = -1"),
            format!("{WASM}\n[extra]\nx = 1\n"),
            WASM.replace("[[reads]]", "[[read]]"),
            "[plugin]\n".into(),
            String::new(),
        ] {
            let r = refused(&text);
            assert!(matches!(r.why, Why::Syntax(_)), "{r:?}\n{text}");
        }
        let empty = "reads = []\n".to_string() + WASM.split("[[reads]]").next().unwrap();
        assert_eq!(refused(&empty).field, "reads");
        let many = WASM.to_string()
            + &(0..32)
                .map(|i| {
                    format!("[[reads]]\nid = \"r{i}\"\nname = \"R\"\nextensions = [\"r{i}\"]\n")
                })
                .collect::<String>();
        assert_eq!(refused(&many).why, Why::TooMany(MAX_READS));
    }

    #[test]
    fn a_large_or_broken_file_is_refused_before_parsing() {
        let big = format!("{WASM}#{}", "x".repeat(MAX_BYTES));
        assert_eq!(refused(&big).why, Why::TooLarge);
        assert_eq!(
            parse(b"[plugin]\nid = \"\xff\"").unwrap_err().why,
            Why::NotUtf8
        );
    }

    #[test]
    fn a_syntax_message_cannot_carry_disguising_characters() {
        let text = changed(
            WASM,
            "entry = \"foo.wasm\"",
            "entry = \"foo.wasm\"\n\"evil\u{202E}\" = 1",
        );
        let Why::Syntax(m) = refused(&text).why else {
            panic!()
        };
        assert!(
            m.contains("evil\u{FFFD}") && !m.chars().any(disguising),
            "{m:?}"
        );
    }

    /// What the parser accepts, checked again here without its own helpers.
    fn assert_sane(m: &Manifest) {
        let device = |s: &str| {
            let stem = s.split('.').next().unwrap().to_ascii_lowercase();
            ["con", "prn", "aux", "nul"].contains(&stem.as_str())
                || (stem.len() == 4
                    && (stem.starts_with("com") || stem.starts_with("lpt"))
                    && stem.as_bytes()[3].is_ascii_digit())
        };
        let plain_id = |s: &str| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !s.starts_with('-')
                && !s.ends_with('-')
                && !device(s)
        };
        assert!(plain_id(&m.id), "{:?}", m.id);
        let e = &m.entry;
        assert!(
            !e.is_empty()
                && e.len() <= 128
                && e.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && (e.as_bytes()[0].is_ascii_alphanumeric() || e.starts_with('_'))
                && !e.ends_with('.')
                && !device(e)
                && !e.eq_ignore_ascii_case("plugin.toml")
                && (m.kind == Kind::Program || e.ends_with(".wasm")),
            "{e:?}"
        );
        let hidden = |c: char| {
            c.is_control()
                || (c.is_whitespace() && c != ' ')
                || matches!(c as u32, 0xAD | 0x34F | 0x61C | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0x2800 | 0xFEFF | 0xFFFC | 0xE000..=0xF8FF | 0xE0000..=0x10FFFF)
        };
        for s in std::iter::once(&m.name)
            .chain([&m.publisher])
            .chain(m.reads.iter().map(|r| &r.name))
        {
            assert!(
                !s.is_empty()
                    && s.len() <= 128
                    && !s.chars().any(hidden)
                    && !s.starts_with(' ')
                    && !s.ends_with(' ')
                    && !s.contains("  "),
                "{s:?}"
            );
        }
        let parts: Vec<&str> = m.version.split('.').collect();
        assert!(
            parts.len() == 3
                && parts.iter().all(|p| !p.is_empty()
                    && p.bytes().all(|b| b.is_ascii_digit())
                    && (p.len() == 1 || !p.starts_with('0'))),
            "{:?}",
            m.version
        );
        assert_eq!(m.contract, CONTRACT);
        if let Some(s) = &m.systems {
            assert!(!s.is_empty() && s.iter().all(|s| SYSTEMS.contains(&s.as_str())));
            assert_eq!(
                s.iter().collect::<std::collections::HashSet<_>>().len(),
                s.len()
            );
        }
        assert!((1..=32).contains(&m.reads.len()));
        assert_eq!(
            m.reads
                .iter()
                .map(|r| &r.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            m.reads.len()
        );
        for r in &m.reads {
            assert!(plain_id(&r.id));
            assert!(!r.extensions.is_empty() || r.magic.iter().any(|g| g.bytes.len() >= 4));
            for e in r.extensions.iter().chain(&r.companions) {
                assert!(
                    !e.is_empty()
                        && e.len() <= 16
                        && e.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
                    "{e:?}"
                );
            }
            for g in &r.magic {
                assert!(g.offset <= 4096 && (1..=64).contains(&g.bytes.len()));
            }
        }
        assert_eq!(m.kind == Kind::Wasm, m.arch.is_empty());
    }

    /// Fuzz-like: byte flips, cuts, copies and hostile pieces put into valid manifests, from a
    /// fixed seed. The parser never panics, and what it accepts is sane.
    #[test]
    fn mutated_manifests_never_panic_and_what_passes_is_sane() {
        const PIECES: &[&str] = &[
            "\"",
            "'",
            "=",
            "[",
            "]",
            "[[reads]]",
            "\n",
            "\\",
            "\\u202E",
            "\u{202E}",
            "\u{200B}",
            "..",
            "/",
            "\\\\",
            "*.",
            "-",
            "con",
            "{",
            "}",
            ",",
            "#",
            "\"\"\"",
            "0x",
            "1e9",
            "inf",
            "\u{0}",
            "é",
            "\r\n",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let (mut accepted, mut refused) = (0, 0);
        for round in 0..20_000 {
            let mut b = if round % 2 == 0 { WASM } else { PROGRAM }
                .as_bytes()
                .to_vec();
            for _ in 0..1 + next(4) {
                let at = next(b.len() + 1);
                match next(4) {
                    0 if !b.is_empty() => {
                        let i = at.min(b.len() - 1);
                        b[i] = next(256) as u8;
                    }
                    1 => {
                        let end = (at + next(16)).min(b.len());
                        b.drain(at..end);
                    }
                    2 => {
                        let end = (at + next(64)).min(b.len());
                        let copy = b[at..end].to_vec();
                        let to = next(b.len() + 1);
                        b.splice(to..to, copy);
                    }
                    _ => {
                        let piece = PIECES[next(PIECES.len())].as_bytes();
                        b.splice(at..at, piece.iter().copied());
                    }
                }
            }
            match parse(&b) {
                Ok(m) => {
                    assert_sane(&m);
                    accepted += 1;
                }
                Err(r) => {
                    assert!(!r.to_string().is_empty());
                    refused += 1;
                }
            }
        }
        // Both ways taken: the mutations are neither all harmless nor all fatal.
        assert!(
            accepted > 100 && refused > 100,
            "{accepted} accepted, {refused} refused"
        );
    }
}
