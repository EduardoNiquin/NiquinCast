//! How two machines that share no address find each other: through a server
//! that both can reach, which their user runs.
//!
//! - A host that wants to be found stays connected to the [`Server`]
//!   ([`Presence`]).
//! - A client asks for the host by its fingerprint ([`find`]).
//! - If the host knows the client, each is given one end of a pipe, which the
//!   server carries: few bytes, for some seconds.
//! - Or, if the user of the server wants that and the host is theirs, each is
//!   given one end of a [relay](Relayed), through which the server passes on
//!   whatever the two say, up to a rate (ADR 0072).
//!
//! A host that pairs is given a [`ShortName`] for as long as it does, by which a
//! client asks for it that does not know it yet ([`find_by_name`], ADR 0085).
//!
//! What the two say through the pipe is for the transport, which speaks TLS
//! or QUIC in there and trusts the server with nothing. All three prove to each other
//! who they are with the identities they have. The messages are in
//! `docs/protocol.md`; why it is so, in ADR 0070.
//!
//! The calls of this crate are synchronous. What they need of an async
//! runtime they keep to themselves, but for the ends of a pipe, which have to
//! be read and written inside one, whichever it is.

mod address;
mod backend;
mod carry;
mod client;
mod host;
mod line;
mod message;
mod met;
mod name;
#[cfg(test)]
mod nonsense;
mod reach;
mod relay;
mod server;

pub use self::address::{InvalidServerAddress, ServerAddress};
pub use self::client::{FindError, Introduction, find, find_by_name};
pub use self::host::{Presence, PresenceError, Strangers};
pub use self::met::Met;
pub use self::name::{InvalidShortName, ShortName};
pub use self::reach::ReachError;
pub use self::relay::{RelayError, Relayed};
pub use self::server::{Relaying, Server, ServerError};
