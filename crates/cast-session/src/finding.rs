//! A host and a client that share no address, and find each other through a
//! server of their user's (ADR 0070).
//!
//! The server says who asks and carries a few words. Which of its clients a
//! host answers is for its [`Guests`] to say, and how the two connect for the
//! transport, which the caller chose.

use std::sync::Arc;

use cast_identity::{Fingerprint, Guests, Identity};
use cast_rendezvous::{FindError, Introduction, Presence, PresenceError, ServerAddress};
use cast_transport::{Connection, TransportError};
use tokio::io::DuplexStream;

/// Reasons why a client is not connected to a host through a server.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    /// The host was not found.
    #[error("the host was not found")]
    NotFound(#[from] FindError),
    /// The host was found, and there is no way to it, or it is another one.
    #[error("the host was found, and no connection to it came about")]
    NotReached(#[from] TransportError),
}

/// Has the clients that `guests` admit find the host that proves `identity`
/// through `server`, for as long as what is returned lives.
///
/// `meet` is given this side's end of the pipe to each of them, and has the
/// transport connect to it there. It has to return at once.
///
/// # Errors
///
/// Returns a [`PresenceError`] when this side cannot begin. That the server
/// is not there is none: it is tried again.
pub fn be_found(
    server: ServerAddress,
    identity: &Identity,
    guests: &Arc<Guests>,
    meet: impl Fn(DuplexStream) + Send + Sync + 'static,
) -> Result<Presence, PresenceError> {
    let guests = Arc::clone(guests);
    let is_known = move |client| guests.admits(client).is_some();
    Presence::begin(server, identity, is_known, meet)
}

/// Finds the host that proves `host` through `server`, as the client that
/// proves `identity`, and has the transport `connect` to it by the pipe
/// between the two. The server is not needed any more once this returns.
///
/// # Errors
///
/// Returns a [`SearchError`] when the host is not found, or `connect` fails.
pub fn find(
    server: &ServerAddress,
    host: Fingerprint,
    identity: &Identity,
    connect: impl FnOnce(Introduction) -> Result<Connection, TransportError>,
) -> Result<Connection, SearchError> {
    let pipe = cast_rendezvous::find(server, host, identity)?;
    Ok(connect(pipe)?)
}
