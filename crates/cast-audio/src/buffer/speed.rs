//! How fast sound is played, for it to be held as long as it should be.

/// Frames that a speed is kept for: 100 ms of sound.
const FRAMES: u32 = 10;

/// The most the speed differs from that of the recording, in millionths:
/// half a percent, a twelfth of a semitone.
const FARTHEST: i64 = 5_000;

/// Takes the drift between the clocks of two machines out of the sound,
/// and brings it closer when it is held for longer than it has to be.
///
/// Sound that is held a millisecond too long is played a thousandth
/// faster, which takes about a second to put it right. Clocks that drift
/// apart by 100 millionths, as far as two sound cards may, are then a tenth
/// of a millisecond off.
#[derive(Debug)]
pub(super) struct Speed {
    /// Samples of the recording to play in the time of one.
    pace: f64,
    /// The least that a frame was held beyond what it should have been,
    /// of those since the speed was set. A frame that is held for too short
    /// is the one that comes too late, so the least is what counts.
    least: i64,
    frames: u32,
}

impl Speed {
    pub(super) fn new() -> Self {
        Self {
            pace: 1.0,
            least: i64::MAX,
            frames: 0,
        }
    }

    /// Samples of the recording to play in the time of one.
    pub(super) fn get(&self) -> f64 {
        self.pace
    }

    /// Takes note of a frame that was held for `excess` microseconds more
    /// than it should have been.
    pub(super) fn note(&mut self, excess: i64) {
        self.least = self.least.min(excess);
        self.frames += 1;
        if self.frames == FRAMES {
            let millionths = self.least.clamp(-FARTHEST, FARTHEST);
            let millionths = i32::try_from(millionths).unwrap_or_default();
            *self = Self {
                pace: 1.0 + f64::from(millionths) / 1e6,
                ..Self::new()
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(excesses: [i64; 10]) -> f64 {
        let mut speed = Speed::new();
        for excess in excesses {
            speed.note(excess);
        }
        speed.get()
    }

    fn assert_near(speed: f64, wanted: f64) {
        assert!((speed - wanted).abs() < 1e-9, "{speed}, not {wanted}");
    }

    #[test]
    fn sound_held_too_long_is_played_faster_and_too_short_slower() {
        assert_near(after([1_000; 10]), 1.001);
        assert_near(after([-2_000; 10]), 0.998);
        assert_near(after([0; 10]), 1.0);
    }

    #[test]
    fn the_frame_held_least_counts() {
        let mut excesses = [4_000; 10];
        excesses[3] = 500;
        assert_near(after(excesses), 1.0005);
    }

    #[test]
    fn the_speed_never_differs_by_more_than_half_a_percent() {
        assert_near(after([90_000; 10]), 1.005);
        assert_near(after([i64::MIN; 10]), 0.995);
    }
}
