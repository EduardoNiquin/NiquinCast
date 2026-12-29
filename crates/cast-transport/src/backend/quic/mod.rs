//! QUIC transport: UDP, encrypted and authenticated with TLS 1.3.
//!
//! The host listens with a [`QuicListener`] and proves an [`Identity`]; a
//! client calls [`connect`] with the [`Fingerprint`] of the host it expects
//! and refuses any other. A client proves an identity of its own, and its
//! host is told which ([`Accepted`](crate::Accepted)): what each client may do is for the
//! program to decide (ADR 0044).
//!
//! # How messages travel
//!
//! Reliable messages travel on one long-lived unidirectional QUIC stream of
//! each direction. Unreliable messages travel in QUIC datagrams, which are
//! never sent again: each is cut into fragments of a datagram each, and a
//! Reed-Solomon code adds parity, as much as the losses the connection
//! has lately seen call for, so that a message that lost some of its
//! datagrams is rebuilt at once from the others. One that lost more is
//! lost, and holds back no other. The exact layout is specified in
//! `docs/protocol.md`; why, in ADR 0030.
//!
//! # Blocking calls over an async runtime
//!
//! QUIC runs on an async runtime owned by this backend: one worker thread per
//! listener, or per outgoing connection. The traits of this crate are
//! synchronous, so sending blocks the caller until the message is handed to
//! QUIC, or for an unreliable one queued behind no more than a few others,
//! and incoming messages cross a bounded queue. The halves of a
//! connection must not be used or dropped from inside another async runtime.
//!
//! # Direct paths
//!
//! The address a client is given may lead to its host by a long way. Where
//! both sides were told to, they look for a shorter one between their
//! public addresses, through the routers of both, as [`Direct`] says and
//! ADR 0043 explains. When it stops working the connection goes on by the
//! address it was given, and by another direct path once one opens (ADR
//! 0065). Whoever sends and receives sees none of it but messages that were
//! lost, as unreliable ones may be.
//!
//! # A peer that stalls
//!
//! A peer that is silent is lost after the idle timeout. One that keeps its
//! connection alive but takes nothing of what waits for it, or acknowledges
//! nothing of what it was sent, is given up on after ten seconds of that,
//! and the connection ends as lost. A peer that is merely slow is waited
//! for: every bit of progress starts the ten seconds again.

mod assembly;
mod code;
mod config;
mod congestion;
mod datagrams;
mod direct;
mod fragment;
mod identity;
mod inbox;
mod line;
mod link;
mod listener;
mod loss;
mod outgoing;
mod patience;
mod prompt;
mod queueing;
mod receiver;
mod reliable;
mod repair;
mod sender;
mod socket;
mod tls;
mod waiting_room;
mod ways;

#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

pub use self::direct::Direct;
pub use self::identity::{Identity, IdentityError};
use self::link::Endpoint;
pub use self::listener::QuicListener;
use self::ways::Search;
use crate::{Connection, Fingerprint, ReceiveLimits, TransportError};

/// Name sent in the TLS handshake. Hosts are recognized by fingerprint, so it
/// carries no meaning.
const SERVER_NAME: &str = "niquincast";

/// Connects to the host that listens on one of `addresses`, to accept from
/// it messages within `limits`.
///
/// The addresses are tried in turn and the first that answers is used: a
/// name often resolves to several, and a host may listen on only one of
/// them. The connection is refused unless the host proves the identity
/// whose fingerprint is `host`. To the host this side proves `identity`.
///
/// # Errors
///
/// Returns [`TransportError::Connect`] when the host cannot be reached at
/// any of the addresses or is not the expected one, with what went wrong at
/// each, and [`TransportError::Setup`] when no local socket can be opened.
pub fn connect(
    addresses: impl IntoIterator<Item = SocketAddr>,
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
) -> Result<Connection, TransportError> {
    first_reachable(addresses, |address| {
        tracing::info!(%address, "connecting to the host");
        connect_to(address, host, identity, limits, None)
    })
}

/// Like [`connect`], and then looks for a `direct` path to the host, which
/// is used if the host helps to find it and it is the faster of the two, for
/// as long as it works. While there is none it is looked for again, less and
/// less often.
///
/// Looking takes a moment: where there is no such path, some seconds. The
/// host helps if it was told to, with
/// [`QuicListener::bind_with_direct_paths`].
///
/// # Errors
///
/// Those of [`connect`]. That no direct path is found is none.
pub fn connect_directly(
    addresses: impl IntoIterator<Item = SocketAddr>,
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
    direct: &Direct,
) -> Result<Connection, TransportError> {
    first_reachable(addresses, |address| {
        tracing::info!(%address, "connecting to the host");
        connect_to(address, host, identity, limits, Some(direct))
    })
}

/// Tries `connect` on each of `addresses` in turn and returns the first
/// connection made, or what every one of them failed with.
fn first_reachable<T>(
    addresses: impl IntoIterator<Item = SocketAddr>,
    mut connect: impl FnMut(SocketAddr) -> Result<T, TransportError>,
) -> Result<T, TransportError> {
    let mut failures = Vec::new();
    for address in addresses {
        match connect(address) {
            Ok(connection) => return Ok(connection),
            Err(TransportError::Connect(reason)) => failures.push(format!("{address}: {reason}")),
            // Not about this address: the next one would fare no better.
            Err(other) => return Err(other),
        }
    }

    if failures.is_empty() {
        failures.push("there is no address to connect to".to_owned());
    }
    Err(TransportError::Connect(failures.join("; ")))
}

fn connect_to(
    address: SocketAddr,
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
    direct: Option<&Direct>,
) -> Result<Connection, TransportError> {
    let (config, refused) = tls::client(host, identity, limits, direct.is_some())?;
    let local_address: SocketAddr = match address {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let endpoint = Endpoint::open(local_address, None)?;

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

    if let Some(direct) = direct {
        if !direct::is_wanted_by_both(&connection) {
            tracing::info!("the host does not look for direct paths");
        } else {
            let over_it = tls::client(host, identity, limits, false)?.0;
            let found = direct::to_the_host(&connection, direct, over_it.clone());
            return Ok(ways::establish(
                &endpoint,
                connection,
                found,
                Search::Client(direct.clone(), Box::new(over_it)),
                limits,
                config::STALL_TIMEOUT,
            ));
        }
    }
    Ok(link::establish(
        &endpoint,
        connection,
        limits,
        config::STALL_TIMEOUT,
    ))
}

#[cfg(test)]
mod reaching {
    use std::net::IpAddr;

    use super::*;

    const FIRST: SocketAddr = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 1);
    const SECOND: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1);

    fn nobody_home<T>() -> Result<T, TransportError> {
        Err(TransportError::Connect("nobody home".to_owned()))
    }

    #[test]
    fn the_first_address_that_answers_is_used() {
        let mut tried = Vec::new();

        let reached = first_reachable([FIRST, SECOND], |address| {
            tried.push(address);
            Ok(address)
        });

        assert_eq!(reached.unwrap(), FIRST);
        assert_eq!(tried, [FIRST]);
    }

    #[test]
    fn an_address_that_does_not_answer_is_skipped() {
        let reached = first_reachable([FIRST, SECOND], |address| {
            if address == FIRST {
                nobody_home()
            } else {
                Ok(address)
            }
        });

        assert_eq!(reached.unwrap(), SECOND);
    }

    #[test]
    fn every_failure_is_reported_when_no_address_answers() {
        let reached = first_reachable([FIRST, SECOND], |_| nobody_home::<()>());

        let Err(TransportError::Connect(reasons)) = reached else {
            panic!("connecting gave {reached:?}");
        };
        assert_eq!(
            reasons,
            format!("{FIRST}: nobody home; {SECOND}: nobody home")
        );
    }

    #[test]
    fn no_address_at_all_is_reported() {
        let reached = first_reachable([], |_| Ok(()));

        assert!(
            matches!(&reached, Err(TransportError::Connect(reason)) if reason.contains("no address")),
            "connecting gave {reached:?}"
        );
    }

    #[test]
    fn a_failure_that_is_not_about_the_address_ends_the_search() {
        let mut tried = 0;

        let reached = first_reachable([FIRST, SECOND], |_| {
            tried += 1;
            Err::<(), _>(TransportError::Closed)
        });

        assert!(matches!(reached, Err(TransportError::Closed)));
        assert_eq!(tried, 1);
    }
}
