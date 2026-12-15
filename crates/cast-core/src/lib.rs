//! Shared foundations used by every NiquinCast crate.
//!
//! This crate must stay small and free of platform-specific code: every other
//! crate in the workspace depends on it.

pub mod logging;
pub mod metrics;
