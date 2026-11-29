//! The neural_networks module left out of the build (`neural.rs`): no file is a model.

use std::path::Path;

pub fn named(_: &Path) -> bool {
    false
}

/// None: no model is read.
pub enum Model {}

pub fn read(_: &Path) -> Option<Model> {
    None
}
