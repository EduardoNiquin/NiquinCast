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
    /// The host lost the graphics card that its screen was on, in the middle of
    /// a stream, as when a driver starts anew. The client may connect again at
    /// once.
    ScreenLost,
    /// The same client connected again, and the new connection took the
    /// place of this one.
    Replaced,
    /// The host does not know the client: the two were never paired, or the
    /// host has forgotten it, which may happen in the middle of a stream.
    Unpaired,
    /// The client came to pair with the host, which has no code to pair
    /// with: it shows none, or the one it showed was used, ran out or was
    /// guessed wrong too often.
    NotInviting,
    /// The client came to pair with the host with another code than the
    /// host has, or somebody is between the two.
    WrongCode,
    /// What the client may do was changed at the host while it was connected.
    /// It may connect again, and has the new rights then.
    RightsChanged,
}
