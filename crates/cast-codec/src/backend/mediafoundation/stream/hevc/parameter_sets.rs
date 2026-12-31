//! The parameter sets of an HEVC stream: what a slice is read by, and the
//! sequence parameter set made to say what this project's streams say
//! (`docs/protocol.md`), whatever the encoder made it say.

use super::super::bits::{BitReader, BitWriter, Malformed, escaped, unescaped};
use super::super::colours;
use super::HEADER;
use super::reference_set::ReferenceSet;

/// `general_profile_idc` of the Main profile, the one encoders are asked for.
/// A set of it has nothing after how to show its pictures.
const MAIN: u32 = 1;

/// The most sets of references that a sequence parameter set has.
const MOST_REFERENCE_SETS: u32 = 64;

/// What a slice is read by, of a sequence parameter set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Sequence {
    pub(super) id: u32,
    /// Bits of the number that says when a picture is shown.
    pub(super) order_bits: u32,
    /// Whether edges are smoothed by offsets, which a slice can turn off.
    pub(super) offsets: bool,
    pub(super) reference_sets: Vec<ReferenceSet>,
    /// How many long-term references the set names, if there may be any.
    pub(super) long_term: Option<u32>,
    /// Whether motion may be told by that of an earlier picture.
    pub(super) motion_of_others: bool,
}

/// What a slice is read by, of a picture parameter set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Picture {
    pub(super) id: u32,
    /// The sequence parameter set it goes with.
    pub(super) sequence: u32,
    pub(super) output_in_slices: bool,
    pub(super) extra_bits: u32,
    pub(super) tables_in_slices: bool,
    /// How many pictures a slice refers to, before and after, if it does not
    /// say.
    pub(super) references: [u32; 2],
    /// The quantizer that slices give theirs against.
    pub(super) quantizer: i64,
    /// Whether pictures that refer to others weigh them: those that refer
    /// to one at a time, and to two.
    pub(super) weighted: [bool; 2],
    pub(super) lists_in_slices: bool,
}

impl Sequence {
    /// Reads the sequence parameter set `unit`, header first.
    ///
    /// Returns with it the same set made to say, whatever it said before:
    ///
    /// - in which colours the pictures are: BT.601 in limited range, made
    ///   of a screen's sRGB;
    /// - that no picture is shown later than it is decoded, without which
    ///   a decoder may hold pictures back.
    ///
    /// What else the encoder said beside the colours, of timing and buffers,
    /// goes: no decoder of this project needs it.
    pub(super) fn read_and_marked(unit: &[u8]) -> Result<(Self, Vec<u8>), Malformed> {
        let payload = unescaped(unit);
        let mut bits = BitReader::after(HEADER, &payload);
        bits.number(4)?;
        // One less than there are layers of pictures that can be left out.
        let layers = bits.number(3)?;
        bits.flag()?;
        skip_profile(&mut bits, layers)?;
        let id = bits.exp_golomb()?;
        // The colours are sampled at half the size, as in all of this
        // profile.
        if bits.exp_golomb()? != 1 {
            return Err(Malformed);
        }
        // The size, and the rows and columns that are not part of the
        // picture.
        bits.exp_golomb()?;
        bits.exp_golomb()?;
        if bits.flag()? {
            for _ in 0..4 {
                bits.exp_golomb()?;
            }
        }
        // The depths of samples.
        bits.exp_golomb()?;
        bits.exp_golomb()?;
        let order_bits = bits.exp_golomb()?.saturating_add(4);

        let mut marked = BitWriter::default();
        let mut copied = 0;
        let each_layer = bits.flag()?;
        for _ in if each_layer { 0 } else { layers }..=layers {
            // The pictures that are kept.
            bits.exp_golomb()?;
            marked.copy(&payload, copied, bits.position())?;
            // How many of them are shown after one that is decoded later,
            // and for how long: none, and nothing said.
            marked.exp_golomb(0);
            marked.exp_golomb(0);
            bits.exp_golomb()?;
            bits.exp_golomb()?;
            copied = bits.position();
        }

        // The sizes of blocks, and how deep they are divided.
        for _ in 0..6 {
            bits.exp_golomb()?;
        }
        if bits.flag()? && bits.flag()? {
            skip_scaling_lists(&mut bits)?;
        }
        // Whether blocks may be divided unevenly.
        bits.flag()?;
        let offsets = bits.flag()?;
        // Whether samples may be written as they are, and how.
        if bits.flag()? {
            bits.number(8)?;
            bits.exp_golomb()?;
            bits.exp_golomb()?;
            bits.flag()?;
        }
        let reference_sets = read_reference_sets(&mut bits)?;
        let long_term = if bits.flag()? {
            let named = bits.exp_golomb()?;
            if named > 32 {
                return Err(Malformed);
            }
            for _ in 0..named {
                bits.number(order_bits)?;
                bits.flag()?;
            }
            Some(named)
        } else {
            None
        };
        let motion_of_others = bits.flag()?;
        // Whether large blocks are smoothed more.
        bits.flag()?;

        marked.copy(&payload, copied, bits.position())?;
        write_usability(&mut marked);
        // Nothing after it.
        marked.flag(false);
        Ok((
            Self {
                id,
                order_bits,
                offsets,
                reference_sets,
                long_term,
                motion_of_others,
            },
            escaped(&marked.finish()),
        ))
    }
}

impl Picture {
    /// Reads the picture parameter set `unit`, header first.
    pub(super) fn read(unit: &[u8]) -> Result<Self, Malformed> {
        let payload = unescaped(unit);
        let mut bits = BitReader::after(HEADER, &payload);
        let id = bits.exp_golomb()?;
        let sequence = bits.exp_golomb()?;
        // Whether slices may depend on others: the first of a picture never
        // does.
        bits.flag()?;
        let output_in_slices = bits.flag()?;
        let extra_bits = bits.number(3)?;
        // Whether signs may be left out.
        bits.flag()?;
        let tables_in_slices = bits.flag()?;
        let references = [bits.exp_golomb()?, bits.exp_golomb()?]
            .map(|one_less: u32| one_less.saturating_add(1));
        let quantizer = bits.signed_exp_golomb()? + 26;
        // Whether blocks beside changed ones may go by them, and whether a
        // transform may be left out.
        bits.number(2)?;
        // Whether blocks have quantizers of their own.
        if bits.flag()? {
            bits.exp_golomb()?;
        }
        // The quantizers of the colours, against that of the brightness.
        bits.signed_exp_golomb()?;
        bits.signed_exp_golomb()?;
        bits.flag()?;
        let weighted = [bits.flag()?, bits.flag()?];
        // Whether blocks may be written without loss.
        bits.flag()?;
        let is_tiled = bits.flag()?;
        // Whether rows are coded apart.
        bits.flag()?;
        if is_tiled {
            skip_tiles(&mut bits)?;
        }
        // Whether edges between slices are smoothed.
        bits.flag()?;
        // How the filter at the edges of blocks is controlled.
        if bits.flag()? {
            bits.flag()?;
            if !bits.flag()? {
                bits.signed_exp_golomb()?;
                bits.signed_exp_golomb()?;
            }
        }
        if bits.flag()? {
            skip_scaling_lists(&mut bits)?;
        }
        let lists_in_slices = bits.flag()?;
        Ok(Self {
            id,
            sequence,
            output_in_slices,
            extra_bits,
            tables_in_slices,
            references,
            quantizer,
            weighted,
            lists_in_slices,
        })
    }
}

/// Passes over the profile and level of a stream with `layers` more layers
/// than one, which has to be of the Main profile.
fn skip_profile(bits: &mut BitReader<'_>, layers: u32) -> Result<(), Malformed> {
    const PROFILE: u32 = 88;
    const LEVEL: u32 = 8;
    let skip = |bits: &mut BitReader<'_>, count| -> Result<(), Malformed> {
        for _ in 0..count {
            bits.flag()?;
        }
        Ok(())
    };
    bits.number(3)?;
    if bits.number(5)? != MAIN {
        return Err(Malformed);
    }
    skip(bits, PROFILE - 8 + LEVEL)?;
    let mut said = Vec::new();
    for _ in 0..layers {
        said.push((bits.flag()?, bits.flag()?));
    }
    if layers > 0 {
        skip(bits, 2 * (8 - layers))?;
    }
    for (has_profile, has_level) in said {
        skip(bits, if has_profile { PROFILE } else { 0 })?;
        skip(bits, if has_level { LEVEL } else { 0 })?;
    }
    Ok(())
}

fn read_reference_sets(bits: &mut BitReader<'_>) -> Result<Vec<ReferenceSet>, Malformed> {
    let count = bits.exp_golomb()?;
    if count > MOST_REFERENCE_SETS {
        return Err(Malformed);
    }
    let mut sets = Vec::new();
    for _ in 0..count {
        let set = ReferenceSet::read(bits, &sets, false)?;
        sets.push(set);
    }
    Ok(sets)
}

/// Passes over how a picture is divided into tiles.
fn skip_tiles(bits: &mut BitReader<'_>) -> Result<(), Malformed> {
    // One less than there are, each way.
    let (columns, rows) = (bits.exp_golomb()?, bits.exp_golomb()?);
    let is_even = bits.flag()?;
    if !is_even {
        for _ in 0..columns.saturating_add(rows) {
            bits.exp_golomb()?;
        }
    }
    bits.flag()?;
    Ok(())
}

/// Passes over the scaling lists of every size of block (`scaling_list_data`).
fn skip_scaling_lists(bits: &mut BitReader<'_>) -> Result<(), Malformed> {
    // How many lists there are of a size, how many entries each has, and
    // whether its first one stands apart.
    for (lists, entries, first_apart) in
        [(6, 16, false), (6, 64, false), (6, 64, true), (2, 64, true)]
    {
        for _ in 0..lists {
            if !bits.flag()? {
                // The same as another.
                bits.exp_golomb()?;
                continue;
            }
            for _ in 0..entries + u32::from(first_apart) {
                bits.signed_exp_golomb()?;
            }
        }
    }
    Ok(())
}

/// Writes the part of a sequence parameter set that says how to show its
/// pictures (`vui_parameters`).
fn write_usability(set: &mut BitWriter) {
    set.flag(true);
    // Nothing of the shape of a pixel, nor of what a display may cut off.
    set.flag(false);
    set.flag(false);
    colours::write(set);
    // Nothing of where samples of colour lie, of pictures without colour, of
    // fields (two), of what is to be shown of a picture, of timing, nor of
    // limits.
    for _ in 0..7 {
        set.flag(false);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{HEVC_PICTURE, HEVC_SEQUENCE, bytes};
    use super::*;

    #[test]
    fn the_sets_of_a_stream_say_what_a_slice_is_read_by() {
        let (sequence, _) = Sequence::read_and_marked(&bytes(HEVC_SEQUENCE)).unwrap();
        let picture = Picture::read(&bytes(HEVC_PICTURE)).unwrap();

        // As FFmpeg's `trace_headers` reads them.
        assert_eq!((sequence.id, sequence.order_bits), (0, 8));
        assert_eq!(sequence.reference_sets.len(), 1);
        assert_eq!((sequence.offsets, sequence.motion_of_others), (true, false));
        assert_eq!(sequence.long_term, None);
        assert_eq!(
            (picture.id, picture.sequence, picture.extra_bits),
            (0, 0, 0)
        );
        assert_eq!((picture.quantizer, picture.weighted), (26, [false; 2]));
    }

    #[test]
    fn a_marked_set_marked_again_stays_as_it_is() {
        let (read, marked) = Sequence::read_and_marked(&bytes(HEVC_SEQUENCE)).unwrap();

        assert_eq!(Sequence::read_and_marked(&marked), Ok((read, marked)));
    }

    #[test]
    fn a_marked_set_says_its_colours_and_that_nothing_is_held_back() {
        let set = unescaped(&bytes(HEVC_SEQUENCE));
        // NVENC's says that nothing is shown later: here three are, and for as
        // long as two more. The number of each is a one before, at bit 184.
        let mut late = BitWriter::default();
        late.copy(&set, 0, 184).unwrap();
        late.exp_golomb(3);
        late.exp_golomb(3);
        late.copy(&set, 186, set.len() * 8).unwrap();

        let (_, of_late) = Sequence::read_and_marked(&escaped(&late.finish())).unwrap();

        let (_, marked) = Sequence::read_and_marked(&bytes(HEVC_SEQUENCE)).unwrap();
        assert_eq!(of_late, marked);
        let marked = unescaped(&marked);
        // Up to where it says how to show the pictures, nothing changes.
        assert_eq!(marked[..258 / 8], set[..258 / 8]);
        let mut bits = BitReader::after(0, &marked);
        for _ in 0..258 {
            bits.flag().unwrap();
        }
        // There is such a part, with nothing of the shape of a pixel; then
        // the colours, in limited range.
        assert_eq!(bits.number(3), Ok(0b100));
        assert_eq!(bits.number(6), Ok(0b11_0101));
        assert_eq!(bits.number(8), Ok(1));
        assert_eq!(bits.number(8), Ok(13));
        assert_eq!(bits.number(8), Ok(5));
        // Nothing of seven more things, nor after them, and the one that ends
        // the unit.
        assert_eq!(bits.number(9), Ok(1));
        assert!(marked.len() * 8 - bits.position() < 8);
    }

    #[test]
    fn sets_cut_short_are_errors() {
        let (sequence, picture) = (bytes(HEVC_SEQUENCE), bytes(HEVC_PICTURE));

        assert_eq!(Sequence::read_and_marked(&sequence[..20]), Err(Malformed));
        assert_eq!(Sequence::read_and_marked(&[]), Err(Malformed));
        assert_eq!(Picture::read(&picture[..4]), Err(Malformed));
    }

    #[test]
    fn a_set_of_another_profile_is_not_read() {
        let mut sequence = bytes(HEVC_SEQUENCE);
        // Main 10, in which more may follow what is written anew.
        sequence[3] = sequence[3] & !0x1F | 2;

        assert_eq!(Sequence::read_and_marked(&sequence), Err(Malformed));
    }
}
