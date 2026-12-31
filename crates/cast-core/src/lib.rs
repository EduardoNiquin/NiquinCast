//! Shared foundations used by every NiquinCast crate.
//!
//! This crate must stay small and free of platform-specific code: any crate in
//! the workspace may depend on it.

pub mod ability;
pub mod allowance;
pub mod answers;
pub mod app;
pub mod console;
pub mod displays;
pub mod going;
pub mod logging;
pub mod metrics;
pub mod origin;
pub mod paths;
pub mod trouble;
pub mod undo;
pub mod urgent;
