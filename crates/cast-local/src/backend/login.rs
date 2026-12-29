//! What starts programs when a user logs in.

#[cfg(any(windows, test))]
mod run_list;
#[cfg(target_os = "linux")]
mod systemd;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use self::systemd::{set, state};
#[cfg(windows)]
pub(crate) use self::windows::{set, state};
