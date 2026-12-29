//! Who a machine is, which others it knows, and how two of them come to
//! know each other.
//!
//! A machine proves an [`Identity`] and is known to others by the
//! [`Fingerprint`] of it. A host keeps which clients it knows and what each
//! may do ([`KnownClients`]); a client keeps which host it knows at which
//! address ([`KnownHosts`]). [`Guests`] is what a host asks who may come in,
//! and what it pairs with a new client through: it invites one with a
//! [`Code`], which the user carries to the client.
//!
//! How an identity is proved over TLS is in [`tls`], for whatever crate
//! carries it. This one says nothing over a network and opens no connection:
//! which messages two machines exchange is for the session. See ADR 0064.

mod backend;
mod code;
mod exchange;
mod fingerprint;
mod guests;
mod identity;
mod known_clients;
mod known_hosts;
pub mod private;
mod store;
pub mod tls;

pub use self::code::{Code, InvalidCode, NoRandomness};
pub use self::exchange::{AwaitedProof, ClientExchange, InvalidShare, Parties, Proof, Share};
pub use self::fingerprint::{Fingerprint, InvalidFingerprint};
pub use self::guests::{Answered, Guests, Invited, Paired, TurnedAway};
pub use self::identity::{Identity, IdentityError};
pub use self::known_clients::{KnownClient, KnownClients, Rights};
pub use self::known_hosts::{KnownHost, KnownHosts};
pub use self::store::{ForgetError, StoreError};
