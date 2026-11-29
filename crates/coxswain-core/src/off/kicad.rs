//! The kicad module left out of the build (`kicad.rs`): no file is KiCad's, and nothing is
//! made. What `media`'s pipeline and the menus call, and nothing more.

use std::path::Path;

use crate::media::Run;

pub const KICAD: &str = "kicad";

pub fn is_kicad(_: &Path) -> bool {
    false
}

/// None: there is nothing to export to.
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

    pub(crate) fn result_ending(self, _: &Path) -> &'static str {
        match self {}
    }
}

pub(crate) fn preview(_: &mut Run, _: &Path, _: &str) -> Result<(), String> {
    Err(crate::modules::not_built("kicad"))
}

pub(crate) fn thumbnail(_: &mut Run, _: &Path) -> Result<String, String> {
    Err(crate::modules::not_built("kicad"))
}

pub(crate) fn export(_: &mut Run, _: &Path, to: To, _: &str) -> Result<(), String> {
    match to {}
}
