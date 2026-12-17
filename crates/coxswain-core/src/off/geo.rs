//! The geodata module left out of the build (`geo.rs`): no file is geodata, GDAL is never
//! asked, and nothing is made. What the other code calls, and nothing more.

use std::path::Path;

use crate::media::Run;

pub const GDAL: &str = "gdal";

pub fn is_vector(_: &Path) -> bool {
    false
}

pub fn is_geo(_: &Path) -> bool {
    false
}

pub fn is_geotiff(_: &Path) -> bool {
    false
}

pub(crate) fn geotiff_tags(_: &[u8]) -> bool {
    false
}

pub fn endings() -> std::collections::BTreeMap<&'static str, Vec<&'static str>> {
    Default::default()
}

/// None: there is nothing to convert to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {}

impl To {
    pub const ALL: [To; 0] = [];

    pub fn id(self) -> &'static str {
        match self {}
    }

    pub fn parse(_: &str) -> Option<To> {
        None
    }

    pub fn takes(self, _: &Path) -> bool {
        match self {}
    }

    pub(crate) fn result_ending(self) -> &'static str {
        match self {}
    }
}

pub(crate) const ENV: &[(&str, &str)] = &[];
pub(crate) const GDAL_LEAST: (u32, u32) = (3, 7);

pub(crate) fn too_old(_: &Path) -> Option<String> {
    None
}

pub(crate) fn map(_: &mut Run, _: &Path) -> Result<String, String> {
    Err(crate::modules::not_built("geodata"))
}

pub fn gpx_map(_: &Path) -> Result<String, String> {
    Err(crate::modules::not_built("geodata"))
}

pub fn facts(_: &crate::config::PreviewConfig, _: &Path) -> Vec<(String, String)> {
    vec![]
}

pub fn merge(out: &mut Vec<(String, String)>, more: Vec<(String, String)>) {
    out.extend(more);
}

pub(crate) fn convert(_: &mut Run, _: &Path, to: To, _: &str) -> Result<(), String> {
    match to {}
}
