//! What a gate, or an installer, needs of the operating system.
//!
//! Each system has a `Tree`: a program that was started, with everything it
//! starts in turn, all of which ends when the tree goes out of scope. And
//! each has a function `within_memory`, which has a program run within a
//! limit on memory as well as the machine can, and says how.
//!
//! Its module `installer` makes the installer of the system, and knows what is
//! built into the programs there besides crates.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::{Tree, installer, within_memory};
#[cfg(target_os = "windows")]
pub(crate) use windows::{Tree, installer, within_memory};
