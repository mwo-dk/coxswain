//! Disk images: .dmg, .vhd, .vhdx, .vmdk, .qcow2, .vdi, .iso, .wim and raw .img files; and,
//! read the same way, CHM help files (.chm) and CBR comics (.cbr, a RAR).
//!
//! Their facts (format, disk size, size on disk, fixed or dynamic, the partition table, a
//! volume's label) are read here from their documented headers, in pure Rust, always. With
//! *Open disk images like folders* on (`[archive] disk_images`, off by default) they also open
//! like an archive, read-only: an installed 7-Zip lists them and copies single files or folders
//! out. Nothing is ever mounted, and nothing is ever written into an image. Search does not
//! read inside them.

use std::path::Path;

// ---------------------------------------------------------------- what is one

/// Endings that are disk images by their name alone.
const CLEAR: &[&str] = &[
    ".dmg", ".vhdx", ".vmdk", ".qcow2", ".qcow", ".vdi", ".iso", ".wim", ".chm", ".cbr",
];
/// Endings shared with other files (`.vhd` is VHDL source too, `.img` anything): a disk image
/// only when its content says so.
const SHARED: &[&str] = &[".vhd", ".img"];

fn ends(path: &Path, list: &[&str]) -> bool {
    let Some(n) = path.file_name().map(|n| n.as_encoded_bytes()) else {
        return false;
    };
    list.iter()
        .any(|e| n.len() > e.len() && n[n.len() - e.len()..].eq_ignore_ascii_case(e.as_bytes()))
}

/// Every ending a disk image may have, for the desktop app (the shared ones are checked with
/// `is_disk_image` before they are called one).
pub fn endings() -> Vec<&'static str> {
    CLEAR.iter().chain(SHARED).copied().collect()
}

/// A disk image (or CHM, CBR) by its name alone: not `.vhd` or `.img`.
pub fn sure(path: &Path) -> bool {
    ends(path, CLEAR)
}

/// A name a disk image may have; no file is read.
pub fn named(path: &Path) -> bool {
    ends(path, CLEAR) || ends(path, SHARED)
}

// What reads them: left out with the disk_images module, which leaves every file no disk image.
#[cfg(feature = "disk_images")]
#[path = "disk_image/read.rs"]
mod read;
#[cfg(not(feature = "disk_images"))]
#[path = "off/disk_image.rs"]
mod read;
pub use read::*;
