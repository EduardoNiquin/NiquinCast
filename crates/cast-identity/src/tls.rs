//! How an identity is proved over TLS 1.3, for whatever carries it.
//!
//! Both ends show their certificate and sign with its key. Which peer may
//! come in is not decided here: the end that connects expects one
//! fingerprint, or none yet, and the end that accepts learns whose it is.

use std::sync::{Arc, OnceLock};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::ring::kx_group;
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{CertificateError, DigitallySignedStruct, DistinguishedName, SignatureScheme};

use crate::{Fingerprint, Identity};

/// The identity a host proved when it was not the expected one. Empty until
/// a host is refused for that reason.
pub type RefusedIdentity = Arc<OnceLock<Fingerprint>>;

/// Settings for the end that accepts connections and proves `identity`,
/// speaking the first of `protocols` that its peer speaks too. It accepts any
/// client that proves an identity, whichever it is: [`proved_by`] says which.
///
/// # Errors
///
/// Returns the error of rustls when the identity is unusable.
pub fn server(
    identity: &Identity,
    protocols: &[&[u8]],
) -> Result<rustls::ServerConfig, rustls::Error> {
    let provider = provider();
    let verifier = AnyClient {
        algorithms: provider.signature_verification_algorithms,
    };
    let (certificates, private_key) = proof_of(identity);

    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(certificates, private_key)?;
    config.alpn_protocols = names(protocols);
    Ok(config)
}

/// Settings for the end that connects, accepts only the host with the
/// fingerprint `host`, or any that proves an identity if there is none,
/// proves `identity` to it and wants the first of `protocols` most.
///
/// # Errors
///
/// Returns the error of rustls when the identity is unusable.
pub fn client(
    host: Option<Fingerprint>,
    identity: &Identity,
    protocols: &[&[u8]],
) -> Result<(rustls::ClientConfig, RefusedIdentity), rustls::Error> {
    let provider = provider();
    let refused = RefusedIdentity::default();
    let verifier = PinnedHost {
        expected: host,
        refused: Arc::clone(&refused),
        algorithms: provider.signature_verification_algorithms,
    };
    let (certificates, private_key) = proof_of(identity);

    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(certificates, private_key)?;
    config.alpn_protocols = names(protocols);
    Ok((config, refused))
}

/// The identity that a peer proved which showed `certificates` in the
/// handshake, if it proved one.
#[must_use]
pub fn proved_by(certificates: &[CertificateDer<'_>]) -> Option<Fingerprint> {
    certificates
        .first()
        .map(|proved| Fingerprint::of_certificate(proved))
}

fn names(protocols: &[&[u8]]) -> Vec<Vec<u8>> {
    protocols.iter().map(|name| name.to_vec()).collect()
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
    let mut provider = rustls::crypto::ring::default_provider();
    // The provider would take P-384 first, which is a third of what a stranger
    // costs whoever lets them prove an identity. It is left out and not put
    // last: the end that connects chooses among those that are there. An older
    // program that begins with it is asked for the other, and goes on.
    provider.kx_groups = vec![kx_group::X25519, kx_group::SECP256R1];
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
    use rustls::crypto::SupportedKxGroup;
    use rustls::{ClientConnection, NamedGroup, ServerConnection};

    use super::*;

    /// The group in which `client` and a server exchange keys, if they get that
    /// far.
    fn group_with(client: rustls::ClientConfig, server: &Identity) -> Option<NamedGroup> {
        let server = super::server(server, &[]).unwrap();
        let name = ServerName::try_from("host.example").unwrap();
        let mut client = ClientConnection::new(Arc::new(client), name).unwrap();
        let mut server = ServerConnection::new(Arc::new(server)).unwrap();
        while client.is_handshaking() || server.is_handshaking() {
            let mut said = Vec::new();
            client.write_tls(&mut said).unwrap();
            server.read_tls(&mut &said[..]).unwrap();
            server.process_new_packets().ok()?;
            let mut answered = Vec::new();
            server.write_tls(&mut answered).unwrap();
            client.read_tls(&mut &answered[..]).unwrap();
            client.process_new_packets().ok()?;
        }
        server
            .negotiated_key_exchange_group()
            .map(SupportedKxGroup::name)
    }

    /// A client of another program, which wants the first of `groups` most.
    fn client_that_wants(groups: &[&'static dyn SupportedKxGroup]) -> rustls::ClientConfig {
        let mut provider = CryptoProvider::clone(&provider());
        provider.kx_groups = groups.to_vec();
        let verifier = PinnedHost {
            expected: None,
            refused: RefusedIdentity::default(),
            algorithms: provider.signature_verification_algorithms,
        };
        let (certificates, private_key) = proof_of(&Identity::generate().unwrap());
        rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_client_auth_cert(certificates, private_key)
            .unwrap()
    }

    #[test]
    fn keys_are_exchanged_in_a_group_that_costs_little_whatever_a_client_wants() {
        let [host, visitor] = [(); 2].map(|()| Identity::generate().unwrap());
        let (ours, _) = client(Some(host.fingerprint()), &visitor, &[]).unwrap();
        assert_eq!(group_with(ours, &host), Some(NamedGroup::X25519));

        // As a program from before this does.
        let older = client_that_wants(&[kx_group::SECP384R1, kx_group::X25519]);
        assert_eq!(group_with(older, &host), Some(NamedGroup::X25519));
        // As only a stranger does.
        let costly = client_that_wants(&[kx_group::SECP384R1]);
        assert_eq!(group_with(costly, &host), None);
    }
}
