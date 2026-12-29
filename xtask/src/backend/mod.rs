//! What a gate needs of the operating system.
//!
//! Each system has a `Tree`: a program that was started, with everything it
//! starts in turn, all of which ends when the tree goes out of scope. And
//! each has a function `within_memory`, which has a program run within a
//! limit on memory as well as the machine can, and says how.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::{Tree, within_memory};
#[cfg(target_os = "windows")]
pub(crate) use windows::{Tree, within_memory};
