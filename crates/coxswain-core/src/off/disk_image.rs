//! The disk_images module left out of the build (`disk_image/read.rs`): no file is a disk
//! image, none opens like a folder, and 7-Zip is never asked. What the other code calls.

use serde::Serialize;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub fn set_open(_: bool) {}

pub fn open_on() -> bool {
    false
}

pub fn is_disk_image(_: &Path) -> bool {
    false
}

pub fn opens(_: &Path) -> bool {
    false
}

/// None: no image is read.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub enum Facts {}

pub fn facts(_: &Path) -> Option<Facts> {
    None
}

pub fn lines(x: &Facts) -> Vec<(String, String)> {
    match *x {}
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "line")]
pub enum Next {
    TurnOn,
}

pub fn next() -> Next {
    Next::TurnOn
}

pub fn next_line(_: &str, _: &str, _: &str) -> String {
    crate::modules::not_built("disk_images")
}

pub fn seven_zip() -> Option<PathBuf> {
    None
}

/// As `list` gives them, which is never.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub name: String,
    pub size: u64,
    pub dir: bool,
    pub modified: u64,
    pub link: bool,
}

pub(crate) fn was_cut(_: &Path) -> bool {
    false
}

pub(crate) fn list(_: &Path) -> io::Result<Vec<Entry>> {
    Err(io::Error::other(crate::modules::not_built("disk_images")))
}

pub(crate) fn read_file(
    _: &Path,
    _: &str,
    _: u64,
    _: &mut dyn FnMut(&mut dyn Read) -> io::Result<()>,
) -> io::Result<()> {
    Err(io::Error::other(crate::modules::not_built("disk_images")))
}

pub(crate) fn copy_tree(_: &Path, _: &str, _: &[Entry], _: &Path) -> io::Result<()> {
    Err(io::Error::other(crate::modules::not_built("disk_images")))
}

pub fn read_only() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        crate::t!("disk_image.read_only"),
    )
}
