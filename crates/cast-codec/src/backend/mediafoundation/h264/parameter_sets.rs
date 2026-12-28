//! The parameter sets of an H.264 stream: what a slice is read by, and the
//! sequence parameter set made to say what this project's streams say
//! (`docs/protocol.md`), whatever the encoder made it say.

use super::bits::{BitReader, BitWriter, Malformed, escaped, unescaped};

/// The profiles whose sequence parameter set says how its colour is
/// sampled, before the numbers of its frames.
const PROFILES_WITH_CHROMA_FORMAT: [u32; 13] =
    [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];

/// `video_format`: none in particular.
const VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
/// `colour_primaries`: those of BT.709, which sRGB shares.
const PRIMARIES_BT709: u32 = 1;
/// `transfer_characteristics`: sRGB, as a screen has it.
const TRANSFER_SRGB: u32 = 13;
/// `matrix_coefficients`: BT.601, as NVENC's streams say it.
const MATRIX_BT601: u32 = 5;
/// The longest motion vector there is, as a power of two of quarter
/// samples: no limit.
const LONGEST_VECTOR: u32 = 15;

/// What a slice is read by, of a sequence parameter set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sequence {
    pub(super) id: u32,
    pub(super) separate_colour_planes: bool,
    /// Bits of the number of a frame.
    pub(super) frame_num_bits: u32,
    pub(super) order: Order,
    /// Whether every picture is a whole frame and no field.
    pub(super) frames_only: bool,
}

/// How a slice says when its picture is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    /// By a number of this many bits.
    Counted {
        /// Bits of the number.
        bits: u32,
    },
    /// By how far it is from what the numbers of frames say, if `written`.
    Offset {
        /// Whether slices carry the difference.
        written: bool,
    },
    /// Not at all: pictures are shown as they are decoded.
    AsDecoded,
}

/// What a slice is read by, of a picture parameter set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Picture {
    pub(super) id: u32,
    /// The sequence parameter set it goes with.
    pub(super) sequence: u32,
    pub(super) coding: Coding,
    pub(super) order_in_slices: bool,
    pub(super) weighted: bool,
    /// The quantizer that slices give theirs against.
    pub(super) quantizer: i64,
    pub(super) redundant_pictures: bool,
}

/// How the blocks of a slice are coded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Coding {
    /// With tables that are the same for every slice.
    Cavlc,
    /// With one of several tables, which a slice names.
    Cabac,
}

impl Sequence {
    /// Reads the sequence parameter set `unit`, header byte first.
    ///
    /// Returns with it the same set made to say, whatever it said before:
    ///
    /// - that the numbers of frames may have gaps, so that a decoder that
    ///   never got the frames a later one is independent of goes on from
    ///   it (ADR 0036);
    /// - in which colours the pictures are: BT.601 in limited range, made
    ///   of a screen's sRGB;
    /// - that no picture is shown later than it is decoded, without which
    ///   a decoder may hold pictures back.
    ///
    /// What else the encoder said in the same place, of timing and
    /// buffers, goes: no decoder of this project needs it.
    pub(super) fn read_and_marked(unit: &[u8]) -> Result<(Self, Vec<u8>), Malformed> {
        let payload = unescaped(unit);
        let mut bits = BitReader::after_header(&payload);
        let profile = bits.number(8)?;
        // The flags of constraints and the level.
        bits.number(16)?;
        let id = bits.exp_golomb()?;
        let mut separate_colour_planes = false;
        if PROFILES_WITH_CHROMA_FORMAT.contains(&profile) {
            let chroma_format = bits.exp_golomb()?;
            if chroma_format == 3 {
                separate_colour_planes = bits.flag()?;
            }
            // The depths of samples, and whether a transform is bypassed.
            bits.exp_golomb()?;
            bits.exp_golomb()?;
            bits.flag()?;
            if bits.flag()? {
                let lists = if chroma_format == 3 { 12 } else { 8 };
                for list in 0..lists {
                    if bits.flag()? {
                        skip_scaling_list(&mut bits, if list < 6 { 16 } else { 64 })?;
                    }
                }
            }
        }
        let frame_num_bits = bits.exp_golomb()?.saturating_add(4);
        let order = match bits.exp_golomb()? {
            0 => Order::Counted {
                bits: bits.exp_golomb()?.saturating_add(4),
            },
            1 => {
                let always_zero = bits.flag()?;
                bits.signed_exp_golomb()?;
                bits.signed_exp_golomb()?;
                for _ in 0..bits.exp_golomb()? {
                    bits.signed_exp_golomb()?;
                }
                Order::Offset {
                    written: !always_zero,
                }
            }
            2 => Order::AsDecoded,
            _ => return Err(Malformed),
        };
        let references = bits.exp_golomb()?;

        let gaps_at = bits.position();
        bits.flag()?;
        let after_gaps = bits.position();
        // The size in macroblocks.
        bits.exp_golomb()?;
        bits.exp_golomb()?;
        let frames_only = bits.flag()?;
        if !frames_only {
            bits.flag()?;
        }
        bits.flag()?;
        // The rows and columns that are not part of the picture.
        if bits.flag()? {
            for _ in 0..4 {
                bits.exp_golomb()?;
            }
        }
        let usability_at = bits.position();

        let mut marked = BitWriter::default();
        marked.copy(&payload, 0, gaps_at)?;
        marked.flag(true);
        marked.copy(&payload, after_gaps, usability_at)?;
        write_usability(&mut marked, references);
        Ok((
            Self {
                id,
                separate_colour_planes,
                frame_num_bits,
                order,
                frames_only,
            },
            escaped(&marked.finish()),
        ))
    }
}

impl Picture {
    /// Reads the picture parameter set `unit`, header byte first.
    pub(super) fn read(unit: &[u8]) -> Result<Self, Malformed> {
        let payload = unescaped(unit);
        let mut bits = BitReader::after_header(&payload);
        let id = bits.exp_golomb()?;
        let sequence = bits.exp_golomb()?;
        let coding = if bits.flag()? {
            Coding::Cabac
        } else {
            Coding::Cavlc
        };
        let order_in_slices = bits.flag()?;
        // Groups of slices, which only the Baseline profile has and no
        // encoder makes.
        if bits.exp_golomb()? != 0 {
            return Err(Malformed);
        }
        // The pictures referred to, unless a slice says otherwise.
        bits.exp_golomb()?;
        bits.exp_golomb()?;
        let weighted = bits.flag()?;
        bits.number(2)?;
        let quantizer = bits.signed_exp_golomb()? + 26;
        bits.signed_exp_golomb()?;
        bits.signed_exp_golomb()?;
        // How the filter at the edges of blocks is controlled, and whether
        // whole blocks refer to changed ones.
        bits.number(2)?;
        let redundant_pictures = bits.flag()?;
        Ok(Self {
            id,
            sequence,
            coding,
            order_in_slices,
            weighted,
            quantizer,
            redundant_pictures,
        })
    }
}

/// Writes the part of a sequence parameter set that says how to show its
/// pictures (`vui_parameters`), for a stream that refers back to at most
/// `references` pictures.
fn write_usability(set: &mut BitWriter, references: u32) {
    set.flag(true);
    // Nothing of the shape of a pixel, nor of what a display may cut off.
    set.flag(false);
    set.flag(false);
    set.flag(true);
    set.number(VIDEO_FORMAT_UNSPECIFIED, 3);
    // Limited range.
    set.flag(false);
    set.flag(true);
    set.number(PRIMARIES_BT709, 8);
    set.number(TRANSFER_SRGB, 8);
    set.number(MATRIX_BT601, 8);
    // Nothing of where samples of colour lie, of timing, of the buffers
    // of a receiver (two kinds), nor of fields.
    for _ in 0..5 {
        set.flag(false);
    }
    set.flag(true);
    // Vectors may point outside the picture; nothing of the most bytes of
    // a picture and bits of a block.
    set.flag(true);
    set.exp_golomb(0);
    set.exp_golomb(0);
    set.exp_golomb(LONGEST_VECTOR);
    set.exp_golomb(LONGEST_VECTOR);
    // No picture is shown after one that is decoded later, and a decoder
    // keeps no more of them than are referred to.
    set.exp_golomb(0);
    set.exp_golomb(references);
}

/// Passes over a scaling list of `size` entries.
fn skip_scaling_list(bits: &mut BitReader<'_>, size: usize) -> Result<(), Malformed> {
    let (mut last, mut next) = (8_i64, 8_i64);
    for _ in 0..size {
        if next != 0 {
            let delta = bits.signed_exp_golomb()?;
            next = (last + delta).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::bytes;
    use super::*;

    /// The sequence parameter set NVENC made for 1920×1080 in the High
    /// profile with 16 pictures to refer to, which does not allow gaps, and
    /// its picture parameter set.
    const SEQUENCE: &str =
        "67640033ac2b0880f0044fcb80b5010d05400000fa000075303800001e84800411aef2e0f8e1508c";
    const PICTURE: &str = "68eb8f2c";

    #[test]
    fn a_sequence_parameter_set_says_what_a_slice_is_read_by() {
        let (read, _) = Sequence::read_and_marked(&bytes(SEQUENCE)).unwrap();

        assert_eq!(
            read,
            Sequence {
                id: 0,
                separate_colour_planes: false,
                frame_num_bits: 8,
                order: Order::AsDecoded,
                frames_only: true,
            }
        );
    }

    #[test]
    fn a_marked_set_allows_gaps_and_says_its_colours_and_that_nothing_is_held_back() {
        let set = unescaped(&bytes(SEQUENCE));

        let (_, marked) = Sequence::read_and_marked(&bytes(SEQUENCE)).unwrap();

        let marked = unescaped(&marked);
        // Up to the flag for gaps, bit 57, nothing changes.
        assert_eq!(marked[..7], set[..7]);
        let mut bits = BitReader::after_header(&marked);
        bits.number(32).unwrap();
        bits.number(17).unwrap();
        assert_eq!(bits.position(), 57);
        assert_eq!(bits.flag(), Ok(true));
        // 120 by 68 macroblocks, whole frames, and the 8 rows of 1088 that
        // 1080 does not have.
        assert_eq!(bits.exp_golomb(), Ok(119));
        assert_eq!(bits.exp_golomb(), Ok(67));
        assert_eq!(bits.number(3), Ok(0b111));
        let cropped = [(); 4].map(|()| bits.exp_golomb().unwrap());
        assert_eq!(cropped, [0, 0, 0, 4]);
        // How to show the pictures: the colours, in limited range...
        assert_eq!(bits.number(4), Ok(0b1001));
        assert_eq!(bits.number(5), Ok(0b1_0101));
        assert_eq!(bits.number(8), Ok(1));
        assert_eq!(bits.number(8), Ok(13));
        assert_eq!(bits.number(8), Ok(5));
        // ...nothing of five more things, and the limits.
        assert_eq!(bits.number(7), Ok(0b000_0011));
        let limits = [(); 6].map(|()| bits.exp_golomb().unwrap());
        assert_eq!(limits, [0, 0, 15, 15, 0, 16]);
        // The one that ends the unit.
        assert_eq!(bits.flag(), Ok(true));
        assert!(marked.len() * 8 - bits.position() < 8);
    }

    #[test]
    fn a_marked_set_marked_again_stays_as_it_is() {
        let (read, marked) = Sequence::read_and_marked(&bytes(SEQUENCE)).unwrap();

        assert_eq!(Sequence::read_and_marked(&marked), Ok((read, marked)));
    }

    #[test]
    fn a_picture_parameter_set_says_what_a_slice_is_read_by() {
        assert_eq!(
            Picture::read(&bytes(PICTURE)),
            Ok(Picture {
                id: 0,
                sequence: 0,
                coding: Coding::Cabac,
                order_in_slices: false,
                weighted: false,
                quantizer: 26,
                redundant_pictures: false,
            })
        );
    }

    #[test]
    fn sets_cut_short_are_errors() {
        let set = bytes(SEQUENCE);

        assert_eq!(Sequence::read_and_marked(&set[..5]), Err(Malformed));
        assert_eq!(Sequence::read_and_marked(&[]), Err(Malformed));
        assert_eq!(Picture::read(&bytes(PICTURE)[..2]), Err(Malformed));
    }
}
