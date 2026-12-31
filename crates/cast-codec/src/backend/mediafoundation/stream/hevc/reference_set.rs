//! Which pictures before and after it one refers to, or keeps for others
//! (`st_ref_pic_set`).
//!
//! A slice may say it by how it differs from a set of the sequence parameter
//! set, and has more in it the more pictures it refers to. So all of it has to
//! be understood to find what comes after.

use super::super::bits::{BitReader, Malformed};

/// The most pictures that are kept.
const MOST: u32 = 16;

/// The pictures of a set, those shown before the one that has it first, and
/// the nearest first among each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ReferenceSet(Vec<Reference>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reference {
    /// How many pictures later than the one that has the set it is shown.
    distance: i64,
    /// Whether that one refers to it, and not only later ones.
    is_used: bool,
}

impl ReferenceSet {
    /// Reads the set that follows `before`, those of its sequence parameter
    /// set: the next of them, or that of a slice if `in_slice` says so.
    pub(super) fn read(
        bits: &mut BitReader<'_>,
        before: &[Self],
        in_slice: bool,
    ) -> Result<Self, Malformed> {
        if !before.is_empty() && bits.flag()? {
            Self::read_by_another(bits, before, in_slice)
        } else {
            Self::read_plainly(bits)
        }
    }

    fn read_plainly(bits: &mut BitReader<'_>) -> Result<Self, Malformed> {
        let (earlier, later) = (bits.exp_golomb()?, bits.exp_golomb()?);
        if earlier.saturating_add(later) > MOST {
            return Err(Malformed);
        }
        let mut references = Vec::new();
        for (count, direction) in [(earlier, -1), (later, 1)] {
            let mut distance = 0;
            for _ in 0..count {
                distance += direction * (i64::from(bits.exp_golomb()?) + 1);
                references.push(Reference {
                    distance,
                    is_used: bits.flag()?,
                });
            }
        }
        Ok(Self(references))
    }

    /// Reads a set that says how it differs from one of those `before`.
    fn read_by_another(
        bits: &mut BitReader<'_>,
        before: &[Self],
        in_slice: bool,
    ) -> Result<Self, Malformed> {
        // One of the parameter set always goes by the one just before it.
        let back = if in_slice { bits.exp_golomb()? } else { 0 };
        let back = usize::try_from(back).map_err(|_| Malformed)?;
        let other = before.iter().rev().nth(back).ok_or(Malformed)?;
        let is_earlier = bits.flag()?;
        let moved = i64::from(bits.exp_golomb()?) + 1;
        let moved = if is_earlier { -moved } else { moved };

        // The pictures of the other set, and the one that has it.
        let mut references = Vec::new();
        let distances = other.0.iter().map(|reference| reference.distance);
        for distance in distances.chain([0]) {
            let is_used = bits.flag()?;
            let is_kept = is_used || bits.flag()?;
            let distance = distance + moved;
            if is_kept && distance != 0 {
                references.push(Reference { distance, is_used });
            }
        }
        if references.len() > MOST as usize {
            return Err(Malformed);
        }
        references.sort_by_key(|reference| (reference.distance > 0, reference.distance.abs()));
        Ok(Self(references))
    }

    /// How many pictures the one that has the set refers to.
    pub(super) fn used(&self) -> usize {
        self.0.iter().filter(|reference| reference.is_used).count()
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::bits::BitWriter;
    use super::*;

    fn set(references: &[(i64, bool)]) -> ReferenceSet {
        let reference = |&(distance, is_used)| Reference { distance, is_used };
        ReferenceSet(references.iter().map(reference).collect())
    }

    /// Reads what `write` writes, as a set after `before`.
    fn read(
        before: &[ReferenceSet],
        in_slice: bool,
        write: impl FnOnce(&mut BitWriter),
    ) -> Result<ReferenceSet, Malformed> {
        let mut bits = BitWriter::default();
        write(&mut bits);
        let bytes = bits.finish();
        let mut bits = BitReader::after(0, &bytes);
        let read = ReferenceSet::read(&mut bits, before, in_slice)?;
        // Nothing is left but what ends the unit.
        assert!(bits.flag()?);
        assert!(bytes.len() * 8 - bits.position() < 8);
        Ok(read)
    }

    #[test]
    fn a_set_says_its_pictures_from_the_nearest_to_the_furthest() {
        let made = read(&[], false, |bits| {
            bits.exp_golomb(2);
            bits.exp_golomb(1);
            // One before, four before, and two after.
            for (further, is_used) in [(0, true), (2, false), (1, true)] {
                bits.exp_golomb(further);
                bits.flag(is_used);
            }
        });

        assert_eq!(made, Ok(set(&[(-1, true), (-4, false), (2, true)])));
        assert_eq!(made.unwrap().used(), 2);
    }

    #[test]
    fn a_set_that_goes_by_another_has_its_pictures_moved_and_the_one_that_had_it() {
        // The picture before had these, and this one is shown one later.
        let before = [
            set(&[(-3, true)]),
            set(&[(-1, true), (-4, true), (1, true)]),
        ];

        let made = read(&before, false, |bits| {
            bits.flag(true);
            bits.flag(true);
            bits.exp_golomb(0);
            // Refers to the first, keeps the second, and the third is itself.
            bits.flag(true);
            bits.flag(false);
            bits.flag(true);
            bits.flag(true);
            // And refers to the picture before.
            bits.flag(true);
        });

        assert_eq!(made, Ok(set(&[(-1, true), (-2, true), (-5, false)])));
    }

    #[test]
    fn a_slice_says_which_set_it_goes_by() {
        let before = [set(&[(-3, true)]), set(&[(-1, true)])];

        let made = read(&before, true, |bits| {
            bits.flag(true);
            bits.exp_golomb(1);
            bits.flag(false);
            bits.exp_golomb(1);
            bits.flag(true);
            // The one that had it is left out.
            bits.flag(false);
            bits.flag(false);
        });

        // Two earlier than that one.
        assert_eq!(made, Ok(set(&[(-1, true)])));
        assert_eq!(
            read(&before, true, |bits| {
                bits.flag(true);
                bits.exp_golomb(2);
            }),
            Err(Malformed)
        );
    }

    #[test]
    fn more_pictures_than_any_decoder_keeps_are_an_error() {
        let made = read(&[], false, |bits| {
            bits.exp_golomb(9);
            bits.exp_golomb(8);
            for _ in 0..17 {
                bits.exp_golomb(0);
                bits.flag(true);
            }
        });

        assert_eq!(made, Err(Malformed));
    }
}
