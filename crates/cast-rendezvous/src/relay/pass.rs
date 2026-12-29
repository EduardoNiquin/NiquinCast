//! What lets a machine have its datagrams passed on.

use std::fmt;

/// Bytes of the secret that the server shares with a machine for one stream.
pub(crate) const KEY_LEN: usize = 32;

/// Bytes of a sealed pass. What is in it is for the server alone.
pub(crate) const SEALED_LEN: usize = 133;

/// Bytes of a [`Pass`] in a message.
pub(crate) const PASS_LEN: usize = 4 + KEY_LEN + SEALED_LEN;

/// The pass of one machine to one relay.
///
/// The server keeps none: what it has to know of a pass it reads in the sealed
/// part, which only it can make. So it knows those it gave also after it was
/// started anew.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Pass {
    /// Thousands of bits a second that the server passes on, each way.
    pub(crate) kilobits: u32,
    /// Shows that whoever comes with the sealed part was given it. It never
    /// leaves but inside TLS.
    pub(crate) key: [u8; KEY_LEN],
    pub(crate) sealed: [u8; SEALED_LEN],
}

impl Pass {
    /// Bits a second that the server passes on, each way.
    pub(crate) fn rate(&self) -> u64 {
        u64::from(self.kilobits) * 1_000
    }

    /// Writes it at the end of `message`.
    pub(crate) fn write(&self, message: &mut Vec<u8>) {
        message.extend(self.kilobits.to_le_bytes());
        message.extend(self.key);
        message.extend(self.sealed);
    }

    /// The pass that `bytes` are, whole.
    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; PASS_LEN] = bytes.try_into().ok()?;
        let (kilobits, rest) = bytes.split_first_chunk()?;
        let (key, sealed) = rest.split_first_chunk()?;
        Some(Self {
            kilobits: u32::from_le_bytes(*kilobits),
            key: *key,
            sealed: sealed.try_into().ok()?,
        })
    }
}

impl fmt::Debug for Pass {
    /// Says nothing of the secret: it must never reach a log by accident.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pass")
            .field("kilobits", &self.kilobits)
            .finish_non_exhaustive()
    }
}
