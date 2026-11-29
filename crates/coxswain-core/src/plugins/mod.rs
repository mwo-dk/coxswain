//! Plugins (#863): readers of file formats Coxswain does not read itself, as sealed WebAssembly
//! components or, later, separate programs. Behind the cargo feature `plugins`, off by default
//! until #1206: no release carries it yet.
//!
//! The contract is `wit/plugin.wit` in this crate.

pub mod manifest;
