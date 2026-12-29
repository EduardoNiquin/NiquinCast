//! TLS 1.3 for both ends of a connection.

use std::sync::{Arc, OnceLock};

use cast_identity::{Fingerprint, Identity};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::WantsClientCert;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ConfigBuilder, DigitallySignedStruct, DistinguishedName, SignatureScheme,
};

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

/// The names an end offers or takes, the one it wants most first.
fn protocols(direct: bool) -> Vec<Vec<u8>> {
    let names: &[&[u8]] = if direct {
        &[DIRECT_ALPN, ALPN]
    } else {
        &[ALPN]
    };
    names.iter().map(|name| name.to_vec()).collect()
}

/// Settings for the end that accepts connections, proves `identity`, takes
/// messages within `limits` and may look for a `direct` path. It accepts any
/// client that proves an identity, whichever it is: [`proved_by`] says which.
pub(super) fn server(
    identity: &Identity,
    limits: ReceiveLimits,
    direct: bool,
) -> Result<quinn::ServerConfig, TransportError> {
    let provider = provider();
    let verifier = AnyClient {
        algorithms: provider.signature_verification_algorithms,
    };
    let (certificates, private_key) = proof_of(identity);

    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(setup_error)?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(certificates, private_key)
        .map_err(setup_error)?;
    tls.alpn_protocols = protocols(direct);

    let crypto = QuicServerConfig::try_from(tls).map_err(setup_error)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport(limits));
    Ok(config)
}

/// The identity a host proved when it was not the expected one. Empty until
/// a host is refused for that reason.
pub(super) type RefusedIdentity = Arc<OnceLock<Fingerprint>>;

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
    let (tls, refused) = accepting(host)?;
    let (certificates, private_key) = proof_of(identity);
    let tls = tls
        .with_client_auth_cert(certificates, private_key)
        .map_err(setup_error)?;
    Ok((over_quic(tls, limits, direct)?, refused))
}

/// The part of a client's settings that says which host it accepts. What is
/// left to say is how the client proves who it is.
fn accepting(
    host: Option<Fingerprint>,
) -> Result<
    (
        ConfigBuilder<rustls::ClientConfig, WantsClientCert>,
        RefusedIdentity,
    ),
    TransportError,
> {
    let provider = provider();
    let refused = RefusedIdentity::default();
    let verifier = PinnedHost {
        expected: host,
        refused: Arc::clone(&refused),
        algorithms: provider.signature_verification_algorithms,
    };

    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(setup_error)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    Ok((tls, refused))
}

/// `tls` as the settings of a connection over QUIC.
fn over_quic(
    mut tls: rustls::ClientConfig,
    limits: ReceiveLimits,
    direct: bool,
) -> Result<quinn::ClientConfig, TransportError> {
    tls.alpn_protocols = protocols(direct);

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
    certificates
        .first()
        .map(|proved| Fingerprint::of_certificate(proved))
}

/// What an end shows and signs with to prove `identity`.
fn proof_of(identity: &Identity) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
    let certificate = CertificateDer::from(identity.certificate().to_vec());
    let private_key = PrivatePkcs8KeyDer::from(identity.private_key().to_vec());
    (vec![certificate], PrivateKeyDer::Pkcs8(private_key))
}

/// Named explicitly so that no other crate in the build can change it.
fn provider() -> Arc<CryptoProvider> {
    #[allow(
        deprecated,
        reason = "deprecated only for lacking post-quantum key exchange; chosen because it \
                  builds on Linux and Windows with nothing but a C compiler (see ADR 0005)"
    )]
    let provider = rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

/// Accepts exactly one certificate, recognized by its fingerprint, or, when
/// none is expected yet, any.
///
/// The usual checks of a certificate (issuer, name, validity period) do not
/// apply: the fingerprint alone says who the host is. What still has to be
/// verified, and is, is that the host holds the certificate's private key.
#[derive(Debug)]
struct PinnedHost {
    expected: Option<Fingerprint>,
    refused: RefusedIdentity,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedHost {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let proved = Fingerprint::of_certificate(end_entity);
        if self.expected.is_none_or(|expected| proved == expected) {
            Ok(ServerCertVerified::assertion())
        } else {
            // Kept so the failure can say which identity was proved instead.
            let _ = self.refused.set(proved);
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Accepts every client that proves an identity, whichever it is.
///
/// Who may do what is for the program to decide, by the fingerprint. What is
/// verified here is that a client holds the private key of the certificate
/// it shows: a certificate is no secret, and one that was only seen proves
/// nothing.
#[derive(Debug)]
struct AnyClient {
    algorithms: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for AnyClient {
    /// No authority vouches for a client, so there is none to name.
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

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

    /// Whether a host turns away a client that proves who it is, or does
    /// not, as `proving` settles.
    fn is_turned_away(
        proving: impl FnOnce(
            ConfigBuilder<rustls::ClientConfig, WantsClientCert>,
        ) -> rustls::ClientConfig,
    ) -> bool {
        let host = Identity::generate().unwrap();
        let localhost = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let mut listener = QuicListener::bind(localhost, &host, LIMITS).unwrap();
        let (tls, _refused) = accepting(Some(host.fingerprint())).unwrap();
        let config = over_quic(proving(tls), LIMITS, false).unwrap();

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
        let (certificates, key) = proof_of(&Identity::generate().unwrap());

        assert!(!is_turned_away(|tls| {
            tls.with_client_auth_cert(certificates, key).unwrap()
        }));
    }

    #[test]
    fn a_client_that_proves_no_identity_is_turned_away() {
        assert!(is_turned_away(
            ConfigBuilder::<rustls::ClientConfig, WantsClientCert>::with_no_client_auth
        ));
    }

    #[test]
    fn a_client_that_only_saw_a_certificate_is_turned_away() {
        let (seen, _) = proof_of(&Identity::generate().unwrap());
        let (_, own) = proof_of(&Identity::generate().unwrap());
        let own = provider().key_provider.load_private_key(own).unwrap();
        let forged = SingleCertAndKey::from(CertifiedKey::new(seen, own));

        assert!(is_turned_away(|tls| {
            tls.with_client_cert_resolver(Arc::new(forged))
        }));
    }
}
