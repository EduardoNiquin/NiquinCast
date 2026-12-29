//! Binary encoding of [`Pairing`].

use super::Reader;
use crate::{Pairing, ProtoError};

pub(super) const TAG_SHARE: u8 = 0x30;
pub(super) const TAG_PROOF: u8 = 0x31;

pub(super) fn encode(pairing: &Pairing) -> Vec<u8> {
    match pairing {
        Pairing::Share(share) => [&[TAG_SHARE][..], share].concat(),
        Pairing::Proof(proof) => [&[TAG_PROOF][..], proof].concat(),
    }
}

pub(super) fn decode_share(reader: &mut Reader<'_>) -> Result<Pairing, ProtoError> {
    reader.array().map(Pairing::Share)
}

pub(super) fn decode_proof(reader: &mut Reader<'_>) -> Result<Pairing, ProtoError> {
    reader.array().map(Pairing::Proof)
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
}
