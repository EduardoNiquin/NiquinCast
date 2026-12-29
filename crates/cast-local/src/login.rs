//! Whether a host starts by itself when the user of this machine logs in.
//!
//! The system does that, by a setting of the user that they can also change
//! outside of this program. So nothing is remembered here: the system is asked
//! what is set.

use std::io;

use crate::backend;

/// The option by which the window's program starts a host by the settings of its
/// user, and shows no window: what the system is told to run.
pub const ALLOW_ACCESS: &str = "--allow-access";

/// Whether a host starts when its user logs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtLogin {
    /// Whether it is set to.
    pub is_on: bool,
    /// What keeps it from starting, or from being set to, if anything does.
    pub obstacle: Option<Obstacle>,
}

/// What keeps a host from starting when its user logs in. None of it is for
/// this program to get around.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    /// The user has no session of systemd, which is what would start it.
    NoSystemd,
    /// What the system would start it by was not installed with this program.
    NotInstalled,
    /// The desktop does not say when it is there, so that the system would
    /// start it never.
    SilentDesktop,
    /// The system does not allow it, by the will of whoever administers it.
    Forbidden,
    /// The user has turned it off in the list that the system has of the
    /// programs that start.
    TurnedOff,
}

/// Asks the system how it is set. It may take a second.
///
/// # Errors
///
/// Returns what the system says when it does not tell.
pub fn state() -> io::Result<AtLogin> {
    backend::login::state()
}

/// Has a host start when its user logs in from now on if it `is_to_start`, or
/// no longer. Returns how it is set then, which need not be as it was wanted.
/// A host that runs goes on, and none is started now.
///
/// # Errors
///
/// Returns what the system says when it refuses, or does not tell.
pub fn set(is_to_start: bool) -> io::Result<AtLogin> {
    backend::login::set(is_to_start)?;
    state()
}
