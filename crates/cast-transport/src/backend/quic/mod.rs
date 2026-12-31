//! QUIC transport: UDP, encrypted and authenticated with TLS 1.3.
//!
//! The host listens with a [`QuicListener`] and proves an [`Identity`]; a
//! client calls [`connect`] with the [`Fingerprint`] of the host it expects
//! and refuses any other. A client proves an identity of its own, and its
//! host is told which ([`Accepted`](crate::Accepted)): who may come in is
//! not for the transport to decide (ADR 0044). To pair with a host it does
//! not know yet, a client calls [`meet`] (ADR 0064).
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
//! 0065). If it is the way by that address that is lost, that one is made
//! again (ADR 0091). Whoever sends and receives sees none of it but messages that were
//! lost, as unreliable ones may be.
//!
//! Two that share no address at all open such a path with the help of
//! somebody that both reach, whom they need not trust: [`connect_introduced`]
//! and [`Introducer`] (ADR 0070). If that somebody carries datagrams between
//! them, they connect through it first, and go over to a direct path when one
//! opens (ADR 0072).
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
mod inbox;
mod introduced;
mod line;
mod link;
mod listener;
mod loss;
mod outgoing;
mod patience;
mod prompt;
mod queue;
mod queueing;
mod receiver;
mod relayed;
mod reliable;
mod repair;
mod sender;
mod socket;
mod standstill;
mod tls;
mod waiting_room;
mod ways;

#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use cast_identity::tls::RefusedIdentity;
use cast_identity::{Fingerprint, Identity};

pub use self::direct::Direct;
pub use self::introduced::{Introducer, connect_introduced};
use self::link::Endpoint;
pub use self::listener::QuicListener;
use self::ways::{Again, First, Search};
use crate::{Connection, ReceiveLimits, Route, TransportError};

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
/// any of the addresses, with what went wrong at each,
/// [`TransportError::AnotherHost`] when another one is there, and
/// [`TransportError::Setup`] when no local socket can be opened.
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

/// Like [`connect`], to a host whose identity is not known: whoever answers
/// is accepted, and the fingerprint of what they proved is returned.
///
/// They may be anybody, also somebody between this machine and the host.
/// Nothing is to be said on such a connection but what finds out who it is,
/// as [pairing](https://github.com/EduardoNiquin/NiquinCast/blob/main/docs/adr/0064-pairing.md)
/// does.
///
/// # Errors
///
/// Those of [`connect`], but that the host is not the expected one.
pub fn meet(
    addresses: impl IntoIterator<Item = SocketAddr>,
    identity: &Identity,
    limits: ReceiveLimits,
) -> Result<(Connection, Fingerprint), TransportError> {
    first_reachable(addresses, |address| {
        tracing::info!(%address, "connecting to a host that is not known yet");
        let (config, _) = tls::client(None, identity, limits, false)?;
        let (endpoint, connection) = reach(address, config)?;
        let Some(proved) = tls::proved_by(&connection) else {
            let reason = "the host proved no identity".to_owned();
            return Err(TransportError::Connect(reason));
        };
        let timeout = config::STALL_TIMEOUT;
        let route = Route::default();
        let connection = link::establish(&endpoint, connection, limits, timeout, route);
        Ok((connection, proved))
    })
}

/// Like [`connect`], and has the connection look for a `direct` path to the
/// host, which it goes over to if the host helps to find it and it is the
/// faster of the two, for as long as it works. While there is none it is
/// looked for again, less and less often.
///
/// Nobody waits for that: the connection is there at once, by the address.
/// Where that takes less than [`Going::FAR`](cast_core::going::Going::FAR)
/// there and back, no path is looked for. The host helps if it was told to,
/// with [`QuicListener::bind_with_direct_paths`]; if it was not, the
/// [`Route`] says so.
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
/// connection made, or what every one of them failed with. That another host
/// is at one of them says more than that nobody is at the others.
fn first_reachable<T>(
    addresses: impl IntoIterator<Item = SocketAddr>,
    mut connect: impl FnMut(SocketAddr) -> Result<T, TransportError>,
) -> Result<T, TransportError> {
    let mut failures = Vec::new();
    let mut another = None;
    for address in addresses {
        match connect(address) {
            Ok(connection) => return Ok(connection),
            Err(TransportError::Connect(reason)) => failures.push(format!("{address}: {reason}")),
            Err(refused @ TransportError::AnotherHost { .. }) => another = Some(refused),
            // Not about this address: the next one would fare no better.
            Err(other) => return Err(other),
        }
    }

    if let Some(refused) = another {
        return Err(refused);
    }
    if failures.is_empty() {
        failures.push("there is no address to connect to".to_owned());
    }
    Err(TransportError::Connect(failures.join("; ")))
}

/// Opens an endpoint and connects it with `config` to whoever listens on
/// `address`.
fn reach(
    address: SocketAddr,
    config: quinn::ClientConfig,
) -> Result<(Arc<Endpoint>, quinn::Connection), TransportError> {
    let local_address: SocketAddr = match address {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let endpoint = Endpoint::open(local_address, None)?;
    let connected = endpoint.runtime.block_on(async {
        let connecting = endpoint.quic.connect_with(config, address, SERVER_NAME);
        let connecting = connecting.map_err(|error| error.to_string())?;
        connecting.await.map_err(|end| line::in_words(&end))
    });
    let connection = connected.map_err(TransportError::Connect)?;
    Ok((endpoint, connection))
}

fn connect_to(
    address: SocketAddr,
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
    direct: Option<&Direct>,
) -> Result<Connection, TransportError> {
    let (config, refused) = tls::client(Some(host), identity, limits, direct.is_some())?;
    let (endpoint, connection) =
        reach(address, config).map_err(|error| refusal_of(&refused, host).unwrap_or(error))?;

    let route = Route::default();
    if let Some(direct) = direct {
        if direct::is_wanted_by_both(&connection) {
            let over_it = tls::client(Some(host), identity, limits, false)?.0;
            let again = tls::client_again(host, identity, limits)?;
            let quic = endpoint.quic.clone();
            let again = Again::for_one_that_began(&connection, quic, address, again);
            let (connection, _) = ways::establish(
                &endpoint,
                First::Given(connection),
                Search::by_the_client(direct.clone(), over_it, again),
                limits,
                config::STALL_TIMEOUT,
            );
            return Ok(connection);
        }
        tracing::info!("the host was told not to look for direct paths");
        route.is_declined();
    }
    Ok(link::establish(
        &endpoint,
        connection,
        limits,
        config::STALL_TIMEOUT,
        route,
    ))
}

/// What becomes of a host that was `refused` because it is not the one that
/// was `expected`, if it was.
fn refusal_of(refused: &RefusedIdentity, expected: Fingerprint) -> Option<TransportError> {
    let proved = *refused.get()?;
    Some(TransportError::AnotherHost { proved, expected })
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
    fn another_host_at_one_address_is_told_rather_than_silence_at_the_next() {
        let [proved, expected] = [1, 2].map(|number| Fingerprint::from([number; 32]));

        let reached = first_reachable([FIRST, SECOND], |address| {
            if address == FIRST {
                Err(TransportError::AnotherHost { proved, expected })
            } else {
                nobody_home::<()>()
            }
        });

        let Err(TransportError::AnotherHost { proved: by, .. }) = reached else {
            panic!("connecting gave {reached:?}");
        };
        assert_eq!(by, proved);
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
