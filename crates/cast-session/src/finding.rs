//! A host and a client that share no address, and find each other through a
//! server of their user's (ADR 0070).
//!
//! The server says who asks, and carries a few words or, where its user wants
//! that, the whole stream (ADR 0072). Which of its clients a host answers is
//! for its [`Guests`] to say, and how the two connect for the transport, which
//! the caller chose.

use std::sync::Arc;

use cast_identity::{Fingerprint, Guests, Identity};
use cast_rendezvous::{
    FindError, Introduction, Met, Presence, PresenceError, Relayed, ServerAddress,
};
use cast_transport::{Connection, Introduced, Relay, TransportError};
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
/// `meet` is given each of them that asks, and this side's end of what the
/// server carries to it, and has the transport connect to it there. It has to return at once.
///
/// # Errors
///
/// Returns a [`PresenceError`] when this side cannot begin. That the server
/// is not there is none: it is tried again.
pub fn be_found(
    server: ServerAddress,
    identity: &Identity,
    guests: &Arc<Guests>,
    meet: impl Fn(Fingerprint, Introduced<DuplexStream>) + Send + Sync + 'static,
) -> Result<Presence, PresenceError> {
    let guests = Arc::clone(guests);
    let is_known = move |client| guests.admits(client).is_some();
    Presence::begin(server, identity, is_known, move |client, met| {
        meet(client, introduced(met));
    })
}

/// Finds the host that proves `host` through `server`, as the client that
/// proves `identity`, and has the transport `connect` to it by what the server
/// carries between the two. If that was a pipe the server is not needed any
/// more once this returns.
///
/// # Errors
///
/// Returns a [`SearchError`] when the host is not found, or `connect` fails.
pub fn find(
    server: &ServerAddress,
    host: Fingerprint,
    identity: &Identity,
    connect: impl FnOnce(Introduced<Introduction>) -> Result<Connection, TransportError>,
) -> Result<Connection, SearchError> {
    let met = cast_rendezvous::find(server, host, identity)?;
    Ok(connect(introduced(met))?)
}

/// What the server gave this side, as the transport takes it.
fn introduced<P>(met: Met<P>) -> Introduced<P> {
    match met {
        Met::Pipe(pipe) => Introduced::Pipe(pipe),
        Met::Relay(Relayed {
            outgoing,
            incoming,
            rate,
        }) => Introduced::Relay(Relay {
            outgoing,
            incoming,
            rate,
        }),
    }
}
