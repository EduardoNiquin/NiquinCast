//! The header of a slice of H.264, read for how fine its picture is.

use super::super::bits::{BitReader, Malformed, unescaped};
use super::HEADER;
use super::parameter_sets::{Coding, Order, Picture, Sequence};

/// Bytes at the start of a slice that hold its header, with room to
/// spare: the longest an encoder makes, one that reorders and marks the
/// pictures it refers to, takes some forty.
const HEADER_AT_MOST: usize = 256;

/// The kind of unit that is a slice of a picture that refers to no other,
/// after which nothing refers to a picture before it.
pub(super) const KEYFRAME: u8 = 5;

/// The set `slice` says it is made with: the number of its picture
/// parameter set.
pub(super) fn picture_set_of(slice: &[u8]) -> Result<u32, Malformed> {
    let payload = unescaped(start_of(slice));
    let mut bits = BitReader::after(HEADER, &payload);
    // Its first block and its type.
    bits.exp_golomb()?;
    bits.exp_golomb()?;
    bits.exp_golomb()
}

/// The quantizer that `slice`, header byte first, starts with: the lower,
/// the finer.
pub(super) fn quantizer_of(
    slice: &[u8],
    sequence: &Sequence,
    picture: &Picture,
) -> Result<u32, Malformed> {
    let header = *slice.first().ok_or(Malformed)?;
    let is_keyframe = header & 0x1F == KEYFRAME;
    let is_referred_to = header & 0x60 != 0;
    let payload = unescaped(start_of(slice));
    let mut bits = BitReader::after(HEADER, &payload);
    bits.exp_golomb()?;
    // The types from five on say that the whole picture is of that type.
    let refers_to_others = match bits.exp_golomb()? % 5 {
        0 => true,
        2 => false,
        // Pictures that refer to later ones, and two types nobody makes.
        _ => return Err(Malformed),
    };
    bits.exp_golomb()?;
    if sequence.separate_colour_planes {
        bits.number(2)?;
    }
    bits.number(sequence.frame_num_bits)?;
    let is_field = !sequence.frames_only && bits.flag()?;
    if is_field {
        bits.flag()?;
    }
    if is_keyframe {
        bits.exp_golomb()?;
    }
    match sequence.order {
        Order::Counted { bits: count } => {
            bits.number(count)?;
            if picture.order_in_slices && !is_field {
                bits.signed_exp_golomb()?;
            }
        }
        Order::Offset { written: true } => {
            bits.signed_exp_golomb()?;
            if picture.order_in_slices && !is_field {
                bits.signed_exp_golomb()?;
            }
        }
        Order::Offset { written: false } | Order::AsDecoded => {}
    }
    if picture.redundant_pictures {
        bits.exp_golomb()?;
    }
    if refers_to_others {
        // How many pictures it refers to, if not as many as its set says,
        // and in which order.
        if bits.flag()? {
            bits.exp_golomb()?;
        }
        if bits.flag()? {
            while bits.exp_golomb()? != 3 {
                bits.exp_golomb()?;
            }
        }
        // Weights of the pictures referred to come here, which would take
        // knowing how many there are. No encoder for a screen uses them.
        if picture.weighted {
            return Err(Malformed);
        }
    }
    if is_referred_to {
        skip_marking(&mut bits, is_keyframe)?;
    }
    if picture.coding == Coding::Cabac && refers_to_others {
        bits.exp_golomb()?;
    }
    let quantizer = picture.quantizer + bits.signed_exp_golomb()?;
    u32::try_from(quantizer).map_err(|_| Malformed)
}

/// Passes over what a slice says of which pictures are kept to refer to.
fn skip_marking(bits: &mut BitReader<'_>, is_keyframe: bool) -> Result<(), Malformed> {
    if is_keyframe {
        bits.number(2)?;
        return Ok(());
    }
    if !bits.flag()? {
        return Ok(());
    }
    loop {
        match bits.exp_golomb()? {
            0 => return Ok(()),
            // One picture less, one long-term picture less, how many
            // long-term ones there may be, and this one is one.
            1 | 2 | 4 | 6 => {
                bits.exp_golomb()?;
            }
            // An earlier picture becomes a long-term one.
            3 => {
                bits.exp_golomb()?;
                bits.exp_golomb()?;
            }
            // None is kept.
            5 => {}
            _ => return Err(Malformed),
        }
    }
}

fn start_of(slice: &[u8]) -> &[u8] {
    &slice[..slice.len().min(HEADER_AT_MOST)]
}

#[cfg(test)]
mod tests {
    use super::super::super::bits::{BitWriter, escaped};
    use super::*;

    const SEQUENCE: Sequence = Sequence {
        id: 0,
        separate_colour_planes: false,
        frame_num_bits: 4,
        order: Order::Counted { bits: 6 },
        frames_only: true,
    };
    const PICTURE: Picture = Picture {
        id: 1,
        sequence: 0,
        coding: Coding::Cabac,
        order_in_slices: false,
        weighted: false,
        quantizer: 26,
        redundant_pictures: false,
    };

    /// The start of a slice of the unit header `header` and the type
    /// `kind`, up to where its picture is ordered.
    fn slice(header: u32, kind: u32) -> BitWriter {
        let mut bits = BitWriter::default();
        bits.number(header, 8);
        bits.exp_golomb(0);
        bits.exp_golomb(kind);
        bits.exp_golomb(PICTURE.id);
        // Its number: zeros, which put bytes in the way that are taken out.
        bits.number(0, SEQUENCE.frame_num_bits);
        bits
    }

    #[test]
    fn a_keyframe_says_how_fine_it_starts() {
        let mut bits = slice(0x65, 7);
        // Which keyframe it is, its place in time, and how it is kept.
        bits.exp_golomb(0);
        bits.number(0, 6);
        bits.number(0b01, 2);
        // Four finer than 26: minus four is the ninth number.
        bits.exp_golomb(8);
        let unit = escaped(&bits.finish());

        assert_eq!(picture_set_of(&unit), Ok(1));
        assert_eq!(quantizer_of(&unit, &SEQUENCE, &PICTURE), Ok(22));
    }

    #[test]
    fn a_frame_that_refers_to_a_long_term_picture_and_becomes_one_is_read_through() {
        let mut bits = slice(0x61, 5);
        bits.number(3, 6);
        // One picture is referred to, the long-term one numbered zero.
        bits.flag(true);
        bits.exp_golomb(0);
        bits.flag(true);
        bits.exp_golomb(2);
        bits.exp_golomb(0);
        bits.exp_golomb(3);
        // Two long-term pictures are kept, this one as the second.
        bits.flag(true);
        for number in [4, 2, 6, 1, 0] {
            bits.exp_golomb(number);
        }
        // The tables of CABAC, and ten coarser than 26.
        bits.exp_golomb(1);
        bits.exp_golomb(19);
        let unit = escaped(&bits.finish());

        assert_eq!(quantizer_of(&unit, &SEQUENCE, &PICTURE), Ok(36));
    }

    #[test]
    fn a_slice_that_refers_to_later_pictures_or_weighs_them_is_not_read() {
        let bidirectional = slice(0x01, 6).finish();
        let mut weighing = slice(0x61, 5);
        weighing.number(0, 6);
        weighing.number(0b00, 2);
        // What would be read as the rest, were there no weights.
        weighing.number(u32::MAX, 16);
        let weighing = weighing.finish();
        let weighted = Picture {
            weighted: true,
            ..PICTURE
        };

        assert_eq!(
            quantizer_of(&bidirectional, &SEQUENCE, &PICTURE),
            Err(Malformed)
        );
        assert_eq!(
            quantizer_of(&weighing, &SEQUENCE, &weighted),
            Err(Malformed)
        );
    }
}
