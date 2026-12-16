//! TLS 1.3 for both ends of a connection.

use std::sync::{Arc, OnceLock};

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};

use super::config::transport;
use super::identity::{Fingerprint, Identity};
use super::link::setup_error;
use crate::{ReceiveLimits, TransportError};

/// Application protocol both ends must name during the TLS handshake. The
/// number is the version of the way messages are carried over QUIC, as
/// `docs/protocol.md` specifies it; peers with different versions cannot
/// connect.
pub(super) const ALPN: &[u8] = b"niquincast/2";

/// Settings for the end that accepts connections, proves `identity` and
/// takes messages within `limits`.
pub(super) fn server(
    identity: &Identity,
    limits: ReceiveLimits,
) -> Result<quinn::ServerConfig, TransportError> {
    let certificate = CertificateDer::from(identity.certificate.clone());
    let private_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.private_key.clone()));

    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(setup_error)?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], private_key)
        .map_err(setup_error)?;
    tls.alpn_protocols = vec![ALPN.to_vec()];

    let crypto = QuicServerConfig::try_from(tls).map_err(setup_error)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport(limits));
    Ok(config)
}

/// The identity a host proved when it was not the expected one. Empty until
/// a host is refused for that reason.
pub(super) type RefusedIdentity = Arc<OnceLock<Fingerprint>>;

/// Settings for the end that connects, accepts only the host with the
/// fingerprint `host` and takes messages within `limits`.
pub(super) fn client(
    host: Fingerprint,
    limits: ReceiveLimits,
) -> Result<(quinn::ClientConfig, RefusedIdentity), TransportError> {
    let provider = provider();
    let refused = RefusedIdentity::default();
    let verifier = PinnedHost {
        expected: host,
        refused: Arc::clone(&refused),
        algorithms: provider.signature_verification_algorithms,
    };

    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(setup_error)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];

    let crypto = QuicClientConfig::try_from(tls).map_err(setup_error)?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport(limits));
    Ok((config, refused))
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

/// Accepts exactly one certificate, recognized by its fingerprint.
///
/// The usual checks of a certificate (issuer, name, validity period) do not
/// apply: the fingerprint alone says who the host is. What still has to be
/// verified, and is, is that the host holds the certificate's private key.
#[derive(Debug)]
struct PinnedHost {
    expected: Fingerprint,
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
        let proved = Fingerprint::of(end_entity);
        if proved == self.expected {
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
