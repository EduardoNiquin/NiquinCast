//! Why a host does not stream to a client.

/// Why a host that greeted a client streams nothing to it, or nothing more.
///
/// It says what the client's user can do something about, and nothing of
/// the host that whoever reaches it could not find out anyway: what went
/// wrong on its side is in its own log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The host streams to another client, and to one at a time.
    Busy,
    /// The host has no screen to show: its user did not share it, or it
    /// could not be captured or encoded.
    NoScreen,
    /// The same client connected again, and the new connection took the
    /// place of this one.
    Replaced,
}
