//! What an encoder is told of the rate it keeps to.

use std::num::NonZeroU32;

use cast_frame::Codec;

use crate::Target;

/// What an encoder is said to refuse that keeps to no mean with a cap.
pub(super) const CAPPED: &str = "a capped rate";

/// The frames' worth of bits an encoder may spend ahead of its rate. Four
/// is what NVENC needs to keep to it (ADR 0039). With more, Intel's makes a
/// first frame three times as large.
const BUFFERED_FRAMES: u64 = 4;

/// A rate, as an encoder is told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rate {
    /// Bits a second.
    pub(super) bitrate: u32,
    /// Bytes it may spend ahead of them.
    pub(super) buffer: u32,
}

impl Rate {
    /// What makes an encoder that was opened for `opened_for` frames a
    /// second keep to `target`.
    ///
    /// It spends by the frame, a second's worth divided by the frames it
    /// was opened for. A target of another frame rate is kept to by the
    /// bitrate that makes a frame cost what `target` lets it, because the
    /// frame rate changes only with a stream that starts anew.
    pub(super) fn of(target: Target, opened_for: NonZeroU32) -> Self {
        let within = |value: u64| u32::try_from(value).unwrap_or(u32::MAX).max(1);
        let opened_for = u64::from(opened_for.get());
        let bitrate = within(
            u64::from(target.bitrate.get()) * opened_for / u64::from(target.frame_rate.get()),
        );
        Self {
            bitrate,
            buffer: within(u64::from(bitrate) * BUFFERED_FRAMES / opened_for / 8),
        }
    }

    /// The highest bitrate a stream that was started at this rate can be
    /// told while it runs.
    ///
    /// The buffer stays what it was, and has to hold more than two frames:
    /// Intel's encoder dies of a bitrate at which it does not. That is less
    /// than twice the bitrate for a buffer of four, and is kept away from.
    pub(super) const fn highest(self) -> u32 {
        self.bitrate.saturating_add(self.bitrate / 4 * 3)
    }
}

/// Whether an encoder of `codec` that does not do what is in `refused` keeps
/// to a rate that changes in the stream that runs.
///
/// One that is left with a constant rate may not: Intel's then goes on at the
/// rate it was opened with (ADR 0058). H.264 is used all the same, because
/// there is nothing to use instead.
pub(super) fn follows_changes(codec: Codec, refused: &[&str]) -> bool {
    codec == Codec::H264 || !refused.contains(&CAPPED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hevc_is_left_where_its_encoder_keeps_to_a_constant_rate_alone() {
        assert!(follows_changes(Codec::Hevc, &[]));
        assert!(follows_changes(Codec::Hevc, &["speed"]));
        assert!(!follows_changes(Codec::Hevc, &["speed", CAPPED]));
        assert!(follows_changes(Codec::H264, &[CAPPED]));
    }

    #[test]
    fn a_frame_costs_what_the_target_lets_it_whatever_the_encoder_was_opened_for() {
        let opened = NonZeroU32::new(60).unwrap();
        let at = |bitrate, frame_rate| {
            let target = Target {
                bitrate: NonZeroU32::new(bitrate).unwrap(),
                frame_rate: NonZeroU32::new(frame_rate).unwrap(),
            };
            let Rate { bitrate, buffer } = Rate::of(target, opened);
            (bitrate, buffer)
        };

        // Four frames of 200,000 bits are 100,000 bytes.
        assert_eq!(at(12_000_000, 60), (12_000_000, 100_000));
        // Half the frames, each twice as large; and more, each smaller.
        assert_eq!(at(12_000_000, 30), (24_000_000, 200_000));
        assert_eq!(at(12_000_000, 240), (3_000_000, 25_000));
        // Never nothing, never more than can be said.
        assert_eq!(at(1, 240), (1, 1));
        assert_eq!(at(u32::MAX, 1).0, u32::MAX);
    }

    #[test]
    fn two_frames_of_the_highest_bitrate_fit_in_the_buffer_of_the_stream() {
        for frame_rate in [30, 60, 144] {
            for bitrate in [500_000, 2_000_000, 20_000_000, 100_000_000] {
                let target = Target {
                    bitrate: NonZeroU32::new(bitrate).unwrap(),
                    frame_rate: NonZeroU32::new(frame_rate).unwrap(),
                };
                let rate = Rate::of(target, target.frame_rate);

                let two_frames = rate.highest() / frame_rate * 2 / 8;

                assert!(
                    two_frames < rate.buffer,
                    "{two_frames} bytes in a buffer of {}",
                    rate.buffer
                );
                // And there is room to go up in.
                assert!(rate.highest() > bitrate / 2 * 3);
            }
        }
    }
}
