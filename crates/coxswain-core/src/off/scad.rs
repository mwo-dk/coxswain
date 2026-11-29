//! The openscad module left out of the build (`scad.rs`): no file is a model, and nothing is
//! made. What `media`'s pipeline and the menus call, and nothing more.

use std::path::Path;

use crate::media::{How, Run};

pub const OPENSCAD: &str = "openscad";

pub fn is_model(_: &Path) -> bool {
    false
}

pub(crate) fn manifold(_: &How) -> bool {
    false
}

pub(crate) fn picture_of(_: &mut Run, _: bool) -> Result<String, String> {
    Err(crate::modules::not_built("openscad"))
}

pub(crate) fn export(_: &mut Run, _: bool, _: &str, _: bool) -> Result<(), String> {
    Err(crate::modules::not_built("openscad"))
}
