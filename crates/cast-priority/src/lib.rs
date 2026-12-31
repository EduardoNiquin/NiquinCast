//! Puts the threads that a stream waits for before those of other programs, so
//! that a game or a browser that keeps every processor busy does not hold a
//! frame up.
//!
//! Only as far as a system lets a user without rights: one that refuses leaves
//! the threads as they were. See ADR 0089.

pub mod backend;

/// Why no thread can be put first.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PriorityError {
    /// This build has no way of asking this system.
    #[error("this build cannot put threads first on this system")]
    Unavailable,
    /// The system does not let this program.
    #[error("the system puts no thread of this program first")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}
