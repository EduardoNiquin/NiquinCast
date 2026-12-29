//! Turns the sound of any number of speakers into stereo.
//!
//! Windows would do it too, and does not say how. What is said in a film
//! comes from the speaker in the middle, so how much of that one is left
//! matters.

use crate::sound::{SILENCE, Stereo};

/// Half the power of a speaker: what each side gets of one in the middle,
/// and what is left of one behind the listener, as ITU-R BS.775 has it.
const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// How much of a speaker goes to either side. `bit` is the one that stands
/// for it in a channel mask of Windows.
fn sides_of(bit: u32) -> Stereo {
    match bit {
        0 => [1.0, 0.0],
        1 => [0.0, 1.0],
        // In front, in the middle.
        2 => [HALF; 2],
        // On the left: behind, near the middle, at the side, and two above.
        4 | 6 | 9 | 12 | 15 => [HALF, 0.0],
        // The same on the right.
        5 | 7 | 10 | 14 | 17 => [0.0, HALF],
        // Behind in the middle, and three above.
        8 | 11 | 13 | 16 => [0.5; 2],
        // The subwoofer, of which speakers that play stereo make nothing
        // good, and speakers that Windows does not know yet.
        _ => SILENCE,
    }
}

/// Folds samples of 32-bit float into stereo.
///
/// Levels stay what they are, so that stereo that plays on an output of
/// more speakers is as loud as on one of two. Where all of them are loud at
/// once the sum goes over 1, and is cut off where it is played.
#[derive(Debug)]
pub(super) struct Downmix {
    /// How much of each channel goes to either side.
    weights: Vec<Stereo>,
}

impl Downmix {
    /// For sound of that many `channels`, which belong to the speakers in
    /// `mask`, from its lowest bit on.
    pub(super) fn of(channels: u16, mask: u32) -> Self {
        let channels = usize::from(channels);
        let weights = if channels == 1 {
            // Whatever speaker it is for, there is no other.
            vec![[1.0; 2]]
        } else {
            // Without a mask the first two are the left and the right.
            let mask = if mask == 0 { 0b11 } else { mask };
            (0..u32::BITS)
                .filter(|bit| mask & (1 << bit) != 0)
                .map(sides_of)
                .chain(std::iter::repeat(SILENCE))
                .take(channels)
                .collect()
        };
        Self { weights }
    }

    /// Writes the samples in `bytes`, one channel after the other, to `out`
    /// after what it holds.
    pub(super) fn fold(&self, bytes: &[u8], out: &mut Vec<Stereo>) {
        let (values, _) = bytes.as_chunks::<4>();
        // No channels at all are no sound.
        let channels = self.weights.len().max(1);
        out.extend(values.chunks_exact(channels).map(|sample| {
            let mut sides = SILENCE;
            for (value, weight) in sample.iter().zip(&self.weights) {
                let value = f32::from_le_bytes(*value);
                sides[0] += value * weight[0];
                sides[1] += value * weight[1];
            }
            sides
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The masks of Windows for 5.1 with speakers at the sides, 5.1 with
    /// speakers behind, and 7.1.
    const SIDES: u32 = 0x60f;
    const BEHIND: u32 = 0x3f;
    const SEVEN: u32 = 0x63f;

    fn folded(channels: u16, mask: u32, samples: &[f32]) -> Vec<Stereo> {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = Vec::new();
        Downmix::of(channels, mask).fold(&bytes, &mut out);
        out
    }

    #[test]
    fn stereo_stays_what_it_is() {
        let samples = [0.5, -1.0, 0.25, 0.75];
        for mask in [0b11, 0] {
            assert_eq!(folded(2, mask, &samples), [[0.5, -1.0], [0.25, 0.75]]);
        }
    }

    #[test]
    fn one_channel_is_heard_on_both_sides_as_loud_as_it_is() {
        // The speaker in the middle, as Windows names the only one.
        assert_eq!(folded(1, 4, &[0.5, -1.0]), [[0.5; 2], [-1.0; 2]]);
    }

    #[test]
    fn the_middle_is_heard_on_both_sides_and_the_subwoofer_on_none() {
        for (channels, mask) in [(6, SIDES), (6, BEHIND), (8, SEVEN)] {
            let mut samples = vec![0.0; channels.into()];
            samples[2] = 1.0;
            samples[3] = 1.0;

            assert_eq!(folded(channels, mask, &samples), [[HALF; 2]]);
        }
    }

    #[test]
    fn speakers_behind_and_at_the_sides_are_heard_on_their_side() {
        for mask in [SIDES, BEHIND] {
            let folded = folded(6, mask, &[0.0, 0.0, 0.0, 0.0, 1.0, 0.5]);
            assert_eq!(folded, [[HALF, HALF * 0.5]]);
        }
        let folded = folded(8, SEVEN, &[0.25, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0]);
        assert_eq!(folded, [[0.25 + HALF * 0.5, HALF]]);
    }

    #[test]
    fn channels_of_no_known_speaker_are_left_out() {
        // More of them than the mask names, none named, and one past the
        // last speaker there is.
        assert_eq!(folded(3, 0b11, &[0.5, 0.25, 1.0]), [[0.5, 0.25]]);
        assert_eq!(folded(4, 0, &[0.5, 0.25, 1.0, 1.0]), [[0.5, 0.25]]);
        assert_eq!(folded(2, 1 | 1 << 20, &[0.5, 1.0]), [[0.5, 0.0]]);
    }

    #[test]
    fn what_does_not_fill_a_sample_is_left() {
        assert_eq!(folded(2, 0b11, &[0.5, 0.25, 1.0]), [[0.5, 0.25]]);
        assert_eq!(folded(0, 0, &[0.5]), [SILENCE]);
    }
}
