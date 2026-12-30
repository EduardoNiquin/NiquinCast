//! What a host offers the clients that look for a direct path.

use std::fmt;

use cast_identity::Fingerprint;

use super::super::tls;
use super::Direct;

/// The help of a host with direct paths, for the clients it knows.
pub(in super::super) struct Offer {
    /// None for a host that was told to look for none.
    pub(super) direct: Option<Direct>,
    /// Whether it is for the client with this fingerprint.
    is_known: Box<dyn Fn(Fingerprint) -> bool + Send + Sync>,
    /// For the connections over those paths.
    pub(super) config: quinn::ServerConfig,
}

impl Offer {
    pub(in super::super) fn new(
        direct: Option<Direct>,
        is_known: impl Fn(Fingerprint) -> bool + Send + Sync + 'static,
        config: quinn::ServerConfig,
    ) -> Self {
        Self {
            direct,
            is_known: Box::new(is_known),
            config,
        }
    }

    /// Whether the host looks for direct paths at all.
    pub(in super::super) fn is_made(&self) -> bool {
        self.direct.is_some()
    }

    /// Whether the offer is for the client at the other end of `connection`,
    /// as of now: a client that was known may have been forgotten. It may
    /// look into a file, so it must not be called inside an async runtime.
    pub(in super::super) fn is_for(&self, connection: &quinn::Connection) -> bool {
        tls::proved_by(connection).is_some_and(|client| self.is_for_client(client))
    }

    /// The same of the client with the fingerprint `client`.
    pub(in super::super) fn is_for_client(&self, client: Fingerprint) -> bool {
        (self.is_known)(client)
    }
}

impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offer")
            .field("direct", &self.direct)
            .finish_non_exhaustive()
    }
}
