//! Audio implementations.

pub mod null;
#[cfg(feature = "opus")]
pub mod opus;
pub mod raw;
pub mod synthetic;
