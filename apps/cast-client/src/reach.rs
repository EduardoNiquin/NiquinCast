//! The ways from this machine to its host, for the first connection and for
//! each one after a connection was lost.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs};

use cast_identity::{Fingerprint, Identity};
use cast_rendezvous::ServerAddress;
use cast_session::{ClientPipeline, NoConnection};
use cast_transport::backend::quic::{self, Direct};
use cast_transport::{Connection, TransportError};

/// Where a host is, and who it is.
#[derive(Debug, Clone)]
pub(crate) struct Ways {
    /// Its address, as the user wrote it. What it leads to is looked up each
    /// time: this machine may be on another network by then.
    pub(crate) host: String,
    /// How a direct path is looked for beside these, unless the user has that
    /// turned off.
    pub(crate) direct: Option<Direct>,
    /// The server that finds the host too, if the user or the host itself named
    /// one.
    pub(crate) server: Option<ServerAddress>,
    /// The identity that the host has to prove.
    pub(crate) expected: Fingerprint,
    /// The one that this machine proves.
    pub(crate) identity: Identity,
}

impl Ways {
    /// Connects to the host at its address or, if there is a server, by that
    /// or through the server, whichever gets there first.
    pub(crate) fn connect(&self) -> Result<Connection, NoConnection> {
        let Some(server) = self.server.clone() else {
            return Ok(self.at_its_address()?);
        };
        let ways = self.clone();
        let at_its_address = move || ways.at_its_address();
        let (expected, identity) = (self.expected, self.identity.clone());
        let direct = self.direct.clone();
        let through_the_server = move || {
            let limits = ClientPipeline::RECEIVE_LIMITS;
            cast_session::find(&server, expected, &identity, |met| {
                quic::connect_introduced(met, expected, &identity, limits, direct.as_ref())
            })
        };
        Ok(cast_session::reach_either_way(
            at_its_address,
            through_the_server,
        )?)
    }

    fn at_its_address(&self) -> Result<Connection, TransportError> {
        let addresses = found_at(&self.host).map_err(|error| {
            TransportError::Connect(format!("the address leads nowhere from here: {error}"))
        })?;
        let (expected, identity) = (self.expected, &self.identity);
        let limits = ClientPipeline::RECEIVE_LIMITS;
        match &self.direct {
            Some(direct) => quic::connect_directly(addresses, expected, identity, limits, direct),
            None => quic::connect(addresses, expected, identity, limits),
        }
    }
}

/// The addresses that `host` leads to, as the user wrote it.
pub(crate) fn found_at(host: &str) -> io::Result<Vec<SocketAddr>> {
    Ok(host.to_socket_addrs()?.collect())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use cast_session::HostPipeline;
    use cast_transport::Listener;
    use cast_transport::backend::quic::QuicListener;

    use super::*;

    #[test]
    fn whether_a_path_is_looked_for_is_the_same_each_time_that_it_connects() {
        const PATIENCE: Duration = Duration::from_secs(20);
        let localhost = SocketAddr::from(([127, 0, 0, 1], 0));
        let host = Identity::generate().unwrap();
        let limits = HostPipeline::RECEIVE_LIMITS;
        let nowhere = || Direct::within_this_machine(Vec::new(), 0);
        let mut listener =
            QuicListener::bind_with_direct_paths(localhost, &host, limits, nowhere(), |_| true)
                .unwrap();

        for direct in [None, Some(nowhere())] {
            let is_declined = direct.is_none();
            let ways = Ways {
                host: listener.local_address().to_string(),
                direct,
                server: None,
                expected: host.fingerprint(),
                identity: Identity::generate().unwrap(),
            };
            // At first, and when it is back.
            for time in 0..2 {
                let _client = ways.connect().unwrap();
                let accepted = listener.accept(PATIENCE).unwrap();
                let going = accepted.connection.route.now();
                assert_eq!(going.is_path_declined, is_declined, "time {time}");
            }
        }
    }
}
