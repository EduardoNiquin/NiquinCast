//! What a program says to the user in front of its console, because they
//! asked for it: a list, or a code to type elsewhere.
//!
//! It is an event with the target [`TARGET`], which [`crate::logging`] shows
//! on the console whatever its filter is, and never writes to the log file:
//! a file that is kept, and sent to others to look at, is no place for a
//! secret.

use std::fmt;

/// Log target of what is said to the user alone.
pub const TARGET: &str = "cast::console";

/// Says `text` to the user of the console.
pub fn say(text: impl fmt::Display) {
    tracing::info!(target: TARGET, "{text}");
}
