//! The header of a datagram that carries a fragment of an unreliable
//! message: which message it belongs to, how that message is cut, and
//! where in it the fragment goes.

/// Bytes of the header, before the payload of the fragment.
pub(super) const HEADER_LEN: usize = 14;

/// What the header of a fragment says. Little-endian on the wire, in the
/// order of the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Header {
    /// The number of the message, counted by its sender from 0 for each
    /// connection, and back to 0 after the largest.
    pub(super) message: u32,
    /// The length of the message, in bytes.
    pub(super) len: u32,
    /// How many fragments carry the message itself.
    pub(super) data: u16,
    /// How many carry parity, after them.
    pub(super) parity: u16,
    /// Which fragment this is: the data in order from 0, then the parity.
    pub(super) index: u16,
}

impl Header {
    /// Writes the header at the end of `datagram`.
    pub(super) fn write(self, datagram: &mut Vec<u8>) {
        datagram.extend_from_slice(&self.message.to_le_bytes());
        datagram.extend_from_slice(&self.len.to_le_bytes());
        datagram.extend_from_slice(&self.data.to_le_bytes());
        datagram.extend_from_slice(&self.parity.to_le_bytes());
        datagram.extend_from_slice(&self.index.to_le_bytes());
    }

    /// The header at the start of `datagram`, and the payload after it.
    /// None if the datagram is shorter than a header.
    pub(super) fn read(datagram: &[u8]) -> Option<(Self, &[u8])> {
        let (header, payload) = datagram.split_first_chunk::<HEADER_LEN>()?;
        let (message, rest) = header.split_first_chunk()?;
        let (len, rest) = rest.split_first_chunk()?;
        let (data, rest) = rest.split_first_chunk()?;
        let (parity, index) = rest.split_first_chunk()?;
        let header = Self {
            message: u32::from_le_bytes(*message),
            len: u32::from_le_bytes(*len),
            data: u16::from_le_bytes(*data),
            parity: u16::from_le_bytes(*parity),
            index: u16::from_le_bytes(index.try_into().ok()?),
        };
        Some((header, payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: Header = Header {
        message: 0x0403_0201,
        len: 0x0807_0605,
        data: 0x0A09,
        parity: 0x0C0B,
        index: 0x0E0D,
    };

    #[test]
    fn a_header_is_laid_out_as_the_protocol_document_says() {
        let mut datagram = Vec::new();

        HEADER.write(&mut datagram);

        assert_eq!(datagram, (1..=14).collect::<Vec<u8>>());
        assert_eq!(datagram.len(), HEADER_LEN);
    }

    #[test]
    fn a_header_is_read_back_with_the_payload_after_it() {
        let mut datagram = Vec::new();
        HEADER.write(&mut datagram);
        datagram.extend_from_slice(b"payload");

        assert_eq!(Header::read(&datagram), Some((HEADER, &b"payload"[..])));
        assert_eq!(
            Header::read(&datagram[..HEADER_LEN]),
            Some((HEADER, &[][..]))
        );
        assert_eq!(Header::read(&datagram[..HEADER_LEN - 1]), None);
    }
}
