//! How fine the card may make a picture, and when it may not.

/// The finest quantizer the card is let use. Without a floor the card goes on
/// refining a picture that does not change, at megabits a second for as long
/// as it stays (ADR 0021). A higher one leaves much of a rate unspent on a
/// picture in motion, which is then coarser than it had to be (ADR 0078).
pub(super) const FLOOR: u32 = 18;

/// The quantizer at which a picture that does not change is fine enough: the
/// eye can tell none finer (ADR 0021). Down to the floor it would only take
/// longer and cost more, at a low rate without getting there (ADR 0078).
pub(super) const FINE: u32 = 22;

/// How many frames after a loss are made no finer than [`FINE`]: half a second
/// of a stream of 60 frames a second.
const MENDING: u32 = 30;

/// The floor on quality from one frame to the next.
///
/// The frame after a loss is made from an older one than the frame before it,
/// and has all to say that changed since: as fine as the card may make it, it
/// would be as large as a keyframe, on a connection that just lost something.
#[derive(Debug, Default)]
pub(super) struct Floor {
    /// How many frames are still to be made that are smaller for being
    /// coarser.
    mending: u32,
}

impl Floor {
    /// Takes note that the client lost a frame.
    pub(super) const fn lost(&mut self) {
        self.mending = MENDING;
    }

    /// The finest quantizer for the next frame.
    pub(super) const fn of_next(&mut self) -> u32 {
        if self.mending == 0 {
            return FLOOR;
        }
        self.mending -= 1;
        FINE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_on_quality_and_what_is_fine_are_those_measured_on_the_card() {
        // ADR 0078: at 40 Mbit/s a game is 2 dB closer at 18 than at 22, and
        // 0.3 to 0.6 further off than at 16.
        assert_eq!(FLOOR, 18);
        // ADR 0021: a desktop is as fine at 22 as at 16, and half the size.
        assert_eq!(FINE, 22);
    }

    #[test]
    fn the_frames_after_a_loss_are_no_finer_than_can_be_seen_for_half_a_second() {
        let mut floor = Floor::default();
        assert_eq!(floor.of_next(), FLOOR);

        floor.lost();
        for _ in 0..10 {
            assert_eq!(floor.of_next(), FINE);
        }
        // Another one meanwhile: from there on.
        floor.lost();
        for frame in 0..30 {
            assert_eq!(floor.of_next(), FINE, "frame {frame}");
        }

        assert_eq!(floor.of_next(), FLOOR);
    }
}
