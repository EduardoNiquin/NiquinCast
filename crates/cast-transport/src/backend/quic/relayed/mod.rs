//! A connection whose datagrams somebody else carries: a relay that both
//! machines can reach, where neither reaches the other.
//!
//! QUIC runs over it as over any network, and each side proves its identity
//! in it as ever. So the relay reads nothing of what it carries and can pass
//! for neither. The two look for a direct path meanwhile and go over to it,
//! with the relay as the first of their [`ways`]. See ADR 0072.

mod socket;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use cast_identity::{Fingerprint, Identity};
use quinn::VarInt;
use tokio::time::timeout;

pub(super) use self::socket::Socket;
use super::config::{HANDSHAKE_TIMEOUT, STALL_TIMEOUT, transport_within};
use super::direct::{self, Direct, Offer};
use super::link::{self, Aside, Endpoint};
use super::waiting_room::{Client, Moves};
use super::ways::{self, First, Search};
use super::{SERVER_NAME, refusal_of, tls};
use crate::{Connection, ReceiveLimits, Relay, TransportError};

/// Where QUIC takes the peer to be. It asks for an address, and there is none
/// here: this one is for documentation, and so nobody's.
const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 443);

/// How long a client waits for the host to answer, which is at the relay by
/// then.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Connects through `relay` to the host that proves `host`, and looks for a
/// `direct` path to it from then on.
pub(super) fn connect(
    relay: Relay,
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
    direct: &Direct,
) -> Result<Connection, TransportError> {
    let (mut config, refused) = tls::client(Some(host), identity, limits, true)?;
    config.transport_config(transport_within(limits, Some(relay.rate / 8)));
    let runtime = Endpoint::runtime()?;
    let endpoint = Endpoint::relayed(Socket::over(relay), runtime, None)?;
    let connected = endpoint.runtime.block_on(async {
        let connecting = endpoint.quic.connect_with(config, PEER, SERVER_NAME);
        let connecting = connecting.map_err(|error| error.to_string())?;
        match timeout(ANSWER_TIMEOUT, connecting).await {
            Ok(connected) => connected.map_err(|error| error.to_string()),
            Err(_) => Err("the host does not answer through the relay".to_owned()),
        }
    });
    let connection = connected
        .map_err(|why| TransportError::Connect(refusal_of(&refused, host).unwrap_or(why)))?;

    if !direct::is_wanted_by_both(&connection) {
        // Every host that takes clients from a relay looks for direct paths.
        tracing::warn!("the host stays with the relay");
        return Ok(link::establish(
            &endpoint,
            connection,
            limits,
            STALL_TIMEOUT,
        ));
    }
    let over_a_path = tls::client(Some(host), identity, limits, false)?.0;
    let (connection, _) = ways::establish(
        &endpoint,
        First::Relayed(connection),
        None,
        Search::Client(direct.clone(), Box::new(over_a_path)),
        limits,
        STALL_TIMEOUT,
    );
    Ok(connection)
}

/// The client that comes through `relay`, which is accepted with `config` if
/// the `offer` is for it.
pub(super) fn accept(
    relay: Relay,
    mut config: quinn::ServerConfig,
    limits: ReceiveLimits,
    offer: &Arc<Offer>,
) -> Option<Client> {
    config.transport_config(transport_within(limits, Some(relay.rate / 8)));
    let runtime = Endpoint::runtime().ok()?;
    let endpoint = Endpoint::relayed(Socket::over(relay), runtime, Some(config)).ok()?;
    let connection = endpoint.runtime.block_on(async {
        timeout(HANDSHAKE_TIMEOUT, direct::accept_only(&endpoint, PEER))
            .await
            .ok()?
    });
    let Some(connection) = connection else {
        tracing::debug!("nobody came through the relay");
        return None;
    };
    // The relay is for one client, and it is here.
    endpoint.quic.set_server_config(None);
    if !offer.is_for(&connection) || !direct::is_wanted_by_both(&connection) {
        tracing::debug!("whoever came through the relay is not known");
        return None;
    }
    // One search at a time.
    connection.set_max_concurrent_bi_streams(VarInt::from_u32(1));
    Some(Client {
        connection,
        endpoint: Some(Aside::keeping(endpoint)),
        moves: Some(Moves {
            search: Search::Host(Arc::clone(offer)),
            found: None,
            relayed: true,
        }),
    })
}

#[cfg(test)]
mod tests;
