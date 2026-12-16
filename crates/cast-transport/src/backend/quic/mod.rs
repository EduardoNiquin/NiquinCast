//! QUIC transport: UDP, encrypted and authenticated with TLS 1.3.
//!
//! The host listens with a [`QuicListener`] and proves an [`Identity`]; a
//! client calls [`connect`] with the [`Fingerprint`] of the host it expects
//! and refuses any other.
//!
//! # How messages travel
//!
//! Every message travels on a unidirectional QUIC stream opened by its
//! sender: one long-lived stream carries every reliable message of a
//! direction, and each unreliable message gets a stream of its own. The
//! exact layout is specified in `docs/protocol.md`.
//!
//! An unreliable message on its own stream is never held back by an earlier
//! one that lost a packet, which is the property that class exists for. A
//! lost packet still delays the message it belongs to until QUIC retransmits
//! it; carrying such messages on datagrams with error correction is future
//! work that this mapping does not preclude.
//!
//! # Blocking calls over an async runtime
//!
//! QUIC runs on an async runtime owned by this backend: one worker thread per
//! listener, or per outgoing connection. The traits of this crate are
//! synchronous, so sending blocks the caller until the message is handed to
//! QUIC, and incoming messages cross a bounded queue. The halves of a
//! connection must not be used or dropped from inside another async runtime.
//!
//! # A peer that stalls
//!
//! A peer that is silent is lost after the idle timeout. One that keeps its
//! connection alive but takes nothing of what waits for it, or acknowledges
//! nothing of what it was sent, is given up on after ten seconds of that,
//! and the connection ends as lost. A peer that is merely slow is waited
//! for: every bit of progress starts the ten seconds again.

mod config;
mod identity;
mod in_flight;
mod link;
mod listener;
mod receiver;
mod sender;
mod tls;
mod waiting_room;

#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

pub use self::identity::{Fingerprint, Identity, IdentityError, InvalidFingerprint};
use self::link::Endpoint;
pub use self::listener::QuicListener;
use crate::{Connection, ReceiveLimits, TransportError};

/// Name sent in the TLS handshake. Hosts are recognized by fingerprint, so it
/// carries no meaning.
const SERVER_NAME: &str = "niquincast";

/// Connects to the host listening on `address`, to accept from it messages
/// within `limits`.
///
/// The connection is refused unless the host proves the identity whose
/// fingerprint is `host`.
///
/// # Errors
///
/// Returns [`TransportError::Connect`] when the host cannot be reached or is
/// not the expected one, and [`TransportError::Setup`] when no local socket
/// can be opened.
pub fn connect(
    address: SocketAddr,
    host: Fingerprint,
    limits: ReceiveLimits,
) -> Result<Connection, TransportError> {
    let (config, refused) = tls::client(host)?;
    let local_address: SocketAddr = match address {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let endpoint = Endpoint::open(|| quinn::Endpoint::client(local_address))?;

    let connect_error = |error: &dyn std::fmt::Display| {
        TransportError::Connect(match refused.get() {
            Some(proved) => format!("the host proved the identity {proved}, not {host}"),
            None => error.to_string(),
        })
    };
    let connection = endpoint.runtime.block_on(async {
        let connecting = endpoint
            .quic
            .connect_with(config, address, SERVER_NAME)
            .map_err(|error| connect_error(&error))?;
        connecting.await.map_err(|error| connect_error(&error))
    })?;
    Ok(link::establish(
        &endpoint,
        connection,
        limits,
        config::STALL_TIMEOUT,
    ))
}
