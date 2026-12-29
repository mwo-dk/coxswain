//! Pictures and media on the preview blocks (#1356; `docs/plugins/interactive.md`, rows 12, 13,
//! 16, 17 and 24): pictures, old pictures, fonts, tracker music and GPX maps.
//!
//! - A picture the apps decode (PNG, JPEG, GIF, WebP, AVIF, BMP, ICO, SVG) is a `picture` of the
//!   file itself: the desktop app shows the file as its panels do, the terminal app decodes it
//!   (within its own caps) and draws it with kitty's or sixel pictures, else in half blocks.
//! - An old picture (`pictures`: TIFF, TGA, Photoshop, JPEG XL, …), and in the terminal app a
//!   picture larger than it decodes itself, is decoded here once, within `pictures`' caps (256 MB
//!   read, 64 megapixels), made no larger than [`SIDE`] pixels a side as the old preview's PNG
//!   was, and given as PNG tiles of [`TILE`] pixels, each level half the last. A TIFF's pages are
//!   a `pager`, a page decoded when it is shown.
//! - A font is a `media` block: the desktop app shows its sample, the terminal app what it is.
//! - Tracker music: its facts and a table of its samples' names (`music`, 64 MB read at most).
//! - A GPX file: its map, drawn here as SVG (`geo::gpx_map`, 64 MB read, 400,000 points), kept
//!   in the preview cache and handed in as file 1, shown as a picture of that file.
//!
//! The desktop app shows each file's facts under every preview itself; the terminal app gets
//! them as a `fields` block. Video, audio and the pictures a program makes (ffmpeg, ImageMagick,
//! GDAL, KiCad, OpenSCAD, calibre) stay on the old previews until their converter is in core.

use std::io::Read as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use image::{DynamicImage, RgbaImage};

use super::{
    App, Arena, Block, Count, Error, Event, Files, Got, Kind, Next, Offer, PictureSource, Preview,
    Source, Step, Target, Want,
};
use crate::t;

/// The most pixels a side of a picture made here: the old preview's PNG (`old_picture`, 2048).
pub const SIDE: u32 = 2048;
/// The side of a tile.
pub const TILE: u32 = 512;
/// The largest picture file the terminal app decodes itself (its `blocks::PICTURE_BYTES`):
/// larger, the picture is made here.
const TERMINAL_DECODES: u64 = 64 * 1024 * 1024;
/// The largest side and the most pixels the terminal app decodes itself (`blocks::PICTURE_SIDE`,
/// `PICTURE_PIXELS`).
const TERMINAL_SIDE: u32 = 16_384;
const TERMINAL_PIXELS: u64 = 64 * 1024 * 1024;
/// The most tracker samples listed (`music` keeps at most 256 names).
const MOST_NAMES: u64 = 256;

/// Block ids. A page's picture is numbered from `PAGE`: unique in the session.
const ROOT: u32 = 1;
const FIELDS: u32 = 2;
const PICTURE: u32 = 3;
const PAGER: u32 = 4;
const MEDIA: u32 = 5;
const SAMPLES: u32 = 6;
const NOTE: u32 = 7;
const SPLIT: u32 = 8;
const OTHER: u32 = 9;
/// The most bytes of a file read for its source in the terminal app (a GPX file's own cap).
const MOST_SOURCE: u64 = 64 * 1024 * 1024;
const PAGE: u32 = 0x1000_0000;
/// The most pages a pager turns (`pictures` counts at most 1,000).
const MOST_PAGES: u64 = 0x0fff_ffff;

/// The kinds this session shows (`viewers::detect_any`).
pub const KINDS: &[&str] = &["image", "picture", "font", "tracker", "gpx"];

/// What the session shows.
enum Shown {
    /// A picture the app decodes from the file, whole.
    File { mime: &'static str, width: u32, height: u32 },
    /// A picture made here, page `page` of `pages`; the page decoded and made small, or why not.
    Made { pages: u64, page: u64, image: Result<RgbaImage, String> },
    Font { mime: &'static str },
    Tracker { names: Vec<String> },
    /// A GPX map: its SVG is file 1.
    #[cfg_attr(not(feature = "geodata"), allow(dead_code))]
    Map,
}

/// What the terminal app showed of the file before, beside the picture: its bytes in hex, or
/// its text (an SVG, a GPX file): the line starts in `text`.
enum Other {
    Bytes,
    Source { text: String, starts: Vec<usize> },
}

/// What `fetch` got ready.
enum Ready {
    Lines(Range<u64>),
    Nothing,
    Tile(Vec<u8>),
    Rows(Range<u64>),
    Page(u64),
}

/// One picture or media file open for its preview.
pub struct Media {
    files: Files,
    name: String,
    shown: Shown,
    /// The terminal app's facts (the desktop app shows its own under the preview).
    facts: Vec<(String, String)>,
    other: Option<Other>,
    /// Levels made smaller than the page's image, kept while the page is shown.
    levels: Vec<RgbaImage>,
    got: Ready,
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media").field("name", &self.name).finish_non_exhaustive()
    }
}

/// The file's ending, in small letters.
fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// The media type of a picture the apps decode, by its ending.
fn picture_mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

fn font_mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

/// Whether `kind` of the file at `path` opens this session: its module is on and the file is on
/// the disk (a file inside an archive keeps its old preview).
pub fn takes(kind: &str, path: &Path) -> bool {
    KINDS.contains(&kind) && crate::modules::off_for(kind).is_none() && path.is_file()
}

/// The size of a picture in pixels from its header only; zero for a kind not read here (SVG,
/// AVIF, ICO).
fn dimensions(path: &Path) -> (u32, u32) {
    std::panic::catch_unwind(|| dimensions_in(path)).unwrap_or((0, 0))
}

fn dimensions_in(path: &Path) -> (u32, u32) {
    image::ImageReader::open(path)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| r.into_dimensions().ok())
        .unwrap_or((0, 0))
}

/// A picture the `image` crate reads, decoded here within `pictures`' caps: 256 MB read, 64
/// megapixels, no panic.
fn decode_large(path: &Path) -> Result<RgbaImage, String> {
    let mut bytes = vec![];
    std::fs::File::open(path)
        .and_then(|f| f.take(crate::pictures::MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > crate::pictures::MAX_FILE {
        return Err(t!("pictures.file_too_large", "size" => format!("{} MB", crate::pictures::MAX_FILE >> 20)));
    }
    crate::pictures::decode_bytes(&bytes)
}

/// `image` made no larger than [`SIDE`] a side, as the old preview's PNG was.
fn fit(image: RgbaImage, side: u32) -> RgbaImage {
    if image.width().max(image.height()) > side {
        DynamicImage::ImageRgba8(image).thumbnail(side, side).to_rgba8()
    } else {
        image
    }
}

/// Page `page` of an old picture, decoded and made small; how many pages it has.
fn old_page(path: &Path, page: u64, work: &crate::work::Work) -> (u64, Result<RgbaImage, String>) {
    work.made(1);
    match crate::pictures::decode(path, page as usize) {
        Ok(p) => (p.pages.max(1) as u64, Ok(fit(p.image, SIDE))),
        Err(e) => (1, Err(e)),
    }
}

#[cfg(feature = "geodata")]
/// The GPX map's SVG in the preview cache, beside the one the thumbnails use: made
/// once for the file as it is.
fn gpx_map(path: &Path) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok(), "gpx", "coxswain").hash(&mut h);
    let out = crate::dirs::cache_dir().ok_or_else(|| t!("err.no_cache_folder"))?.join("coxswain").join("previews").join(format!("{:016x}", h.finish()));
    crate::spill::used(&out);
    // On white, as the old preview showed the map: a picture block puts no ground under it.
    let file = out.join("map-on-white.svg");
    if !file.is_file() || crate::spill::half_made(&out) {
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        crate::spill::begin(&out);
        let svg = crate::geo::gpx_map(path)?;
        let svg = match svg.find("<svg").and_then(|at| svg[at..].find('>').map(|e| at + e + 1)) {
            Some(end) => format!("{}<rect width=\"100%\" height=\"100%\" fill=\"#fff\"/>{}", &svg[..end], &svg[end..]),
            None => svg,
        };
        std::fs::write(&file, svg).map_err(|e| e.to_string())?;
        crate::spill::whole(&out);
    }
    Ok(file)
}

impl Media {
    fn path(&self) -> Option<PathBuf> {
        match self.files.source(0)? {
            Source::Path(p) => Some(p),
            Source::Memory(_) => None,
        }
    }

    fn pages(&self) -> u64 {
        match &self.shown {
            Shown::Made { pages, .. } => *pages,
            _ => 1,
        }
    }

    /// Turns to page `n` of an old picture: decoded now, the smaller levels dropped.
    fn turn(&mut self, n: u64) {
        let Some(path) = self.path() else { return };
        if let Shown::Made { page, image, pages } = &mut self.shown
            && *page != n
            && n < *pages
        {
            let (_, img) = old_page(&path, n, self.files.work());
            *page = n;
            *image = img;
            self.levels.clear();
        }
    }

    /// The page's picture at `level` (0 full size, each half the last), made once while shown.
    fn level(&mut self, level: u32) -> Option<&RgbaImage> {
        let Shown::Made { image: Ok(image), .. } = &self.shown else { return None };
        if level == 0 {
            return Some(image);
        }
        // Each level from the one above it; at most 12, by then a pixel or two.
        if level > 12 || image.width() >> level == 0 && image.height() >> level == 0 {
            return None;
        }
        while self.levels.len() < level as usize {
            let above = self.levels.last().unwrap_or(image);
            let (w, h) = ((above.width() / 2).max(1), (above.height() / 2).max(1));
            let smaller = image::imageops::thumbnail(above, w, h);
            self.levels.push(smaller);
        }
        self.levels.get(level as usize - 1)
    }

    /// Tile (`level`, `col`, `row`) as PNG.
    fn tile(&mut self, level: u32, col: u32, row: u32) -> Result<Vec<u8>, Error> {
        let img = self.level(level).ok_or_else(|| Error::Failed("no such tile".into()))?;
        let (x, y) = (col.saturating_mul(TILE), row.saturating_mul(TILE));
        if x >= img.width() || y >= img.height() {
            return Err(Error::Failed("no such tile".into()));
        }
        let (w, h) = (TILE.min(img.width() - x), TILE.min(img.height() - y));
        let part = image::imageops::crop_imm(img, x, y, w, h).to_image();
        let mut png = vec![];
        let enc = image::codecs::png::PngEncoder::new_with_quality(&mut png, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Adaptive);
        DynamicImage::ImageRgba8(part).write_with_encoder(enc).map_err(|e| Error::Failed(e.to_string()))?;
        Ok(png)
    }

    /// The picture block of the page shown (id `id`), into `out`; its index.
    fn picture<'s>(&'s self, out: &mut Arena<'s>, id: u32) -> u32 {
        let alt = out.text(self.name.as_str());
        match &self.shown {
            Shown::File { mime, width, height } => {
                let mime = out.text(*mime);
                let size = self.files.size(0).unwrap_or(0);
                out.block(id, 0, Block::Picture { width: *width, height: *height, source: PictureSource::File { file: 0, range: 0..size, mime }, alt, regions: 0..0 })
            }
            Shown::Map => {
                let mime = out.text("image/svg+xml");
                let size = self.files.size(1).unwrap_or(0);
                out.block(id, 0, Block::Picture { width: 0, height: 0, source: PictureSource::File { file: 1, range: 0..size, mime }, alt, regions: 0..0 })
            }
            Shown::Made { image: Ok(img), .. } => out.block(id, 0, Block::Picture { width: img.width(), height: img.height(), source: PictureSource::Tiles(Some(TILE)), alt, regions: 0..0 }),
            Shown::Made { image: Err(why), .. } => {
                let text = out.make(format_args!("{}", t!("preview.no_picture", "alt" => why)));
                let line = out.line([super::Span { text, role: super::Role::Dim, link: None }]);
                out.block(NOTE, 0, Block::Note { lines: line..line + 1 })
            }
            Shown::Font { .. } | Shown::Tracker { .. } => out.block(NOTE, 0, Block::Note { lines: 0..0 }),
        }
    }
}

impl Preview for Media {
    fn open(files: Files, kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let Some(Source::Path(path)) = files.source(0) else { return Err(Error::Failed("not on the disk".into())) };
        let size = files.size(0)?;
        let ext = ending(&path);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let terminal = offer.app == App::Terminal;
        let mut facts = vec![];
        let shown = match kind {
            "image" => {
                let mime = picture_mime(&ext).ok_or_else(|| Error::Failed("not of this kind".into()))?;
                let (width, height) = dimensions(&path);
                if terminal {
                    facts = crate::facts::of(&path).unwrap_or_default();
                }
                // Larger than the terminal app decodes itself (in bytes, or a side or the pixels):
                // made here, within `pictures`' caps.
                let large = size > TERMINAL_DECODES || width.max(height) > TERMINAL_SIDE || u64::from(width) * u64::from(height) > TERMINAL_PIXELS;
                if terminal && large && mime != "image/svg+xml" {
                    files.work().made(1);
                    Shown::Made { pages: 1, page: 0, image: decode_large(&path).map(|i| fit(i, SIDE)) }
                } else {
                    Shown::File { mime, width, height }
                }
            }
            "picture" => {
                let page = state.and_then(|s| s.try_into().ok()).map(u64::from_le_bytes).unwrap_or(0);
                let (mut pages, mut image) = old_page(&path, page, files.work());
                // A page kept from a file that has fewer now: its first page.
                let page = if image.is_err() && page > 0 {
                    (pages, image) = old_page(&path, 0, files.work());
                    0
                } else {
                    page
                };
                // A GeoTIFF of heights the picture reader cannot draw: GDAL's map, the old preview.
                #[cfg(feature = "geodata")]
                if image.is_err() && crate::geo::is_geotiff(&path) {
                    return Err(Error::Failed("not of this kind".into()));
                }
                if terminal {
                    // A TIFF's EXIF too.
                    facts = crate::facts::of(&path).unwrap_or_default();
                }
                Shown::Made { pages, page: page.min(pages.saturating_sub(1)), image }
            }
            "font" => Shown::Font { mime: font_mime(&ext).ok_or_else(|| Error::Failed("not of this kind".into()))? },
            "tracker" => {
                files.work().made(1);
                let m = crate::music::read(&path).ok_or_else(|| Error::Failed("not of this kind".into()))?;
                if terminal {
                    facts = crate::music::facts(&m);
                }
                Shown::Tracker { names: m.names }
            }
            #[cfg(feature = "geodata")]
            "gpx" => {
                files.work().made(1);
                let map = gpx_map(&path).map_err(Error::Failed)?;
                if terminal {
                    facts = crate::geo::facts(&crate::config::PreviewConfig::default(), &path);
                }
                files.add(Source::Path(map));
                Shown::Map
            }
            _ => return Err(Error::Failed("not of this kind".into())),
        };
        // The terminal app's built-in viewer showed these files' bytes or text: a tab of its own.
        let other = match (&shown, terminal) {
            (Shown::Map, true) | (Shown::File { mime: "image/svg+xml", .. }, true) => {
                let mut b = vec![];
                files.open(0)?.take(MOST_SOURCE).read_to_end(&mut b)?;
                let text = String::from_utf8_lossy(&b).into_owned();
                let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).filter(|&i| i < text.len() || i == 0).collect();
                Some(Other::Source { text, starts })
            }
            (Shown::File { .. } | Shown::Font { .. } | Shown::Made { pages: 1, .. }, true) if kind != "picture" => Some(Other::Bytes),
            _ => None,
        };
        let kind_of_view = offer.choose(&[Kind::Blocks]).ok_or_else(|| Error::Failed(super::Label::DesktopOnly.text()))?;
        Ok((Media { files, name, shown, facts, other, levels: vec![], got: Ready::Nothing }, kind_of_view))
    }

    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        // Search keeps its own readers (owner's answer 9).
        Err(Error::Failed("not of this kind".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        let pages = self.pages();
        let current = match &self.shown {
            Shown::Made { page, .. } => *page,
            _ => return Ok(Next::Same),
        };
        let to = match event {
            Event::Step(PAGER, Step::By(n)) => current.saturating_add_signed(n).min(pages.saturating_sub(1)),
            Event::Step(PAGER, Step::First) => 0,
            Event::Step(PAGER, Step::Last) => pages.saturating_sub(1),
            Event::Pick(PAGER, Target::Item(n)) if n < pages => n,
            _ => return Ok(Next::Same),
        };
        if to == current {
            return Ok(Next::Same);
        }
        self.turn(to);
        Ok(Next::View)
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.name.as_str().into();
        if let Shown::Made { page, .. } = &self.shown {
            out.state.extend_from_slice(&page.to_le_bytes());
        }
        let split = match &self.other {
            Some(_) => {
                out.block(ROOT, 0, Block::Tabs { labels: 0..0, children: 0..0, shown: 0 });
                out.block(SPLIT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 })
            }
            None => out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 }),
        } as usize;
        let mut parts: Vec<(u32, u8)> = vec![];
        if !self.facts.is_empty() {
            let start = out.pairs.len() as u32;
            out.pairs.extend(self.facts.iter().map(|(k, v)| (k.as_str().into(), v.as_str().into())));
            let end = out.pairs.len() as u32;
            parts.push((out.block(FIELDS, 0, Block::Fields { pairs: start..end, roles: 0..0 }), 25));
        }
        match &self.shown {
            Shown::Made { pages, page, .. } if *pages > 1 => parts.push((out.block(PAGER, 0, Block::Pager { pages: Count::Exact(*pages), current: *page }), 75)),
            Shown::File { .. } | Shown::Made { .. } | Shown::Map => parts.push((self.picture(out, PICTURE), 75)),
            Shown::Font { mime } => {
                let (mime, alt) = (out.text(*mime), out.text(self.name.as_str()));
                let size = self.files.size(0).unwrap_or(0);
                parts.push((out.block(MEDIA, 0, Block::Media { file: 0, range: 0..size, mime, alt, poster: None }), 75));
            }
            Shown::Tracker { names } => {
                let number = out.make(format_args!("#"));
                let name = out.make(format_args!("{}", t!("facts.sample_names")));
                let columns = out.texts([number, name]);
                parts.push((out.block(SAMPLES, 0, Block::Table { columns, rows: Count::Exact(names.len() as u64), sorted: None, query: None }), 75));
            }
        }
        // The shares add up to 100; one part takes it all.
        if let [(_, s)] = parts.as_mut_slice() {
            *s = 100;
        }
        let children = out.children.len() as u32;
        out.children.extend(parts.iter().map(|p| p.0));
        let shares = out.shares.len() as u32;
        out.shares.extend(parts.iter().map(|p| p.1));
        out.blocks[split].block = Block::Split { across: false, children: children..out.children.len() as u32, shares: shares..out.shares.len() as u32 };
        let Some(other) = &self.other else { return };
        let size = self.files.size(0).unwrap_or(0);
        let (label, b) = match other {
            Other::Bytes => (t!("preview.bytes"), out.block(OTHER, 0, Block::Bytes { file: 0, range: 0..size })),
            Other::Source { starts, .. } => {
                let language = out.text("xml");
                (t!("preview.source"), out.block(OTHER, 0, Block::Text { lines: Count::Exact(starts.len() as u64), language, wrap: false, header: None }))
            }
        };
        let first = match &self.shown {
            Shown::Map => t!("geo.map"),
            Shown::Font { .. } => t!("preview.font"),
            _ => t!("preview.picture"),
        };
        let (a, c) = (out.make(format_args!("{first}")), out.make(format_args!("{label}")));
        let labels = out.texts([a, c]);
        let at = out.children.len() as u32;
        out.children.extend([split as u32, b]);
        out.blocks[0].block = Block::Tabs { labels, children: at..at + 2, shown: 0 };
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        if revision != 0 {
            return Err(Error::Stale);
        }
        let current = match &self.shown {
            Shown::Made { page, .. } => Some(*page),
            _ => None,
        };
        self.got = match (block, want) {
            (PAGER, Want::Page(n)) if n < self.pages().min(MOST_PAGES) => {
                self.turn(n);
                Ready::Page(n)
            }
            (PICTURE, Want::Tile(l, c, r)) if current.is_some() => Ready::Tile(self.tile(l, c, r)?),
            (b, Want::Tile(l, c, r)) if current.is_some_and(|p| b == PAGE + p as u32) => Ready::Tile(self.tile(l, c, r)?),
            (OTHER, Want::Lines(r)) => match &self.other {
                Some(Other::Source { starts, .. }) => {
                    let n = starts.len() as u64;
                    Ready::Lines(r.start.min(n)..r.end.min(n).min(r.start.saturating_add(super::MAX_LINES)))
                }
                _ => return Err(Error::Failed("no lines".into())),
            },
            (SAMPLES, Want::Rows(r)) => {
                let n = match &self.shown {
                    Shown::Tracker { names } => names.len() as u64,
                    _ => 0,
                };
                Ready::Rows(r.start.min(n)..r.end.min(n).min(r.start.saturating_add(MOST_NAMES)))
            }
            _ => return Err(Error::Failed("no such tile".into())),
        };
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.got {
            Ready::Nothing => {}
            Ready::Tile(png) => out.got = Got::Tile(png),
            Ready::Lines(r) => {
                out.got = Got::Lines;
                let Some(Other::Source { text, starts }) = &self.other else { return };
                for i in r.clone() {
                    let start = starts[i as usize];
                    let end = starts.get(i as usize + 1).copied().unwrap_or(text.len());
                    let line = text[start..end].trim_end_matches(['\n', '\r']);
                    out.line([super::Span { text: line.into(), ..Default::default() }]);
                }
            }
            Ready::Page(n) => {
                out.got = Got::Page;
                self.picture(out, PAGE + *n as u32);
            }
            Ready::Rows(r) => {
                out.got = Got::Rows;
                let Shown::Tracker { names } = &self.shown else { return };
                for i in r.clone() {
                    let number = out.make(format_args!("{}", i + 1));
                    let a = out.line([super::Span { text: number, ..Default::default() }]);
                    let b = out.line([super::Span { text: names[i as usize].as_str().into(), ..Default::default() }]);
                    out.rows.push(a..b + 1);
                }
            }
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

#[cfg(all(test, feature = "old_formats", feature = "geodata"))]
mod tests {
    use super::*;
    use crate::preview::{Host, Session};
    use std::time::Instant;

    fn open(path: &Path, kind: &str, offer: Offer) -> Host<Session> {
        let h = Host::<Session>::open(Files::path(path), kind, offer, Instant::now()).unwrap();
        assert!(matches!(h.session(), Some(Session::Media(_))), "{kind}: {:?}", h.session());
        h
    }

    /// The view's blocks: (id, block).
    fn blocks(h: &mut Host<Session>) -> Vec<(u32, Block)> {
        h.view(|a| a.blocks.iter().map(|p| (p.id, p.block.clone())).collect()).unwrap()
    }

    #[test]
    fn pictures_fonts_modules_and_maps_on_the_blocks() {
        let d = crate::pictures::tests::folder("preview-media");
        let terminal = || Offer::terminal("en-GB", 80, 24);
        let desktop = || Offer::desktop("en-GB", 800, 600);

        // A PNG: the file itself, its size from its header; the terminal app gets no facts for it.
        let png = d.join("logo.png");
        image::RgbaImage::from_pixel(30, 20, image::Rgba([200, 10, 10, 255])).save(&png).unwrap();
        let mut h = open(&png, "image", desktop());
        let b = blocks(&mut h);
        assert!(matches!(&b[1].1, Block::Picture { width: 30, height: 20, source: PictureSource::File { file: 0, .. }, .. }), "{b:?}");

        // An old picture: made here, tiles of PNG, facts in the terminal app only.
        let tga = d.join("old.tga");
        image::RgbaImage::from_pixel(600, 40, image::Rgba([0, 90, 0, 255])).save(&tga).unwrap();
        let mut h = open(&tga, "picture", terminal());
        let b = blocks(&mut h);
        assert!(matches!(b[1].1, Block::Fields { .. }), "{b:?}");
        assert!(matches!(b[2].1, Block::Picture { width: 600, height: 40, source: PictureSource::Tiles(Some(TILE)), .. }), "{b:?}");
        let tile = h.fetch(PICTURE, 0, Want::Tile(0, 1, 0), Instant::now(), |a| match a.got {
            Got::Tile(png) => png.to_vec(),
            _ => vec![],
        });
        let tile = image::load_from_memory(&tile.unwrap()).unwrap();
        assert_eq!((tile.width(), tile.height()), (600 - TILE, 40), "the last column's tile is cut to the picture");
        let small = h.fetch(PICTURE, 0, Want::Tile(1, 0, 0), Instant::now(), |a| matches!(a.got, Got::Tile(_)));
        assert_eq!(small.unwrap(), true, "a level half the size");
        assert!(h.fetch(PICTURE, 0, Want::Tile(0, 9, 0), Instant::now(), |_| ()).is_err(), "no tile past the picture");
        assert!(matches!(h.fetch(PICTURE, 1, Want::Tile(0, 0, 0), Instant::now(), |_| ()), Err(Error::Stale)));
        let mut h = open(&tga, "picture", desktop());
        assert!(!blocks(&mut h).iter().any(|(_, b)| matches!(b, Block::Fields { .. })), "the desktop app shows facts itself");

        // A picture too large in pixels: said, not decoded.
        let big = d.join("huge.ppm");
        std::fs::write(&big, b"P6\n9000 9000\n255\n").unwrap();
        let mut h = open(&big, "picture", desktop());
        assert!(blocks(&mut h).iter().any(|(_, b)| matches!(b, Block::Note { .. })));

        // A font: media the desktop app shows its sample of.
        let font = d.join("face.woff2");
        std::fs::write(&font, b"wOF2....").unwrap();
        let mut h = open(&font, "font", desktop());
        let b = blocks(&mut h);
        assert!(matches!(b[1].1, Block::Media { file: 0, range: Range { start: 0, end: 8 }, .. }), "{b:?}");

        // A tracker module: its samples by range.
        let m = d.join("tune.mod");
        std::fs::write(&m, crate::music::tests::protracker_bytes()).unwrap();
        let mut h = open(&m, "tracker", terminal());
        let b = blocks(&mut h);
        let Some((_, Block::Table { rows, .. })) = b.iter().find(|(id, _)| *id == SAMPLES) else { panic!("{b:?}") };
        assert!(rows.get() > 0);
        let first = h
            .fetch(SAMPLES, 0, Want::Rows(0..1000), Instant::now(), |a| {
                let r = a.rows[0].clone();
                (a.rows.len(), a.str(&a.spans[a.lines[r.start as usize + 1].start as usize].text).to_string())
            })
            .unwrap();
        assert_eq!(first.0 as u64, rows.get());
        assert!(!first.1.is_empty());

        // A GPX file: its map, made into the cache and handed in as file 1.
        let gpx = d.join("walk.gpx");
        std::fs::write(&gpx, r#"<?xml version="1.0"?><gpx version="1.1"><trk><trkseg><trkpt lat="55.6" lon="12.5"/><trkpt lat="55.7" lon="12.6"/></trkseg></trk></gpx>"#).unwrap();
        let mut h = open(&gpx, "gpx", desktop());
        let b = blocks(&mut h);
        assert!(matches!(&b[1].1, Block::Picture { source: PictureSource::File { file: 1, .. }, .. }), "{b:?}");
        let Some(Source::Path(map)) = h.files().source(1) else { panic!() };
        assert!(std::fs::read_to_string(map).unwrap().contains("<svg"));
        // In the terminal app the GPX file's text is a tab beside its map, as the viewer showed it.
        assert!(!crate::preview::host::searched(&mut open(&gpx, "gpx", terminal())).is_empty());
        let mut h = open(&gpx, "gpx", terminal());
        let b = blocks(&mut h);
        assert!(matches!(b[0].1, Block::Tabs { .. }) && matches!(b.last().unwrap().1, Block::Text { lines: Count::Exact(1), .. }), "{b:?}");
        let line = h.fetch(OTHER, 0, Want::Lines(0..5), Instant::now(), |a| a.str(&a.spans[0].text).to_string()).unwrap();
        assert!(line.starts_with("<?xml"));
        // A PNG's bytes, as the viewer showed them in hex.
        let mut h = open(&png, "image", terminal());
        assert!(matches!(blocks(&mut h).last().unwrap().1, Block::Bytes { file: 0, .. }));

        // Not what its name says: its text.
        let not = d.join("not.mod");
        std::fs::write(&not, "MODULE Hello;\nEND Hello.\n").unwrap();
        let h = Host::<Session>::open(Files::path(&not), "tracker", desktop(), Instant::now()).unwrap();
        assert!(matches!(h.session(), Some(Session::Text(_))));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_picture_is_made_no_larger_than_the_old_preview() {
        let img = fit(image::RgbaImage::new(5000, 100), SIDE);
        assert_eq!(img.width(), SIDE);
        assert!((40..=41).contains(&img.height()), "{}", img.height());
    }
}
