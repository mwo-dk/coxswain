//! Old pictures, in both apps: TIFF (with its pages), TGA, Netpbm, DDS, Radiance HDR,
//! OpenEXR, QOI and farbfeld through the `image` crate, JPEG XL through `jxl-oxide`, and
//! Coxswain's own small readers of Amiga IFF (ILBM and PBM), PCX, XPM, XBM and Photoshop's
//! flattened picture. The desktop app's preview gets a PNG of one (`png`), cached with the
//! other previews; both apps show its facts (`facts`): its format, size in pixels, colours,
//! pages and layers. All pure Rust.
//!
//! The files come from anywhere, so every reader holds for any bytes: bounded reads
//! (`MAX_FILE`), no more pixels than `MAX_PIXELS`, no panic (`catch_unwind` over the crates'
//! own readers as well), and errors said as text.
//!
//! The old_formats module: a build without it has none of these endings (no file is one of
//! these pictures) and neither jxl-oxide nor `image`'s old formats; the readers it keeps
//! (`thumbnail`, the limits) serve the web's pictures.
#![cfg_attr(not(feature = "old_formats"), allow(dead_code))]

#[cfg(feature = "old_formats")]
mod iff;
#[cfg(feature = "old_formats")]
pub(crate) mod pcx;
#[cfg(feature = "old_formats")]
mod psd;
#[cfg(feature = "old_formats")]
mod xpm;

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageFormat, RgbaImage};

use crate::{t, tn};

/// The most bytes of a picture read into memory.
pub const MAX_FILE: u64 = 256 << 20;
/// The most pixels a picture may have to be shown: 64 million, 256 MB as RGBA.
pub const MAX_PIXELS: u64 = 64 << 20;
/// The most pages of a TIFF counted.
const MAX_PAGES: usize = 1000;

/// Which reader a picture has.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// One the `image` crate reads; a TIFF has pages.
    Lib(ImageFormat),
    #[cfg(feature = "old_formats")]
    Jxl,
    #[cfg(feature = "old_formats")]
    Iff,
    #[cfg(feature = "old_formats")]
    Pcx,
    #[cfg(feature = "old_formats")]
    Xpm,
    #[cfg(feature = "old_formats")]
    Xbm,
    #[cfg(feature = "old_formats")]
    Psd,
}

/// The endings, in small letters, and their readers.
#[cfg(feature = "old_formats")]
const ENDINGS: &[(&str, Kind)] = &[
    ("tif", Kind::Lib(ImageFormat::Tiff)),
    ("tiff", Kind::Lib(ImageFormat::Tiff)),
    ("tga", Kind::Lib(ImageFormat::Tga)),
    ("ppm", Kind::Lib(ImageFormat::Pnm)),
    ("pgm", Kind::Lib(ImageFormat::Pnm)),
    ("pbm", Kind::Lib(ImageFormat::Pnm)),
    ("pnm", Kind::Lib(ImageFormat::Pnm)),
    ("pam", Kind::Lib(ImageFormat::Pnm)),
    ("dds", Kind::Lib(ImageFormat::Dds)),
    ("hdr", Kind::Lib(ImageFormat::Hdr)),
    ("exr", Kind::Lib(ImageFormat::OpenExr)),
    ("qoi", Kind::Lib(ImageFormat::Qoi)),
    ("ff", Kind::Lib(ImageFormat::Farbfeld)),
    ("jxl", Kind::Jxl),
    ("iff", Kind::Iff),
    ("lbm", Kind::Iff),
    ("ilbm", Kind::Iff),
    ("pcx", Kind::Pcx),
    ("xpm", Kind::Xpm),
    ("xbm", Kind::Xbm),
    ("psd", Kind::Psd),
    ("psb", Kind::Psd),
];

#[cfg(not(feature = "old_formats"))]
const ENDINGS: &[(&str, Kind)] = &[];

/// Every ending these pictures have, without the dot, for the desktop app's page.
pub fn endings() -> Vec<&'static str> {
    ENDINGS.iter().map(|(e, _)| *e).collect()
}

fn kind_by_name(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    ENDINGS.iter().find(|(e, _)| *e == ext).map(|(_, k)| *k)
}

/// A name one of these pictures has. No file is read.
pub fn named(path: &Path) -> bool {
    kind_by_name(path).is_some()
}

/// The file is one of these pictures: by its name, and its first bytes say so too (a `.hdr` of
/// another program is not). Only the first bytes are read.
pub fn readable(path: &Path) -> bool {
    if inside(path) {
        return crate::archive::head(path, 64)
            .is_ok_and(|(b, _)| kind(path, Src::Mem(&b)).is_some());
    }
    kind(path, Src::File(path)).is_some()
}

/// A picture a web view shows as it is, or one of these: a page of a comic.
pub fn is_page(path: &Path) -> bool {
    const WEB: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "avif", "svg"];
    named(path)
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| WEB.contains(&e.to_ascii_lowercase().as_str()))
}

/// The reader for the file: by its name, and its first bytes say so too. A `.hdr` that is a
/// header of another kind (ENVI, Analyze) or an `.ff` that is no farbfeld is none.
fn kind(path: &Path, src: Src) -> Option<Kind> {
    let k = kind_by_name(path)?;
    let mut head = [0u8; 64];
    let n = read_head(src, &mut head)?;
    sniff(k, &head[..n]).then_some(k)
}

/// The most bytes of a picture inside an archive read into memory, as it is unpacked: no copy
/// is made on the disk.
pub const INSIDE_MAX: u64 = 64 << 20;

/// A path through an archive, not a file on the disk.
fn inside(path: &Path) -> bool {
    !path.exists() && crate::archive::split(path).is_some()
}

/// Where a picture's bytes are read from: its file, or all of them in memory (a picture inside
/// an archive, unpacked once and handed on, so one preview unpacks it once).
#[derive(Clone, Copy)]
enum Src<'a> {
    File(&'a Path),
    Mem(&'a [u8]),
}

/// `f` with the picture at `path`: its file, or inside an archive its bytes, unpacked once.
fn with_src<T>(path: &Path, f: impl FnOnce(Src) -> Result<T, String>) -> Result<T, String> {
    if inside(path) {
        return f(Src::Mem(&unpack(path)?));
    }
    f(Src::File(path))
}

/// The bytes of a picture inside an archive, `INSIDE_MAX` at most.
fn unpack(path: &Path) -> Result<Vec<u8>, String> {
    let (bytes, more) = crate::archive::head(path, INSIDE_MAX).map_err(|e| e.to_string())?;
    if more {
        return Err(t!("pictures.file_too_large", "size" => format!("{} MB", INSIDE_MAX >> 20)));
    }
    Ok(bytes)
}

trait BufReadSeek: std::io::BufRead + std::io::Seek {}
impl<T: std::io::BufRead + std::io::Seek> BufReadSeek for T {}

/// The picture's bytes to read, as a reader.
fn open<'a>(src: Src<'a>) -> Result<Box<dyn BufReadSeek + 'a>, String> {
    match src {
        Src::Mem(b) => Ok(Box::new(Cursor::new(b))),
        Src::File(path) => Ok(Box::new(BufReader::new(
            File::open(path).map_err(|e| e.to_string())?,
        ))),
    }
}

fn read_head(src: Src, head: &mut [u8]) -> Option<usize> {
    let path = match src {
        Src::Mem(b) => {
            let n = b.len().min(head.len());
            head[..n].copy_from_slice(&b[..n]);
            return Some(n);
        }
        Src::File(path) => path,
    };
    let mut f = File::open(path).ok()?;
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(m) => n += m,
            Err(_) => return None,
        }
    }
    Some(n)
}

/// Whether the first bytes are those of a picture of this kind (TGA has none to check).
fn sniff(k: Kind, h: &[u8]) -> bool {
    match k {
        Kind::Lib(ImageFormat::Tiff) => {
            h.starts_with(b"II*\0")
                || h.starts_with(b"MM\0*")
                || h.starts_with(b"II+\0")
                || h.starts_with(b"MM\0+")
        }
        Kind::Lib(ImageFormat::Tga) => h.len() >= 18,
        Kind::Lib(ImageFormat::Pnm) => h.len() > 2 && h[0] == b'P' && (b'1'..=b'7').contains(&h[1]),
        Kind::Lib(ImageFormat::Dds) => h.starts_with(b"DDS "),
        Kind::Lib(ImageFormat::Hdr) => h.starts_with(b"#?RADIANCE") || h.starts_with(b"#?RGBE"),
        Kind::Lib(ImageFormat::OpenExr) => h.starts_with(&[0x76, 0x2f, 0x31, 0x01]),
        Kind::Lib(ImageFormat::Qoi) => h.starts_with(b"qoif"),
        Kind::Lib(ImageFormat::Farbfeld) => h.starts_with(b"farbfeld"),
        Kind::Lib(_) => false,
        #[cfg(feature = "old_formats")]
        Kind::Jxl => h.starts_with(&[0xff, 0x0a]) || h.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n"),
        #[cfg(feature = "old_formats")]
        Kind::Iff => {
            h.starts_with(b"FORM")
                && h.len() >= 12
                && (&h[8..12] == b"ILBM" || &h[8..12] == b"PBM ")
        }
        #[cfg(feature = "old_formats")]
        Kind::Pcx => h.len() >= 4 && h[0] == 0x0a && h[2] == 1 && [1, 2, 4, 8].contains(&h[3]),
        #[cfg(feature = "old_formats")]
        Kind::Xpm => xpm::is_xpm(h),
        #[cfg(feature = "old_formats")]
        Kind::Xbm => xpm::is_xbm(h),
        #[cfg(feature = "old_formats")]
        Kind::Psd => h.starts_with(b"8BPS"),
    }
}

/// What a picture says of itself, for the facts.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Info {
    pub format: &'static str,
    pub width: u64,
    pub height: u64,
    /// What its colours are, in words.
    pub colours: String,
    pub pages: Option<usize>,
    pub layers: Option<usize>,
}

/// A picture: its pixels and how many pages its file has.
#[derive(Debug)]
pub struct Picture {
    pub image: RgbaImage,
    pub pages: usize,
}

/// The format's name as shown.
fn format_name(k: Kind) -> &'static str {
    match k {
        Kind::Lib(ImageFormat::Tiff) => "TIFF",
        Kind::Lib(ImageFormat::Tga) => "Truevision TGA",
        Kind::Lib(ImageFormat::Pnm) => "Netpbm",
        Kind::Lib(ImageFormat::Dds) => "DirectDraw Surface (DDS)",
        Kind::Lib(ImageFormat::Hdr) => "Radiance HDR",
        Kind::Lib(ImageFormat::OpenExr) => "OpenEXR",
        Kind::Lib(ImageFormat::Qoi) => "QOI",
        Kind::Lib(ImageFormat::Farbfeld) => "farbfeld",
        Kind::Lib(_) => "",
        #[cfg(feature = "old_formats")]
        Kind::Jxl => "JPEG XL",
        #[cfg(feature = "old_formats")]
        Kind::Iff => "Amiga IFF",
        #[cfg(feature = "old_formats")]
        Kind::Pcx => "PCX",
        #[cfg(feature = "old_formats")]
        Kind::Xpm => "X PixMap (XPM)",
        #[cfg(feature = "old_formats")]
        Kind::Xbm => "X BitMap (XBM)",
        #[cfg(feature = "old_formats")]
        Kind::Psd => "Photoshop",
    }
}

/// "RGB, 8 bits per channel", "grey, 16 bits per channel".
pub(crate) fn colours(model: &str, bits: u32) -> String {
    t!("facts.colours_value", "model" => model, "bits" => bits)
}

pub(crate) fn grey() -> String {
    t!("facts.grey")
}

pub(crate) fn palette(n: usize) -> String {
    tn!("facts.palette", n as u64)
}

pub(crate) fn too_large(w: u64, h: u64) -> String {
    t!("pictures.too_large", "width" => w, "height" => h)
}

/// The pixels are no more than `MAX_PIXELS`, and none of the sides is 0.
pub(crate) fn check_size(w: u64, h: u64) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err(t!("pictures.unreadable", "why" => "0 × 0"));
    }
    if w.saturating_mul(h) > MAX_PIXELS {
        return Err(too_large(w, h));
    }
    Ok(())
}

fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    // 512 MB: an 8-bit RGBA picture of `MAX_PIXELS` and its copy on the way.
    l.max_alloc = Some(512 << 20);
    l
}

/// The whole file, if it is no larger than `MAX_FILE`.
fn read_all(src: Src) -> Result<Cow<[u8]>, String> {
    let path = match src {
        Src::Mem(b) => return Ok(Cow::Borrowed(b)),
        Src::File(path) => path,
    };
    let mut bytes = vec![];
    File::open(path)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(t!("pictures.file_too_large", "size" => format!("{} MB", MAX_FILE >> 20)));
    }
    Ok(Cow::Owned(bytes))
}

/// Page `page` (from 0) of the picture, and how many it has. A page past the last is the last.
pub fn decode(path: &Path, page: usize) -> Result<Picture, String> {
    with_src(path, |src| {
        decode_in(path, src, page)?.ok_or_else(|| t!("pictures.not_this"))
    })
}

/// `decode`; `None` when the first bytes say it is no picture of its kind.
fn decode_in(path: &Path, src: Src, page: usize) -> Result<Option<Picture>, String> {
    let Some(k) = kind(path, src) else {
        return Ok(None);
    };
    // The crates' readers are other people's code: a panic in one is an error here.
    std::panic::catch_unwind(|| decode_kind(src, k, page))
        .unwrap_or_else(|_| Err(t!("pictures.unreadable", "why" => "panic")))
        .map(Some)
}

fn decode_kind(src: Src, k: Kind, page: usize) -> Result<Picture, String> {
    // Only a TIFF has pages.
    #[cfg(not(feature = "old_formats"))]
    let _ = page;
    let unreadable = |e: &dyn std::fmt::Display| t!("pictures.unreadable", "why" => e);
    let one = |image: RgbaImage| Ok(Picture { image, pages: 1 });
    match k {
        #[cfg(feature = "old_formats")]
        Kind::Lib(ImageFormat::Tiff) => {
            let mut bytes = read_all(src)?;
            let ifds = tiff_pages(&bytes);
            let pages = ifds.len().max(1);
            // The header is made to point at the page asked for: `image` reads the first. Bytes
            // in memory are copied only for a later page.
            if let Some(&at) = ifds
                .get(page.min(pages - 1))
                .filter(|_| page.min(pages - 1) > 0)
            {
                point_at(bytes.to_mut(), at);
            }
            let d = image::codecs::tiff::TiffDecoder::new(Cursor::new(bytes))
                .map_err(|e| unreadable(&e))?;
            let image = lib(d)?;
            Ok(Picture { image, pages })
        }
        Kind::Lib(fmt) => {
            let mut r = image::ImageReader::with_format(open(src)?, fmt);
            r.limits(limits());
            let d = r.into_decoder().map_err(|e| unreadable(&e))?;
            one(lib(d)?)
        }
        #[cfg(feature = "old_formats")]
        Kind::Jxl => {
            let d =
                jxl_oxide::integration::JxlDecoder::new(open(src)?).map_err(|e| unreadable(&e))?;
            one(lib(d)?)
        }
        #[cfg(feature = "old_formats")]
        Kind::Iff => one(iff::decode(&read_all(src)?)?),
        #[cfg(feature = "old_formats")]
        Kind::Pcx => one(pcx::decode(&read_all(src)?)?),
        #[cfg(feature = "old_formats")]
        Kind::Xpm => one(xpm::decode_xpm(&read_all(src)?)?),
        #[cfg(feature = "old_formats")]
        Kind::Xbm => one(xpm::decode_xbm(&read_all(src)?)?),
        #[cfg(feature = "old_formats")]
        Kind::Psd => one(psd::decode(&read_all(src)?)?),
    }
}

/// A picture through one of the crates' decoders, its size checked first.
fn lib(mut d: impl ImageDecoder) -> Result<RgbaImage, String> {
    let (w, h) = d.dimensions();
    check_size(w.into(), h.into())?;
    d.set_limits(limits())
        .map_err(|e| t!("pictures.unreadable", "why" => e))?;
    let img = DynamicImage::from_decoder(d).map_err(|e| t!("pictures.unreadable", "why" => e))?;
    Ok(img.into_rgba8())
}

/// Where each page's directory (IFD) of a TIFF (or BigTIFF) starts, in their order: at most
/// `MAX_PAGES`, a loop or an offset past the end ends the list.
fn tiff_pages(b: &[u8]) -> Vec<u64> {
    tiff_pages_in(&mut Cursor::new(b), b.len() as u64)
}

/// `tiff_pages` of a file `len` bytes long, read with seeks: only the directories' heads.
fn tiff_pages_in(r: &mut (impl Read + std::io::Seek), len: u64) -> Vec<u64> {
    let r = std::cell::RefCell::new(r);
    let read = |o: u64, n: usize| -> Option<[u8; 8]> {
        let mut r = r.borrow_mut();
        r.seek(std::io::SeekFrom::Start(o)).ok()?;
        let mut b = [0u8; 8];
        r.read_exact(&mut b[..n]).ok()?;
        Some(b)
    };
    let le = read(0, 2).is_some_and(|b| &b[..2] == b"II");
    let u16_at = |o: u64| -> Option<u64> {
        let s = read(o, 2)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        } as u64)
    };
    let u32_at = |o: u64| -> Option<u64> {
        let s: [u8; 4] = read(o, 4)?[..4].try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        } as u64)
    };
    let u64_at = |o: u64| -> Option<u64> {
        let s = read(o, 8)?;
        Some(if le {
            u64::from_le_bytes(s)
        } else {
            u64::from_be_bytes(s)
        })
    };
    let big = u16_at(2) == Some(43);
    let mut at = if big { u64_at(8) } else { u32_at(4) };
    let mut out = vec![];
    while let Some(o) = at.filter(|&o| o != 0 && o < len) {
        if out.len() >= MAX_PAGES || out.contains(&o) {
            break;
        }
        out.push(o);
        at = if big {
            u64_at(o).and_then(|n| u64_at(o.checked_add(8)?.checked_add(n.checked_mul(20)?)?))
        } else {
            u16_at(o).and_then(|n| u32_at(o + 2 + n * 12))
        };
    }
    out
}

/// The TIFF header's first directory set to the one at `at`.
fn point_at(b: &mut [u8], at: u64) {
    let le = b.starts_with(b"II");
    if b.get(2..4) == Some(if le { &[43, 0] } else { &[0, 43] }) {
        let v = if le {
            at.to_le_bytes()
        } else {
            at.to_be_bytes()
        };
        if let Some(s) = b.get_mut(8..16) {
            s.copy_from_slice(&v);
        }
    } else if let (Ok(at), Some(s)) = (u32::try_from(at), b.get_mut(4..8)) {
        s.copy_from_slice(&if le {
            at.to_le_bytes()
        } else {
            at.to_be_bytes()
        });
    }
}

/// The colours a crate's decoder says a picture has, in words.
fn lib_colours(c: image::ColorType) -> String {
    use image::ColorType as C;
    let bits = (c.bits_per_pixel() / u16::from(c.channel_count())) as u32;
    let model = match c {
        C::L8 | C::L16 => grey(),
        C::La8 | C::La16 => t!("facts.grey_alpha"),
        C::Rgb8 | C::Rgb16 | C::Rgb32F => "RGB".into(),
        _ => "RGBA".into(),
    };
    colours(&model, bits)
}

/// What a picture is, read from its header where it can be: the format, its size in pixels,
/// its colours, and its pages and layers. `None` for a file that is none of these pictures,
/// and for a file only in the cloud (reading it would download it).
pub(crate) fn info(path: &Path) -> Option<Info> {
    if crate::cloud::unasked(path) {
        return None;
    }
    kind_by_name(path)?;
    with_src(path, |src| {
        let Some(k) = kind(path, src) else {
            return Ok(None);
        };
        Ok(std::panic::catch_unwind(|| info_kind(src, k))
            .ok()
            .flatten())
    })
    .ok()
    .flatten()
}

fn info_kind(src: Src, k: Kind) -> Option<Info> {
    let format = format_name(k);
    let from = |d: &dyn Fn() -> Option<((u32, u32), image::ColorType)>| {
        let ((w, h), c) = d()?;
        Some(Info {
            format,
            width: w.into(),
            height: h.into(),
            colours: lib_colours(c),
            ..Info::default()
        })
    };
    match k {
        #[cfg(feature = "old_formats")]
        Kind::Lib(ImageFormat::Tiff) => {
            // The header and the directories only, read with seeks: not the pictures.
            let mut f = open(src).ok()?;
            let len = std::io::Seek::seek(&mut f, std::io::SeekFrom::End(0)).ok()?;
            std::io::Seek::rewind(&mut f).ok()?;
            let pages = tiff_pages_in(&mut f, len).len();
            let mut i = from(&|| {
                let d = image::codecs::tiff::TiffDecoder::new(open(src).ok()?).ok()?;
                Some((d.dimensions(), d.color_type()))
            })?;
            i.pages = Some(pages.max(1));
            Some(i)
        }
        Kind::Lib(fmt) => from(&|| {
            let r = image::ImageReader::with_format(open(src).ok()?, fmt);
            let d = r.into_decoder().ok()?;
            Some((d.dimensions(), d.color_type()))
        }),
        #[cfg(feature = "old_formats")]
        Kind::Jxl => from(&|| {
            let d = jxl_oxide::integration::JxlDecoder::new(open(src).ok()?).ok()?;
            Some((d.dimensions(), d.color_type()))
        }),
        #[cfg(feature = "old_formats")]
        Kind::Psd => psd::info(&mut open(src).ok()?),
        #[cfg(feature = "old_formats")]
        Kind::Iff | Kind::Pcx | Kind::Xpm | Kind::Xbm => {
            let bytes = read_all(src).ok()?;
            let mut i = match k {
                Kind::Iff => iff::info(&bytes),
                Kind::Pcx => pcx::info(&bytes),
                Kind::Xpm => xpm::info_xpm(&bytes),
                _ => xpm::info_xbm(&bytes),
            }?;
            i.format = if k == Kind::Iff { i.format } else { format };
            Some(i)
        }
    }
}

/// The facts of a picture as (label, value) lines: format, size, colours, pages, layers.
pub fn facts(path: &Path) -> Option<Vec<(String, String)>> {
    let i = info(path)?;
    let mut out = vec![
        (t!("facts.format"), i.format.to_string()),
        (
            t!("facts.dimensions"),
            t!("facts.dimensions_value", "width" => i.width, "height" => i.height),
        ),
    ];
    if !i.colours.is_empty() {
        out.push((t!("facts.colours"), i.colours));
    }
    if let Some(p) = i.pages.filter(|&p| p > 1) {
        out.push((t!("facts.pages"), p.to_string()));
    }
    if let Some(l) = i.layers {
        out.push((t!("facts.layers"), l.to_string()));
    }
    Some(out)
}

/// What an error of `png` starts with when a copy of the picture on the disk would show it where
/// its bytes in memory did not: too large to read into memory, or a GeoTIFF that only GDAL draws
/// (from a file). Any other error (a spoiled picture, too many pixels) a copy would only repeat.
pub const NEEDS_COPY: &str = "needs a copy";

/// `why` as an error a copy of the picture would mend (`NEEDS_COPY`).
pub fn needs_copy(why: impl std::fmt::Display) -> String {
    format!("{NEEDS_COPY}: {why}")
}

/// Page `page` of the picture as a PNG at `to`, made no wider or taller than `side` pixels;
/// how many pages it has. `bytes`: the picture's bytes, already in memory (one inside an
/// archive, unpacked once for the whole preview); without them it is read here. `None`: its
/// first bytes say it is no picture of its kind (a `.hdr` of another program).
pub fn png(
    path: &Path,
    bytes: Option<&[u8]>,
    page: usize,
    side: u32,
    to: &Path,
) -> Result<Option<usize>, String> {
    let picture = match bytes {
        Some(b) => decode_in(path, Src::Mem(b), page).map_err(|e| {
            if crate::geo::geotiff_tags(b) {
                needs_copy(e)
            } else {
                e
            }
        }),
        None => with_src(path, |src| decode_in(path, src, page)),
    };
    let Some(Picture { image, pages }) = picture? else {
        return Ok(None);
    };
    let image = DynamicImage::ImageRgba8(image);
    let image = if image.width().max(image.height()) > side {
        image.thumbnail(side, side)
    } else {
        image
    };
    let tmp = to.with_extension("part");
    let w = std::io::BufWriter::new(File::create(&tmp).map_err(|e| e.to_string())?);
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        w,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    image.write_with_encoder(enc).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, to).map_err(|e| e.to_string())?;
    Ok(Some(pages))
}

/// A picture's bytes (PNG, JPEG, GIF, WebP, BMP, or one the `image` crate reads by its first
/// bytes) as a PNG no wider or taller than `side` pixels, made in memory: a grid's tile of a
/// picture inside an archive. `None` for bytes it does not read; within `MAX_PIXELS`, no panic.
pub fn thumbnail(bytes: &[u8], side: u32) -> Option<Vec<u8>> {
    std::panic::catch_unwind(|| {
        let mut r = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        r.limits(limits());
        let d = r.into_decoder().ok()?;
        let (w, h) = d.dimensions();
        check_size(w.into(), h.into()).ok()?;
        let image = DynamicImage::from_decoder(d).ok()?;
        let image = if image.width().max(image.height()) > side {
            image.thumbnail(side, side)
        } else {
            image
        };
        let mut out = Vec::new();
        let enc = image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        );
        image.write_with_encoder(enc).ok()?;
        Some(out)
    })
    .ok()
    .flatten()
}

/// PackBits (Apple's, and Amiga's ByteRun1): from `src` at `at` until `out` holds `want` bytes
/// more or `src` ends. A run that would pass `want` is cut there.
pub(crate) fn unpack_bits(src: &[u8], at: &mut usize, out: &mut Vec<u8>, want: usize) {
    let end = out.len() + want;
    while out.len() < end && *at < src.len() {
        let n = src[*at] as i8;
        *at += 1;
        if n >= 0 {
            let take = (n as usize + 1).min(end - out.len()).min(src.len() - *at);
            out.extend_from_slice(&src[*at..*at + take]);
            *at += n as usize + 1;
        } else if n != -128 {
            let Some(&b) = src.get(*at) else { break };
            *at += 1;
            let take = (1 - n as isize) as usize;
            out.resize(out.len() + take.min(end - out.len()), b);
        }
    }
    *at = (*at).min(src.len());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A folder of its own for a test.
    pub fn folder(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("coxswain-pictures-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An old picture inside a zip is decoded, its facts read and its PNG made from the bytes
    /// the zip unpacks, with no copy of it on the disk; a web picture's bytes make a grid tile
    /// in memory, and bytes that are no picture none.
    #[test]
    #[cfg(feature = "old_formats")]
    fn a_picture_inside_an_archive_is_read_from_memory() {
        let d = folder("inside");
        let ppm = d.join("a.ppm");
        std::fs::write(&ppm, b"P6\n4 2\n255\n\xff\0\0\0\xff\0\0\0\xff\xff\xff\xff\xff\0\0\0\xff\0\0\0\xff\xff\xff\xff").unwrap();
        let zip = d.join("pics.zip");
        crate::archive::create(&zip, std::slice::from_ref(&ppm)).unwrap();
        let inner = zip.join("a.ppm");
        let peek = crate::helper::folder()
            .unwrap()
            .join(format!("peek-{:?}", std::thread::current().id()))
            .join(crate::spill::run());
        let copies = || std::fs::read_dir(&peek).map_or(0, |r| r.count());
        let before = copies();
        assert!(readable(&inner), "told by its first bytes, from the zip");
        let p = decode(&inner, 0).unwrap();
        assert_eq!((p.image.width(), p.image.height(), p.pages), (4, 2, 1));
        assert_eq!(facts(&inner), facts(&ppm));
        let out = d.join("a.png");
        assert_eq!(png(&inner, None, 0, 2048, &out), Ok(Some(1)));
        assert!(out.is_file());
        assert_eq!(copies(), before, "no copy of it on the disk");
        // A grid's tile: a PNG of at most the side asked for.
        let mut big = Vec::new();
        DynamicImage::ImageRgba8(RgbaImage::new(600, 300))
            .write_to(&mut Cursor::new(&mut big), ImageFormat::Png)
            .unwrap();
        let tile = image::load_from_memory(&thumbnail(&big, 256).unwrap()).unwrap();
        assert_eq!((tile.width(), tile.height()), (256, 128));
        assert!(thumbnail(b"no picture at all", 256).is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A TIFF inside an archive is unpacked once for its picture, once for its facts, and not
    /// at all for a PNG made from bytes handed in. A spoiled one's error is no call for a copy
    /// (a copy would fail the same); a spoiled GeoTIFF's is, since GDAL reads it from a file.
    #[test]
    #[cfg(feature = "old_formats")]
    fn a_picture_inside_an_archive_is_unpacked_once() {
        let d = folder("unpacked-once");
        let tif = d.join("a.tif");
        DynamicImage::ImageRgba8(RgbaImage::new(3, 2))
            .save_with_format(&tif, ImageFormat::Tiff)
            .unwrap();
        // A directory with no entries, and one whose only entry is GeoTIFF's key directory.
        let spoiled = d.join("spoiled.tif");
        std::fs::write(&spoiled, b"II\x2a\x00\x08\x00\x00\x00\x00\x00").unwrap();
        let geo = d.join("geo.tif");
        std::fs::write(
            &geo,
            [
                &b"II\x2a\x00\x08\x00\x00\x00\x01\x00"[..],
                &34735u16.to_le_bytes(),
                &[0u8; 10],
            ]
            .concat(),
        )
        .unwrap();
        let zip = d.join("pics.zip");
        crate::archive::create(&zip, &[tif, spoiled, geo]).unwrap();
        let inner = zip.join("a.tif");
        let unpacked = |f: &dyn Fn()| {
            let before = crate::archive::heads();
            f();
            crate::archive::heads() - before
        };
        assert_eq!(
            unpacked(&|| assert_eq!(decode(&inner, 0).unwrap().image.dimensions(), (3, 2))),
            1
        );
        assert_eq!(unpacked(&|| assert!(facts(&inner).is_some())), 1);
        let out = d.join("a.png");
        assert_eq!(
            unpacked(&|| assert_eq!(png(&inner, None, 0, 2048, &out), Ok(Some(1)))),
            1
        );
        let bytes = crate::archive::head(&inner, INSIDE_MAX).unwrap().0;
        assert_eq!(
            unpacked(&|| assert_eq!(png(&inner, Some(&bytes), 0, 2048, &out), Ok(Some(1)))),
            0
        );
        let bytes = crate::archive::head(&zip.join("spoiled.tif"), INSIDE_MAX)
            .unwrap()
            .0;
        let e = png(&zip.join("spoiled.tif"), Some(&bytes), 0, 2048, &out).unwrap_err();
        assert!(!e.starts_with(NEEDS_COPY), "{e}");
        let bytes = crate::archive::head(&zip.join("geo.tif"), INSIDE_MAX)
            .unwrap()
            .0;
        assert!(
            png(&zip.join("geo.tif"), Some(&bytes), 0, 2048, &out)
                .unwrap_err()
                .starts_with(NEEDS_COPY)
        );
        assert_eq!(
            png(&zip.join("a.tif"), Some(b"not a TIFF"), 0, 2048, &out),
            Ok(None),
            "no picture of its kind"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    /// Every way of cutting and spoiling `bytes`: the reader must not panic on any, nor take long.
    pub fn hostile(bytes: &[u8], read: impl Fn(&[u8])) {
        for cut in (0..bytes.len()).step_by((bytes.len() / 64).max(1)) {
            read(&bytes[..cut]);
        }
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..300 {
            let mut b = bytes.to_vec();
            for _ in 0..4 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let i = (seed as usize) % b.len().max(1);
                if let Some(x) = b.get_mut(i) {
                    *x = (seed >> 32) as u8;
                }
            }
            read(&b);
        }
    }

    #[test]
    fn packbits_runs_and_literals_within_bounds() {
        let src = [2u8, 1, 2, 3, 0xfe, 9, 0x80, 0];
        let (mut at, mut out) = (0, vec![]);
        unpack_bits(&src, &mut at, &mut out, 100);
        assert_eq!(out, [1, 2, 3, 9, 9, 9]);
        let (mut at, mut out) = (0, vec![]);
        unpack_bits(&src, &mut at, &mut out, 4);
        assert_eq!(out, [1, 2, 3, 9], "never more than asked for");
        let (mut at, mut out) = (0, vec![]);
        unpack_bits(&[127, 1], &mut at, &mut out, 1000);
        assert_eq!(out, [1], "a literal run past the end stops there");
        assert_eq!(at, 2);
    }

    #[test]
    #[cfg(feature = "old_formats")]
    fn tiff_pages_are_found_and_shown_one_by_one() {
        let d = folder("tiff");
        // Two pages of 2×1 grey pixels, by hand: header, then each page's directory.
        let page = |at: u32, next: u32, value: u8| -> Vec<u8> {
            let mut v = vec![];
            let entry = |tag: u16, kind: u16, count: u32, val: u32| -> Vec<u8> {
                [
                    tag.to_le_bytes().to_vec(),
                    kind.to_le_bytes().to_vec(),
                    count.to_le_bytes().to_vec(),
                    val.to_le_bytes().to_vec(),
                ]
                .concat()
            };
            let data = at + 2 + 8 * 12 + 4;
            v.extend(8u16.to_le_bytes());
            for e in [
                entry(256, 3, 1, 2),
                entry(257, 3, 1, 1),
                entry(258, 3, 1, 8),
                entry(259, 3, 1, 1),
                entry(262, 3, 1, 1),
                entry(273, 4, 1, data),
                entry(278, 3, 1, 1),
                entry(279, 4, 1, 2),
            ] {
                v.extend(e);
            }
            v.extend(next.to_le_bytes());
            v.extend([value, value]);
            v
        };
        let first = 8u32;
        let p1 = page(first, 0, 0);
        let second = first + p1.len() as u32;
        let mut bytes = b"II*\0".to_vec();
        bytes.extend(first.to_le_bytes());
        bytes.extend(page(first, second, 10));
        bytes.extend(page(second, 0, 200));
        let p = d.join("two.tif");
        std::fs::write(&p, &bytes).unwrap();
        assert_eq!(tiff_pages(&bytes).len(), 2);
        // The same with seeks, over the file: what facts reads, never the whole file.
        let mut f = std::fs::File::open(&p).unwrap();
        assert_eq!(
            tiff_pages_in(&mut f, bytes.len() as u64),
            tiff_pages(&bytes)
        );
        let a = decode(&p, 0).unwrap();
        let b = decode(&p, 1).unwrap();
        assert_eq!(
            (a.pages, a.image.dimensions(), a.image.get_pixel(0, 0)[0]),
            (2, (2, 1), 10)
        );
        assert_eq!(b.image.get_pixel(1, 0)[0], 200, "the second page");
        assert_eq!(
            decode(&p, 9).unwrap().image.get_pixel(0, 0)[0],
            200,
            "past the last: the last"
        );
        let f = facts(&p).unwrap();
        assert!(f.iter().any(|(_, v)| v == "2"), "{f:?}");
        let out = d.join("out.png");
        assert_eq!(png(&p, None, 1, 2048, &out).unwrap(), Some(2));
        assert!(std::fs::read(&out).unwrap().starts_with(b"\x89PNG"));
        // A directory that points at itself ends the list.
        let mut looped = bytes.clone();
        let next_at = first as usize + 2 + 8 * 12;
        looped[next_at..next_at + 4].copy_from_slice(&first.to_le_bytes());
        assert_eq!(tiff_pages(&looped).len(), 1);
        hostile(&bytes, |b| {
            std::fs::write(&p, b).unwrap();
            let _ = decode(&p, 1);
            let _ = facts(&p);
        });
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    #[cfg(feature = "old_formats")]
    fn crate_formats_and_their_facts() {
        let d = folder("lib");
        let p = d.join("a.ppm");
        std::fs::write(&p, b"P6\n2 1\n255\n\xff\0\0\0\xff\0").unwrap();
        let pic = decode(&p, 0).unwrap();
        assert_eq!(pic.image.get_pixel(1, 0).0, [0, 255, 0, 255]);
        let f = facts(&p).unwrap();
        assert_eq!(f[0].1, "Netpbm");
        assert!(f[1].1.contains('2') && f[1].1.contains('1'));
        let q = d.join("a.qoi");
        let mut qoi = b"qoif".to_vec();
        qoi.extend(1u32.to_be_bytes());
        qoi.extend(1u32.to_be_bytes());
        qoi.extend([4, 0, 0xfe, 10, 20, 30, 0, 0, 0, 0, 0, 0, 0, 1]);
        std::fs::write(&q, &qoi).unwrap();
        assert_eq!(
            decode(&q, 0).unwrap().image.get_pixel(0, 0).0,
            [10, 20, 30, 255]
        );
        // A `.hdr` that is another program's header is no picture: shown as text.
        let h = d.join("scan.hdr");
        std::fs::write(&h, "ENVI\nsamples = 10\n").unwrap();
        assert!(facts(&h).is_none() && decode(&h, 0).is_err() && named(&h));
        assert!(
            limits().max_alloc <= Some(512 << 20),
            "no more than 512 MB for one picture"
        );
        // Too many pixels are refused before they are made.
        let big = d.join("big.pgm");
        std::fs::write(&big, b"P5\n100000 100000\n255\n").unwrap();
        assert!(decode(&big, 0).unwrap_err().contains("100000"));
        hostile(&qoi, |b| {
            std::fs::write(&q, b).unwrap();
            let _ = decode(&q, 0);
        });
        std::fs::remove_dir_all(d).unwrap();
    }
}
