//! Binary encoding of [`Pairing`].

use super::Reader;
use crate::{Pairing, ProtoError};

pub(super) const TAG_SHARE: u8 = 0x30;
pub(super) const TAG_PROOF: u8 = 0x31;
pub(super) const TAG_FOUND_THROUGH: u8 = 0x32;

/// The longest that a server prints itself as, and more: a name has 253
/// characters at the most, and a fingerprint 64.
const LONGEST_SERVER: usize = 512;

pub(super) fn encode(pairing: &Pairing) -> Vec<u8> {
    match pairing {
        Pairing::Share(share) => [&[TAG_SHARE][..], share].concat(),
        Pairing::Proof(proof) => [&[TAG_PROOF][..], proof].concat(),
        Pairing::FoundThrough(server) => {
            // One that is longer is none that anybody could reach.
            let server = server.as_deref().unwrap_or_default().as_bytes();
            let server = Some(server).filter(|text| text.len() <= LONGEST_SERVER);
            [&[TAG_FOUND_THROUGH][..], server.unwrap_or_default()].concat()
        }
    }
}

pub(super) fn decode_share(reader: &mut Reader<'_>) -> Result<Pairing, ProtoError> {
    reader.array().map(Pairing::Share)
}

pub(super) fn decode_proof(reader: &mut Reader<'_>) -> Result<Pairing, ProtoError> {
    reader.array().map(Pairing::Proof)
}

/// All that is left is the server, or nothing if there is none.
pub(super) fn decode_found_through(reader: &mut Reader<'_>) -> Result<Pairing, ProtoError> {
    let text = reader.rest();
    if text.len() > LONGEST_SERVER {
        return Err(ProtoError::NoServer);
    }
    let server = std::str::from_utf8(text).map_err(|_| ProtoError::NoServer)?;
    let server = (!server.is_empty()).then(|| server.to_owned());
    Ok(Pairing::FoundThrough(server))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;

    #[test]
    fn a_share_and_a_proof_are_their_tag_and_their_bytes_and_nothing_else() {
        let share = std::array::from_fn(|at| u8::try_from(at).unwrap());
        let proof = std::array::from_fn(|at| u8::try_from(100 + at).unwrap());

        for (pairing, tag, len) in [
            (Pairing::Share(share), 0x30, 33),
            (Pairing::Proof(proof), 0x31, 32),
        ] {
            let message = Message::Pairing(pairing);
            let bytes = message.encode();

            assert_eq!((bytes[0], bytes.len()), (tag, 1 + len));
            assert_eq!(
                bytes[1..4],
                if tag == 0x30 {
                    [0, 1, 2]
                } else {
                    [100, 101, 102]
                }
            );
            assert_eq!(Message::decode(bytes.clone()), Ok(message));
            let short = bytes[..len].to_vec();
            assert_eq!(Message::decode(short), Err(ProtoError::Truncated));
            let long = [&bytes[..], &[0]].concat();
            assert_eq!(Message::decode(long), Err(ProtoError::TrailingBytes));
        }
    }

    #[test]
    fn a_server_is_its_tag_and_its_text_and_none_is_the_tag_alone() {
        let found_through = |server: Option<&str>| {
            Message::Pairing(Pairing::FoundThrough(server.map(str::to_owned)))
        };
        let longest = "a".repeat(LONGEST_SERVER);
        for server in [None, Some("find.example:443/ab"), Some(&longest)] {
            let bytes = found_through(server).encode();

            assert_eq!(bytes[0], 0x32);
            assert_eq!(&bytes[1..], server.unwrap_or_default().as_bytes());
            assert_eq!(Message::decode(bytes), Ok(found_through(server)));
        }

        let too_long = "a".repeat(LONGEST_SERVER + 1);
        assert_eq!(found_through(Some(&too_long)).encode(), [0x32]);
        for nonsense in [too_long.as_bytes(), b"\xFF"] {
            let bytes = [&[0x32], nonsense].concat();
            assert_eq!(Message::decode(bytes), Err(ProtoError::NoServer));
        }
    }
}
