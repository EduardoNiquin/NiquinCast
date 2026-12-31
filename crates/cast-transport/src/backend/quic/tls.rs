//! TLS 1.3 for both ends of a connection over QUIC.

use std::sync::Arc;

use cast_identity::tls::{self, RefusedIdentity};
use cast_identity::{Fingerprint, Identity};
use quinn::crypto::rustls::{HandshakeData, QuicClientConfig, QuicServerConfig};
use rustls::pki_types::CertificateDer;

use super::config::transport;
use super::link::setup_error;
use crate::{ReceiveLimits, TransportError};

/// Application protocol both ends must name during the TLS handshake. The
/// number is the version of the way messages are carried over QUIC, as
/// `docs/protocol.md` specifies it; peers with different versions cannot
/// connect.
pub(super) const ALPN: &[u8] = b"niquincast/6";

/// The same protocol, named so by an end that looks for a direct path to
/// its peer before the first message. It is spoken when both ends name it.
pub(super) const DIRECT_ALPN: &[u8] = b"niquincast/6+direct";

/// What the two sides speak inside a pipe that somebody else carries between
/// them, to open a direct path for a connection of [`ALPN`].
pub(super) const INTRODUCED_ALPN: &[u8] = b"niquincast/6+introduced";

/// The same protocol, over a connection that takes the place of the first of a
/// stream that goes on. What is said on it first says of which.
const AGAIN_ALPN: &[u8] = b"niquincast/6+again";

/// The names an end offers or takes, the one it wants most first.
const fn protocols(direct: bool) -> &'static [&'static [u8]] {
    if direct {
        &[DIRECT_ALPN, ALPN]
    } else {
        &[ALPN]
    }
}

/// Settings for the end that accepts connections, proves `identity`, takes
/// messages within `limits` and may look for a `direct` path. It accepts any
/// client that proves an identity, whichever it is: [`proved_by`] says which.
pub(super) fn server(
    identity: &Identity,
    limits: ReceiveLimits,
    direct: bool,
) -> Result<quinn::ServerConfig, TransportError> {
    accepting(identity, limits, protocols(direct))
}

/// The same for the end of a host where its clients first come, and where those
/// that go on by a direct path may come again.
pub(super) fn listener(
    identity: &Identity,
    limits: ReceiveLimits,
) -> Result<quinn::ServerConfig, TransportError> {
    accepting(identity, limits, &[DIRECT_ALPN, ALPN, AGAIN_ALPN])
}

fn accepting(
    identity: &Identity,
    limits: ReceiveLimits,
    protocols: &[&[u8]],
) -> Result<quinn::ServerConfig, TransportError> {
    let tls = tls::server(identity, protocols).map_err(setup_error)?;
    let crypto = QuicServerConfig::try_from(tls).map_err(setup_error)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport(limits));
    Ok(config)
}

/// Settings for the end that connects, accepts only the host with the
/// fingerprint `host`, or any that proves an identity if there is none,
/// proves `identity` to it, takes messages within `limits` and may look for
/// a `direct` path.
pub(super) fn client(
    host: Option<Fingerprint>,
    identity: &Identity,
    limits: ReceiveLimits,
    direct: bool,
) -> Result<(quinn::ClientConfig, RefusedIdentity), TransportError> {
    let (tls, refused) = tls::client(host, identity, protocols(direct)).map_err(setup_error)?;
    Ok((over_quic(tls, limits)?, refused))
}

/// The same for a client that is back at the host with the fingerprint `host`,
/// for a stream that goes on.
pub(super) fn client_again(
    host: Fingerprint,
    identity: &Identity,
    limits: ReceiveLimits,
) -> Result<quinn::ClientConfig, TransportError> {
    let (tls, _) = tls::client(Some(host), identity, &[AGAIN_ALPN]).map_err(setup_error)?;
    over_quic(tls, limits)
}

/// Whether the client at the other end of `connection` says that it is back.
pub(super) fn is_back(connection: &quinn::Connection) -> bool {
    speaks(connection, AGAIN_ALPN)
}

/// Whether what both ends of `connection` named in the handshake is `protocol`.
pub(super) fn speaks(connection: &quinn::Connection, protocol: &[u8]) -> bool {
    connection
        .handshake_data()
        .and_then(|data| data.downcast::<HandshakeData>().ok())
        .is_some_and(|data| data.protocol.as_deref() == Some(protocol))
}

/// `tls` as the settings of a connection over QUIC.
fn over_quic(
    tls: rustls::ClientConfig,
    limits: ReceiveLimits,
) -> Result<quinn::ClientConfig, TransportError> {
    let crypto = QuicClientConfig::try_from(tls).map_err(setup_error)?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport(limits));
    Ok(config)
}

/// The identity the peer at the other end of `connection` proved in the
/// handshake, if it proved one.
pub(super) fn proved_by(connection: &quinn::Connection) -> Option<Fingerprint> {
    let proved = connection.peer_identity()?;
    let certificates = proved.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    tls::proved_by(&certificates)
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    use rustls::SignatureScheme;
    use rustls::client::ResolvesClientCert;
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use rustls::sign::{CertifiedKey, SingleCertAndKey};

    use super::*;
    use crate::Listener;
    use crate::backend::quic::link::Endpoint;
    use crate::backend::quic::{QuicListener, SERVER_NAME};

    const LIMITS: ReceiveLimits = ReceiveLimits {
        reliable: 1024,
        unreliable: 0,
        tailroom: 0,
    };

    /// Longer than a handshake takes on one machine.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// A client that has nothing to show when it is asked who it is.
    #[derive(Debug)]
    struct Nobody;

    impl ResolvesClientCert for Nobody {
        fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
            None
        }

        fn has_certs(&self) -> bool {
            false
        }
    }

    /// Whether a host turns away a client that proves an identity as any
    /// does, or with what `shown` makes of it.
    fn is_turned_away(
        shown: impl FnOnce(Arc<dyn ResolvesClientCert>) -> Arc<dyn ResolvesClientCert>,
    ) -> bool {
        let [host, own] = [(); 2].map(|()| Identity::generate().unwrap());
        let localhost = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let mut listener = QuicListener::bind(localhost, &host, LIMITS).unwrap();
        let (mut tls, _) = tls::client(Some(host.fingerprint()), &own, protocols(false)).unwrap();
        tls.client_auth_cert_resolver = shown(tls.client_auth_cert_resolver);
        let config = over_quic(tls, LIMITS).unwrap();

        let endpoint = Endpoint::open(localhost, None).unwrap();
        // Kept until the host has decided: one that left is not let in.
        let connection = endpoint.runtime.block_on(async {
            let connecting =
                endpoint
                    .quic
                    .connect_with(config, listener.local_address(), SERVER_NAME);
            connecting.unwrap().await.ok()
        });
        // A client is done with the handshake before its host has seen what
        // it proves, so it may learn of the refusal afterwards.
        let is_told = || {
            let closed = connection.as_ref().map(quinn::Connection::close_reason);
            closed.is_none_or(|reason| reason.is_some())
        };
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            if listener.accept(Duration::from_millis(5)).is_some() {
                return false;
            }
            if is_told() {
                return true;
            }
        }
        panic!("a client was neither let in nor told");
    }

    #[test]
    fn a_client_that_proves_an_identity_is_let_in() {
        assert!(!is_turned_away(|own| own));
    }

    #[test]
    fn a_client_that_proves_no_identity_is_turned_away() {
        assert!(is_turned_away(|_| Arc::new(Nobody)));
    }

    #[test]
    fn a_client_that_only_saw_a_certificate_is_turned_away() {
        let [seen, own] = [(); 2].map(|()| Identity::generate().unwrap());
        let seen = CertificateDer::from(seen.certificate().to_vec());
        let own = PrivatePkcs8KeyDer::from(own.private_key().to_vec());
        let own = tls::server(&Identity::generate().unwrap(), &[])
            .unwrap()
            .crypto_provider()
            .key_provider
            .load_private_key(own.into())
            .unwrap();
        let forged = SingleCertAndKey::from(CertifiedKey::new(vec![seen], own));

        assert!(is_turned_away(|_| Arc::new(forged)));
    }
}
