//! How two machines that share no address find each other: through a server
//! that both can reach, which their user runs.
//!
//! - A host that wants to be found stays connected to the [`Server`]
//!   ([`Presence`]).
//! - A client asks for the host by its fingerprint ([`find`]).
//! - If the host knows the client, each is given one end of a pipe, which the
//!   server carries: few bytes, for some seconds.
//!
//! What the two say through the pipe is for the transport, which speaks TLS
//! in there and trusts the server with nothing. All three prove to each other
//! who they are with the identities they have. The messages are in
//! `docs/protocol.md`; why it is so, in ADR 0070.
//!
//! The calls of this crate are synchronous. What they need of an async
//! runtime they keep to themselves, but for the ends of a pipe, which have to
//! be read and written inside one, whichever it is.

mod address;
mod carry;
mod client;
mod host;
mod line;
mod message;
#[cfg(test)]
mod nonsense;
mod reach;
mod server;

pub use self::address::{InvalidServerAddress, ServerAddress};
pub use self::client::{FindError, Introduction, find};
pub use self::host::{Presence, PresenceError};
pub use self::reach::ReachError;
pub use self::server::{Server, ServerError};
