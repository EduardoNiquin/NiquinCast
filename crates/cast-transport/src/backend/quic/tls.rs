//! TLS 1.3 and transport settings for both ends of a connection.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{IdleTimeout, TransportConfig, VarInt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};

use super::identity::{Fingerprint, Identity};
use crate::TransportError;

/// Application protocol both ends must name during the TLS handshake.
const ALPN: &[u8] = b"niquincast";

/// Silence after which a peer is considered gone.
const IDLE_TIMEOUT_MILLIS: u32 = 5_000;
/// Keeps a connection alive while no messages flow, well inside the timeout.
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(1);
/// Streams the peer may have open at once, which bounds the messages in transit.
const MAX_CONCURRENT_STREAMS: u32 = 16;

/// Settings for the end that accepts connections and proves `identity`.
pub(super) fn server(identity: &Identity) -> Result<quinn::ServerConfig, TransportError> {
    let certificate = CertificateDer::from(identity.certificate.clone());
    let private_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.private_key.clone()));

    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(setup)?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], private_key)
        .map_err(setup)?;
    tls.alpn_protocols = vec![ALPN.to_vec()];

    let crypto = QuicServerConfig::try_from(tls).map_err(setup)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport());
    Ok(config)
}

/// The identity a host proved when it was not the expected one. Empty until
/// a host is refused for that reason.
pub(super) type RefusedIdentity = Arc<OnceLock<Fingerprint>>;

/// Settings for the end that connects and accepts only the host with the
/// fingerprint `host`.
pub(super) fn client(
    host: Fingerprint,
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
        .map_err(setup)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];

    let crypto = QuicClientConfig::try_from(tls).map_err(setup)?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport());
    Ok((config, refused))
}

pub(super) fn setup(error: impl std::error::Error + Send + Sync + 'static) -> TransportError {
    TransportError::Setup(Box::new(error))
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

fn transport() -> Arc<TransportConfig> {
    let mut transport = TransportConfig::default();
    transport
        .max_idle_timeout(Some(IdleTimeout::from(VarInt::from_u32(IDLE_TIMEOUT_MILLIS))))
        .keep_alive_interval(Some(KEEP_ALIVE_INTERVAL))
        .max_concurrent_uni_streams(VarInt::from_u32(MAX_CONCURRENT_STREAMS))
        // Every stream of this transport is unidirectional.
        .max_concurrent_bidi_streams(VarInt::from_u32(0))
        // Messages leave in the order they were sent, each one whole before
        // the next. Taking turns would let a small message overtake a large
        // one sent before it, and delay both.
        .send_fairness(false);
    Arc::new(transport)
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
