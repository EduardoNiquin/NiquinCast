//! The header of a slice of HEVC, read for how fine its picture is.

use super::super::bits::{BitReader, Malformed, unescaped};
use super::parameter_sets::{Picture, Sequence};
use super::reference_set::ReferenceSet;
use super::{FIRST_KEYFRAME, HEADER, kind_of};

/// Bytes at the start of a slice that hold its header, with room to spare:
/// one that names sixteen pictures that it refers to takes about a hundred.
const HEADER_AT_MOST: usize = 256;

/// Pictures that begin a stream and say nothing of others (`IDR_W_RADL` and
/// `IDR_N_LP`).
const BEGINS_ANEW: [u8; 2] = [19, 20];
/// The last kind of unit whose slices say whether pictures before them that
/// were not shown yet still are to be.
const LAST_THAT_BEGINS: u8 = 23;

/// How many pictures each block of a slice may be made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refers {
    Twice,
    Once,
    Never,
}

/// The set `slice` says it is made with: the number of its picture parameter
/// set. It has to be the first slice of its picture, as only that one says
/// all that is read here.
pub(super) fn picture_set_of(slice: &[u8]) -> Result<u32, Malformed> {
    let payload = unescaped(start_of(slice));
    let mut bits = BitReader::after(HEADER, &payload);
    begin(&mut bits, kind_of(*slice.first().ok_or(Malformed)?))
}

/// Reads up to the number of the picture parameter set, and returns it.
fn begin(bits: &mut BitReader<'_>, kind: u8) -> Result<u32, Malformed> {
    if !bits.flag()? {
        return Err(Malformed);
    }
    if (FIRST_KEYFRAME..=LAST_THAT_BEGINS).contains(&kind) {
        bits.flag()?;
    }
    bits.exp_golomb()
}

/// The quantizer that `slice`, header first, starts with: the lower, the
/// finer.
pub(super) fn quantizer_of(
    slice: &[u8],
    sequence: &Sequence,
    picture: &Picture,
) -> Result<u32, Malformed> {
    let kind = kind_of(*slice.first().ok_or(Malformed)?);
    let payload = unescaped(start_of(slice));
    let mut bits = BitReader::after(HEADER, &payload);
    begin(&mut bits, kind)?;
    bits.number(picture.extra_bits)?;
    let refers = match bits.exp_golomb()? {
        0 => Refers::Twice,
        1 => Refers::Once,
        2 => Refers::Never,
        _ => return Err(Malformed),
    };
    if picture.output_in_slices {
        bits.flag()?;
    }
    let mut referred_to = 0;
    let mut motion_of_others = false;
    if !BEGINS_ANEW.contains(&kind) {
        referred_to = read_references(&mut bits, sequence)?;
        motion_of_others = sequence.motion_of_others && bits.flag()?;
    }
    if sequence.offsets {
        // Of the brightness and of the colours.
        bits.number(2)?;
    }
    if refers != Refers::Never {
        skip_prediction(&mut bits, picture, refers, referred_to, motion_of_others)?;
    }
    let quantizer = picture.quantizer + bits.signed_exp_golomb()?;
    u32::try_from(quantizer).map_err(|_| Malformed)
}

/// Reads which pictures the one of a slice refers to, and returns how many.
fn read_references(bits: &mut BitReader<'_>, sequence: &Sequence) -> Result<usize, Malformed> {
    // When it is shown.
    bits.number(sequence.order_bits)?;
    let sets = &sequence.reference_sets;
    let is_of_the_sequence = bits.flag()?;
    let mut used = if is_of_the_sequence {
        let place = bits.number(bits_for(sets.len()))?;
        let place = usize::try_from(place).map_err(|_| Malformed)?;
        sets.get(place).ok_or(Malformed)?.used()
    } else {
        ReferenceSet::read(bits, sets, true)?.used()
    };
    let Some(named) = sequence.long_term else {
        return Ok(used);
    };
    // Those the sequence parameter set names, of which it is not kept here
    // whether they are referred to, and those the slice names.
    if named > 0 && bits.exp_golomb()? > 0 {
        return Err(Malformed);
    }
    for _ in 0..bits.exp_golomb()? {
        bits.number(sequence.order_bits)?;
        used += usize::from(bits.flag()?);
        if bits.flag()? {
            bits.exp_golomb()?;
        }
    }
    Ok(used)
}

/// Passes over how the blocks of a slice are made from the pictures it
/// `refers` to, of the `referred_to` ones that there are.
fn skip_prediction(
    bits: &mut BitReader<'_>,
    picture: &Picture,
    refers: Refers,
    referred_to: usize,
    motion_of_others: bool,
) -> Result<(), Malformed> {
    let lists = if refers == Refers::Twice { 2 } else { 1 };
    let mut lengths = picture.references;
    if bits.flag()? {
        for length in &mut lengths[..lists] {
            *length = bits.exp_golomb()?.saturating_add(1);
        }
    }
    if picture.lists_in_slices && referred_to > 1 {
        for &length in &lengths[..lists] {
            if bits.flag()? {
                for _ in 0..length {
                    bits.number(bits_for(referred_to))?;
                }
            }
        }
    }
    if refers == Refers::Twice {
        // Whether motion against the second list is left out.
        bits.flag()?;
    }
    if picture.tables_in_slices {
        bits.flag()?;
    }
    if motion_of_others {
        // Of which list the picture is that it goes by, and which one of it.
        let is_of_the_first = refers == Refers::Once || bits.flag()?;
        if lengths[usize::from(!is_of_the_first)] > 1 {
            bits.exp_golomb()?;
        }
    }
    // Weights of the pictures referred to come here, which no encoder for a
    // screen uses.
    if picture.weighted[lists - 1] {
        return Err(Malformed);
    }
    // How many ways to take over motion there are.
    bits.exp_golomb()?;
    Ok(())
}

/// The bits it takes to name one of `count`.
fn bits_for(count: usize) -> u32 {
    count.next_power_of_two().ilog2()
}

fn start_of(slice: &[u8]) -> &[u8] {
    &slice[..slice.len().min(HEADER_AT_MOST)]
}

#[cfg(test)]
mod tests {
    use super::super::super::bits::{BitWriter, escaped};
    use super::*;

    /// As Intel's encoder writes them, or nearly: a slice names the pictures
    /// it refers to by a set of the sequence, and refers to two even where
    /// they are one.
    fn sequence() -> Sequence {
        let mut sets = BitWriter::default();
        // Two sets: the picture before, and the two before.
        sets.exp_golomb(1);
        sets.exp_golomb(0);
        sets.exp_golomb(0);
        sets.flag(true);
        sets.flag(false);
        sets.exp_golomb(2);
        sets.exp_golomb(0);
        for _ in 0..2 {
            sets.exp_golomb(0);
            sets.flag(true);
        }
        let sets = sets.finish();
        let mut bits = BitReader::after(0, &sets);
        let one = ReferenceSet::read(&mut bits, &[], false).unwrap();
        let two = ReferenceSet::read(&mut bits, std::slice::from_ref(&one), false).unwrap();
        assert_eq!((one.used(), two.used()), (1, 2));
        Sequence {
            id: 0,
            order_bits: 8,
            offsets: true,
            reference_sets: vec![one, two],
            long_term: None,
            motion_of_others: true,
        }
    }

    const PICTURE: Picture = Picture {
        id: 1,
        sequence: 0,
        output_in_slices: false,
        extra_bits: 0,
        tables_in_slices: true,
        references: [1, 1],
        quantizer: 26,
        weighted: [false, false],
        lists_in_slices: true,
    };

    /// The start of the first slice of a picture, a unit of `kind`, that
    /// refers to others as `refers` says.
    fn slice(kind: u32, refers: u32) -> BitWriter {
        let mut bits = BitWriter::default();
        bits.number(kind << 1, 8);
        bits.number(1, 8);
        bits.flag(true);
        if kind >= 16 {
            bits.flag(false);
        }
        bits.exp_golomb(PICTURE.id);
        bits.exp_golomb(refers);
        bits
    }

    fn read(bits: BitWriter, sequence: &Sequence, picture: &Picture) -> Result<u32, Malformed> {
        let unit = escaped(&bits.finish());
        assert_eq!(picture_set_of(&unit), Ok(PICTURE.id));
        quantizer_of(&unit, sequence, picture)
    }

    #[test]
    fn a_keyframe_says_how_fine_it_starts() {
        let mut bits = slice(19, 2);
        // Offsets for the brightness and the colours.
        bits.number(0b11, 2);
        // Four finer than 26.
        bits.exp_golomb(8);

        assert_eq!(read(bits, &sequence(), &PICTURE), Ok(22));
    }

    #[test]
    fn a_frame_that_refers_to_two_pictures_in_two_lists_is_read_through() {
        let mut bits = slice(1, 0);
        // Its number, zeros, which put bytes in the way that are taken out;
        // and the second set of the sequence.
        bits.number(0, 8);
        bits.flag(true);
        bits.number(1, 1);
        // Motion by that of another picture, and offsets.
        bits.flag(true);
        bits.number(0b11, 2);
        // Two pictures in the first list and one in the second, and the
        // first in another order.
        bits.flag(true);
        bits.exp_golomb(1);
        bits.exp_golomb(0);
        bits.flag(true);
        bits.number(0b10, 2);
        bits.flag(false);
        // Motion against the second list, and the tables.
        bits.number(0b01, 2);
        // The motion is that of the second picture of the first list.
        bits.flag(true);
        bits.exp_golomb(1);
        bits.exp_golomb(0);
        // Ten coarser than 26.
        bits.exp_golomb(19);

        assert_eq!(read(bits, &sequence(), &PICTURE), Ok(36));
    }

    #[test]
    fn a_frame_that_refers_to_a_long_term_picture_is_read_through() {
        let sequence = Sequence {
            long_term: Some(0),
            ..sequence()
        };
        let mut bits = slice(1, 1);
        bits.number(9, 8);
        // A set of its own, without pictures: it goes by none of the others.
        bits.flag(false);
        bits.flag(false);
        bits.exp_golomb(0);
        bits.exp_golomb(0);
        // One long-term picture, by its number and by how long ago it was.
        bits.exp_golomb(1);
        bits.number(200, 8);
        bits.flag(true);
        bits.flag(true);
        bits.exp_golomb(3);
        bits.flag(false);
        bits.number(0b11, 2);
        // As many as its set says, one: no order, and none to choose from.
        bits.flag(false);
        bits.flag(false);
        bits.exp_golomb(0);
        bits.exp_golomb(2);

        assert_eq!(read(bits, &sequence, &PICTURE), Ok(25));
    }

    #[test]
    fn a_slice_that_weighs_what_it_refers_to_is_not_read() {
        let weighted = Picture {
            weighted: [true, false],
            ..PICTURE
        };
        let mut bits = slice(1, 1);
        bits.number(9, 8);
        bits.flag(true);
        bits.number(0, 1);
        // What would be read as the rest, were there no weights.
        bits.number(u32::MAX, 32);

        assert_eq!(read(bits, &sequence(), &weighted), Err(Malformed));
    }

    #[test]
    fn a_slice_that_is_not_the_first_of_its_picture_is_not_read() {
        assert_eq!(picture_set_of(&[0x02, 0x01, 0x40, 0x80]), Err(Malformed));
        assert_eq!(picture_set_of(&[]), Err(Malformed));
    }
}
