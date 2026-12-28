//! The two messages of STUN (RFC 8489) a direct path needs: a request to
//! say where it came from, and the answer.
//!
//! A server on the internet answers with the public address a router gave
//! this side. A peer answers the same request to show that the path to it
//! works, which is how ICE (RFC 8445) checks one.

use std::net::{Ipv4Addr, SocketAddrV4};

/// Names one request, and the answer to it.
pub(super) type Transaction = [u8; 12];

const HEADER_LEN: usize = 20;
const REQUEST: [u8; 2] = [0x00, 0x01];
const ANSWER: [u8; 2] = [0x01, 0x01];
/// In every message of STUN, at the same place.
const COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];

/// The attribute that says where a request came from: its type, its length,
/// a byte of nothing and the family, which is IPv4.
const FROM: [u8; 6] = [0x00, 0x20, 0x00, 0x08, 0x00, 0x01];
/// The type of that attribute alone.
const FROM_TYPE: [u8; 2] = [0x00, 0x20];
/// The type and the length of an attribute.
const ATTRIBUTE_HEADER_LEN: usize = 4;

/// A message of STUN this side understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Message {
    /// Asks whoever receives it where it came from.
    Request(Transaction),
    /// Says that the request came from this address.
    Answer(Transaction, SocketAddrV4),
}

impl Message {
    pub(super) fn write(&self) -> Vec<u8> {
        match self {
            Self::Request(transaction) => header(REQUEST, 0, transaction),
            Self::Answer(transaction, from) => {
                let mut message = header(ANSWER, 12, transaction);
                message.extend(FROM);
                message.extend(masked(from.port().to_be_bytes()));
                message.extend(masked(from.ip().octets()));
                message
            }
        }
    }

    /// The message in `datagram`, if it is one of these.
    pub(super) fn read(datagram: &[u8]) -> Option<Self> {
        let (header, mut attributes) = datagram.split_at_checked(HEADER_LEN)?;
        if header[4..8] != COOKIE {
            return None;
        }
        let transaction = header[8..].try_into().ok()?;
        if header[..2] == REQUEST {
            return Some(Self::Request(transaction));
        }
        if header[..2] != ANSWER {
            return None;
        }
        loop {
            let (kind, rest) = attributes.split_at_checked(ATTRIBUTE_HEADER_LEN)?;
            let len = usize::from(u16::from_be_bytes([kind[2], kind[3]]));
            if kind[..2] == FROM_TYPE {
                // An address of the other family is of no use here.
                let value: [u8; 8] = rest.get(..len)?.try_into().ok()?;
                let [_, 0x01, p0, p1, a, b, c, d] = value else {
                    return None;
                };
                let port = u16::from_be_bytes(masked([p0, p1]));
                let ip = Ipv4Addr::from(masked([a, b, c, d]));
                return Some(Self::Answer(transaction, SocketAddrV4::new(ip, port)));
            }
            // Attributes start at multiples of four bytes.
            attributes = rest.get(len.next_multiple_of(4)..)?;
        }
    }
}

/// Whether `datagram` is of STUN rather than of QUIC, whose packets have
/// one of the first two bits set (RFC 7983).
pub(super) fn is_stun(datagram: &[u8]) -> bool {
    datagram.first().is_some_and(|first| first & 0xC0 == 0) && datagram.get(4..8) == Some(&COOKIE)
}

fn header(kind: [u8; 2], len: u16, transaction: &Transaction) -> Vec<u8> {
    let mut header = Vec::with_capacity(HEADER_LEN + usize::from(len));
    header.extend(kind);
    header.extend(len.to_be_bytes());
    header.extend(COOKIE);
    header.extend(transaction);
    header
}

/// An address or a port as it travels, or back: STUN hides them from
/// routers that rewrite any address they find.
fn masked<const N: usize>(mut bytes: [u8; N]) -> [u8; N] {
    for (byte, mask) in bytes.iter_mut().zip(COOKIE) {
        *byte ^= mask;
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRANSACTION: Transaction = *b"abcdefghijkl";
    const FROM_HERE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 32_853);

    #[test]
    fn a_message_reads_back_as_it_was_written() {
        for message in [
            Message::Request(TRANSACTION),
            Message::Answer(TRANSACTION, FROM_HERE),
        ] {
            let written = message.write();

            assert_eq!(Message::read(&written), Some(message));
            assert!(is_stun(&written));
        }
    }

    #[test]
    fn an_address_is_masked_as_the_standard_says() {
        // The attribute of the sample answer in RFC 5769, section 2.2.
        let sample = [
            0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xA1, 0x47, 0xE1, 0x12, 0xA6, 0x43,
        ];

        let written = Message::Answer(TRANSACTION, FROM_HERE).write();

        assert_eq!(written[HEADER_LEN..], sample);
    }

    #[test]
    fn the_address_is_found_after_attributes_nobody_asked_for() {
        let mut answer = Message::Answer(TRANSACTION, FROM_HERE).write();
        // Five bytes of a name, and three to the next multiple of four.
        let name = [
            0x80, 0x22, 0x00, 0x05, b'c', b'a', b's', b't', b's', 0, 0, 0,
        ];
        answer.splice(HEADER_LEN..HEADER_LEN, name);

        assert_eq!(
            Message::read(&answer),
            Some(Message::Answer(TRANSACTION, FROM_HERE))
        );
    }

    #[test]
    fn what_is_cut_short_or_is_something_else_is_no_message() {
        let answer = Message::Answer(TRANSACTION, FROM_HERE).write();
        for len in 0..answer.len() {
            assert_eq!(Message::read(&answer[..len]), None, "{len} bytes");
        }

        let mut other = answer.clone();
        other[4] ^= 1;
        assert_eq!(Message::read(&other), None);
        // A packet of QUIC, whatever follows its first byte.
        let mut quic = answer;
        quic[0] = 0x40;
        assert!(!is_stun(&quic));
    }
}
