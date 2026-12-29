//! How a peer is told from every other.

use std::fmt;
use std::str::FromStr;

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

/// Length of a fingerprint, in bytes.
const LEN: usize = 32;

/// What a peer is recognized by: a digest of the identity it proved when it
/// connected.
///
/// How an identity is proved is for the transport to say. To everyone else a
/// fingerprint is a name nobody else can take. It is written as 64
/// hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Fingerprint([u8; LEN]);

impl Fingerprint {
    /// How many of its first digits stand for all of them, at least.
    pub(crate) const LEAST_DIGITS: usize = 8;

    /// The fingerprint of a DER-encoded `certificate`: its SHA-256 digest.
    #[must_use]
    pub fn of_certificate(certificate: &[u8]) -> Self {
        let mut bytes = [0; LEN];
        bytes.copy_from_slice(digest(&SHA256, certificate).as_ref());
        Self(bytes)
    }

    /// How it begins: what somebody is called who has no name, and enough to
    /// find them by.
    #[must_use]
    pub fn first_digits(&self) -> String {
        self.to_string()[..Self::LEAST_DIGITS].to_owned()
    }

    /// The digest itself.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; LEN] {
        &self.0
    }
}

impl From<[u8; LEN]> for Fingerprint {
    fn from(digest: [u8; LEN]) -> Self {
        Self(digest)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

impl FromStr for Fingerprint {
    type Err = InvalidFingerprint;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        // Checked digit by digit: the number parser below would also take a sign.
        if digits.len() != LEN * 2 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(InvalidFingerprint);
        }

        let mut bytes = [0; LEN];
        for (byte, pair) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
            let pair = std::str::from_utf8(pair).map_err(|_| InvalidFingerprint)?;
            *byte = u8::from_str_radix(pair, 16).map_err(|_| InvalidFingerprint)?;
        }
        Ok(Self(bytes))
    }
}

impl From<Fingerprint> for String {
    fn from(fingerprint: Fingerprint) -> Self {
        fingerprint.to_string()
    }
}

impl TryFrom<String> for Fingerprint {
    type Error = InvalidFingerprint;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// The text is not a fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a fingerprint is 64 hexadecimal digits")]
pub struct InvalidFingerprint;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_is_written_as_its_bytes_in_order() {
        let mut digest = [0; LEN];
        digest[0] = 0xAB;
        digest[LEN - 1] = 0x01;

        let text = Fingerprint::from(digest).to_string();

        assert_eq!(text, format!("ab{}01", "00".repeat(LEN - 2)));
    }

    #[test]
    fn fingerprint_round_trips_through_text() {
        let fingerprint = Fingerprint::from(std::array::from_fn(|index| {
            u8::try_from(index * 8).unwrap()
        }));

        let text = fingerprint.to_string();

        assert_eq!(text.len(), 64);
        assert_eq!(text.parse(), Ok(fingerprint));
        assert_eq!(text.to_uppercase().parse(), Ok(fingerprint));
    }

    #[test]
    fn text_that_is_not_a_fingerprint_is_rejected() {
        let valid = "ab".repeat(32);

        for text in [
            "",
            "abcd",
            &valid[1..],
            &format!("{valid}ab"),
            &valid.replace('a', "g"),
            // A sign and a digit, which a number parser takes for a byte.
            &"+a".repeat(32),
        ] {
            assert_eq!(
                text.parse::<Fingerprint>(),
                Err(InvalidFingerprint),
                "accepted {text:?}"
            );
        }
        // Two bytes of UTF-8 that must not be mistaken for two hex digits.
        assert_eq!(
            format!("é{}", &valid[2..]).parse::<Fingerprint>(),
            Err(InvalidFingerprint)
        );
    }
}
