//! Which of the windows of a machine a client is.

use std::time::Duration;

/// Tells the windows of one client from each other.
///
/// All of them prove the same identity. A host streams to the one that its
/// user opened last, also when an older one connects after it because it had
/// lost its connection. It says so of itself, and has no more rights for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// The same for as long as the window is open, and drawn by lot.
    pub number: u64,
    /// How long ago it was opened.
    pub age: Duration,
}
