//! What the datagrams of this transport carry: a fragment of an unreliable
//! message, with the header that says which message it belongs to, how
//! that message is cut and where in it the fragment goes; or a request for
//! the fragments of a message that its receiver could not put together; or
//! a prompt message, whole.

/// First byte of a datagram that carries a fragment.
pub(super) const FRAGMENT: u8 = 0x00;
/// First byte of a datagram that asks for fragments again.
pub(super) const REQUEST: u8 = 0x01;
/// First byte of a datagram that carries a prompt message, which is all of
/// the rest.
pub(super) const PROMPT: u8 = 0x02;
/// First byte of a datagram that carries a beat, by which each side of a
/// connection that may go on by another path knows which paths work.
pub(super) const BEAT: u8 = 0x03;

/// Bytes of the header, before the payload of the fragment: the kind of the
/// datagram and the fields of [`Header`].
pub(super) const HEADER_LEN: usize = 15;

/// The most fragments one request asks for. A request of that many fits
/// in the smallest datagram QUIC carries.
pub(super) const MOST_ASKED: usize = 512;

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
        datagram.push(FRAGMENT);
        datagram.extend_from_slice(&self.message.to_le_bytes());
        datagram.extend_from_slice(&self.len.to_le_bytes());
        datagram.extend_from_slice(&self.data.to_le_bytes());
        datagram.extend_from_slice(&self.parity.to_le_bytes());
        datagram.extend_from_slice(&self.index.to_le_bytes());
    }

    /// The header at the start of `datagram`, and the payload after it.
    /// None if the datagram is shorter than a header, or is no fragment.
    pub(super) fn read(datagram: &[u8]) -> Option<(Self, &[u8])> {
        let (header, payload) = datagram.split_first_chunk::<HEADER_LEN>()?;
        let (kind, header) = header.split_first()?;
        if *kind != FRAGMENT {
            return None;
        }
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

/// A request for fragments of a message: those at `places`, which its
/// receiver lacks, or every fragment of data if there are none, for a
/// message of which nothing arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Request {
    /// The number of the message.
    pub(super) message: u32,
    /// The places of the fragments asked for, at most [`MOST_ASKED`].
    pub(super) places: Vec<u16>,
}

impl Request {
    /// The datagram that carries the request.
    pub(super) fn datagram(&self) -> Vec<u8> {
        let count = u16::try_from(self.places.len()).expect("a request asks for at most 512");
        let mut datagram = Vec::with_capacity(7 + 2 * self.places.len());
        datagram.push(REQUEST);
        datagram.extend_from_slice(&self.message.to_le_bytes());
        datagram.extend_from_slice(&count.to_le_bytes());
        for place in &self.places {
            datagram.extend_from_slice(&place.to_le_bytes());
        }
        datagram
    }

    /// The request a datagram carries, if it is one of this mapping: its
    /// count says how many places follow, none is missing or left over, and
    /// it asks for at most [`MOST_ASKED`].
    pub(super) fn read(datagram: &[u8]) -> Option<Self> {
        let (kind, rest) = datagram.split_first()?;
        let (message, rest) = rest.split_first_chunk()?;
        let (count, rest) = rest.split_first_chunk()?;
        let count = usize::from(u16::from_le_bytes(*count));
        if *kind != REQUEST || count > MOST_ASKED || rest.len() != 2 * count {
            return None;
        }
        let places = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|place| u16::from_le_bytes(*place))
            .collect();
        Some(Self {
            message: u32::from_le_bytes(*message),
            places,
        })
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

        let mut expected = vec![FRAGMENT];
        expected.extend(1..=14);
        assert_eq!(datagram, expected);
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
        datagram[0] = REQUEST;
        assert_eq!(Header::read(&datagram), None);
    }

    #[test]
    fn a_request_is_laid_out_as_the_protocol_document_says() {
        let request = Request {
            message: 0x0403_0201,
            places: vec![0x0605, 0x0807],
        };

        let datagram = request.datagram();

        assert_eq!(datagram, [REQUEST, 1, 2, 3, 4, 2, 0, 5, 6, 7, 8]);
        assert_eq!(Request::read(&datagram), Some(request));
    }

    #[test]
    fn a_request_that_does_not_add_up_is_none_and_one_of_no_place_asks_for_all() {
        let request = Request {
            message: 7,
            places: vec![1, 2],
        };
        let datagram = request.datagram();

        assert_eq!(Request::read(&datagram[..datagram.len() - 1]), None);
        assert_eq!(
            Request::read(&[datagram.as_slice(), &[0, 0]].concat()),
            None
        );
        let everything = Request {
            message: 7,
            places: Vec::new(),
        };
        assert_eq!(
            Request::read(&[REQUEST, 7, 0, 0, 0, 0, 0]),
            Some(everything)
        );
        let too_many = Request {
            message: 7,
            places: vec![0; MOST_ASKED + 1],
        };
        assert_eq!(Request::read(&too_many.datagram()), None);
        let mut fragment = datagram;
        fragment[0] = FRAGMENT;
        assert_eq!(Request::read(&fragment), None);
    }
}
