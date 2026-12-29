//! Windows.

pub(crate) mod installer;
mod memory;
mod tree;

pub(crate) use memory::within_memory;
pub(crate) use tree::Tree;
