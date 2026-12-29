//! How two machines find out that they were given the same code, and that
//! nobody is between them.
//!
//! The exchange is SPAKE2 over edwards25519, as the crate `spake2` has it,
//! followed by the confirmation in both directions of RFC 9382, section 4.
//! What the two are given to agree on is the code and the identities both
//! proved on the connection they speak over. Whoever stands between them
//! proved another identity to each, so the two never agree, whatever is
//! passed on. `docs/protocol.md` says exactly what is computed; why, ADR 0064.
//!
//! Whoever speaks to one of the two learns one thing: whether the one code
//! they went by was the right one. The host says nothing that depends on the
//! code before the client has proved that it has it.

use curve25519_dalek::edwards::CompressedEdwardsY;
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::hmac::{self, HMAC_SHA256};
use spake2::rand_core::CryptoRng;
use spake2::{Ed25519Group, Identity, Password, Spake2, SysRng, UnwrapErr};

use crate::{Code, Fingerprint};

/// Bytes of a point of the curve, as it is sent.
const POINT_LEN: usize = 32;

/// Bytes of the key that each side proves to have.
const CONFIRMATION_KEY_LEN: usize = 32;

/// What the identity of each side begins with in the exchange: nothing that
/// is made for another purpose, or by another version of this one, fits.
const CLIENT_LABEL: &[u8] = b"niquincast pairing 1 client ";
const HOST_LABEL: &[u8] = b"niquincast pairing 1 host ";

/// What the keys of the confirmation are derived for, by RFC 9382.
const CONFIRMATION_INFO: &[u8] = b"ConfirmationKeys";

/// What one side sends of itself, first the client and then the host: a
/// letter for the side and a point of the curve. It says nothing of the
/// code.
pub type Share = [u8; 1 + POINT_LEN];

/// What one side sends to show that it came to the same key.
pub type Proof = [u8; 32];

/// Who the two sides are, by what each proved on their connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parties {
    /// The client.
    pub client: Fingerprint,
    /// The host.
    pub host: Fingerprint,
}

impl Parties {
    /// The two as the exchange names them.
    fn named(&self) -> (Identity, Identity) {
        let named = |label: &[u8], fingerprint: &Fingerprint| {
            Identity::new(&[label, fingerprint.as_bytes()].concat())
        };
        (
            named(CLIENT_LABEL, &self.client),
            named(HOST_LABEL, &self.host),
        )
    }
}

/// The side of the client, which has sent its share.
#[derive(Debug)]
pub struct ClientExchange {
    state: Spake2<Ed25519Group>,
    share: Share,
}

impl ClientExchange {
    /// Begins an exchange over `code` between `parties`. The share is for
    /// the host.
    #[must_use]
    pub fn begin(code: &Code, parties: &Parties) -> (Self, Share) {
        Self::begin_with(code, parties, UnwrapErr(SysRng))
    }

    fn begin_with(code: &Code, parties: &Parties, random: impl CryptoRng) -> (Self, Share) {
        let (client, host) = parties.named();
        let code = Password::new(code.secret());
        let (state, message) = Spake2::start_a_with_rng(&code, &client, &host, random);
        let share = as_share(&message);
        (Self { state, share }, share)
    }

    /// Takes the `share` of the host. The proof is for the host, whose own
    /// is then awaited.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidShare`] when `share` is none.
    pub fn answer(self, share: &Share) -> Result<(Proof, AwaitedProof), InvalidShare> {
        let key = agreed(self.state, share)?;
        let keys = ConfirmationKeys::of(&key, [self.share, *share]);
        Ok((keys.proof_of_the_client(), AwaitedProof(keys)))
    }
}

/// What a client waits for: the proof that its host has the code too.
#[derive(Debug)]
pub struct AwaitedProof(ConfirmationKeys);

impl AwaitedProof {
    /// Whether `proof` is the one: whoever is at the other end of the
    /// connection has the code, and is who they proved to be.
    #[must_use]
    pub fn is(&self, proof: &Proof) -> bool {
        self.0.is_of_the_host(proof)
    }
}

/// The side of the host, which waits for the client to prove that it has
/// the code.
#[derive(Debug)]
pub(crate) struct HostExchange(ConfirmationKeys);

impl HostExchange {
    /// Answers the `share` of a client over `code` between `parties`. The
    /// share that is returned is for the client.
    pub(crate) fn answer(
        code: &Code,
        parties: &Parties,
        share: &Share,
    ) -> Result<(Self, Share), InvalidShare> {
        Self::answer_with(code, parties, share, UnwrapErr(SysRng))
    }

    fn answer_with(
        code: &Code,
        parties: &Parties,
        share: &Share,
        random: impl CryptoRng,
    ) -> Result<(Self, Share), InvalidShare> {
        let (client, host) = parties.named();
        let code = Password::new(code.secret());
        let (state, message) = Spake2::start_b_with_rng(&code, &client, &host, random);
        let own = as_share(&message);
        let key = agreed(state, share)?;
        Ok((Self(ConfirmationKeys::of(&key, [*share, own])), own))
    }

    /// Checks the `proof` of the client. The host's own, which would say
    /// whether a guess was right, is had for a right one alone.
    pub(crate) fn check(&self, proof: &Proof) -> Option<Proof> {
        self.0
            .is_of_the_client(proof)
            .then(|| self.0.proof_of_the_host())
    }
}

/// The key that `state` comes to with the `share` of the peer.
fn agreed(state: Spake2<Ed25519Group>, share: &Share) -> Result<Vec<u8>, InvalidShare> {
    let (_, point) = share.split_first_chunk::<1>().ok_or(InvalidShare)?;
    let point = CompressedEdwardsY::from_slice(point).map_err(|_| InvalidShare)?;
    // `spake2` takes any point of the curve. RFC 9382, section 7, wants one
    // of the group.
    point.decompress_nist_full().ok_or(InvalidShare)?;
    state.finish(share).map_err(|_| InvalidShare)
}

fn as_share(message: &[u8]) -> Share {
    message
        .try_into()
        .expect("a share is a letter and a point of edwards25519")
}

/// The peer sent something that is no share of the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the other side did not send what the exchange calls for")]
pub struct InvalidShare;

/// The keys with which each side proves that it came to the same as the
/// other, and what they prove it over.
struct ConfirmationKeys {
    client: hmac::Key,
    host: hmac::Key,
    /// The shares, that of the client first.
    shares: [Share; 2],
}

impl ConfirmationKeys {
    /// Derived from the `key` that the exchange came to, which already
    /// depends on all that was said in it.
    fn of(key: &[u8], shares: [Share; 2]) -> Self {
        /// The length of both keys together.
        struct Both;

        impl KeyType for Both {
            fn len(&self) -> usize {
                2 * CONFIRMATION_KEY_LEN
            }
        }

        let mut both = [0; 2 * CONFIRMATION_KEY_LEN];
        Salt::new(HKDF_SHA256, &[])
            .extract(key)
            .expand(&[CONFIRMATION_INFO], Both)
            .and_then(|derived| derived.fill(&mut both))
            .expect("HKDF derives far more than two keys");
        let (client, host) = both.split_at(CONFIRMATION_KEY_LEN);
        Self {
            client: hmac::Key::new(HMAC_SHA256, client),
            host: hmac::Key::new(HMAC_SHA256, host),
            shares,
        }
    }

    fn proof_of_the_client(&self) -> Proof {
        self.proof_with(&self.client)
    }

    fn proof_of_the_host(&self) -> Proof {
        self.proof_with(&self.host)
    }

    fn proof_with(&self, key: &hmac::Key) -> Proof {
        let tag = hmac::sign(key, self.shares.as_flattened());
        let mut proof = [0; size_of::<Proof>()];
        proof.copy_from_slice(tag.as_ref());
        proof
    }

    fn is_of_the_client(&self, proof: &Proof) -> bool {
        self.verifies(&self.client, proof)
    }

    fn is_of_the_host(&self, proof: &Proof) -> bool {
        self.verifies(&self.host, proof)
    }

    /// Takes the same time for every wrong proof.
    fn verifies(&self, key: &hmac::Key, proof: &Proof) -> bool {
        hmac::verify(key, self.shares.as_flattened(), proof).is_ok()
    }
}

impl std::fmt::Debug for ConfirmationKeys {
    /// Says nothing of the keys.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfirmationKeys").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod testdata;
#[cfg(test)]
mod tests;
