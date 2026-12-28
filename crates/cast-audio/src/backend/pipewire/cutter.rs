//! Cuts what PipeWire gives, in blocks of any length, into frames, says
//! when each was captured, and leaves out silence.

use std::time::Duration;

use crate::sound::{FRAME_LEN, FRAME_TIME, SAMPLE_RATE, Sound, Stereo, peak};

/// Frames of silence that are given before no more are: 300 ms. Opus takes
/// half of that to fall quiet itself, and whoever plays the sound has to
/// hear it fall quiet to tell a pause from a loss.
const LAST_ONES: u32 = 30;

/// A sample below this, half a step of 16 bits, is silence.
const SILENT: f32 = 1.0 / 65_536.0;

/// Sound that comes this much earlier or later than what came before it
/// ends does not go on from there: something was left out.
const A_GAP: Duration = Duration::from_millis(30);

/// How much of what a block is off by is put right with it: a sixty-fourth.
/// A thread is woken a little early or late every time, and sound has no
/// such steps; the clock of a sound card drifts, and has to be followed.
const FOLLOWED: u32 = 64;

/// Turns blocks of samples into frames.
#[derive(Debug, Default)]
pub(super) struct Cutter {
    /// Samples that do not fill a frame yet.
    begun: Vec<Stereo>,
    /// When the first of them was captured.
    pts: Option<Duration>,
    /// How many frames of silence came last, in a row.
    silent: u32,
}

impl Cutter {
    /// Takes `block`, whose last sample was captured at `end`, and gives
    /// each frame that is full to `give`.
    pub(super) fn cut(&mut self, block: &[Stereo], end: Duration, mut give: impl FnMut(Sound)) {
        let measured = end.saturating_sub(lasting(self.begun.len() + block.len()));
        let mut pts = match self.pts {
            Some(expected) if expected.abs_diff(measured) <= A_GAP => {
                let step = expected.abs_diff(measured) / FOLLOWED;
                if measured > expected {
                    expected + step
                } else {
                    expected.saturating_sub(step)
                }
            }
            // The rest of a frame that something is missing from would be
            // played at the wrong time.
            Some(_) => {
                self.begun.clear();
                end.saturating_sub(lasting(block.len()))
            }
            None => measured,
        };

        self.begun.extend_from_slice(block);
        let (frames, rest) = self.begun.as_chunks::<FRAME_LEN>();
        for frame in frames {
            if peak(frame) >= SILENT {
                self.silent = 0;
            } else {
                self.silent = self.silent.saturating_add(1);
            }
            if self.silent <= LAST_ONES {
                let samples = Box::new(*frame);
                give(Sound { pts, samples });
            }
            pts += FRAME_TIME;
        }
        self.begun.drain(..self.begun.len() - rest.len());
        self.pts = Some(pts);
    }
}

/// How long `samples` last.
fn lasting(samples: usize) -> Duration {
    let samples = u32::try_from(samples).unwrap_or(u32::MAX);
    Duration::from_secs(samples.into()) / SAMPLE_RATE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::SILENCE;

    const LOUD: Stereo = [0.5, -0.5];

    fn cut(cutter: &mut Cutter, block: &[Stereo], end: Duration) -> Vec<Sound> {
        let mut frames = Vec::new();
        cutter.cut(block, end, |frame| frames.push(frame));
        frames
    }

    fn millis(frames: &[Sound]) -> Vec<u128> {
        frames
            .iter()
            .map(|frame| (frame.pts + Duration::from_micros(500)).as_millis())
            .collect()
    }

    #[test]
    fn blocks_of_any_length_become_frames_that_follow_each_other() {
        for len in [100, 256, 480, 1_024] {
            let mut cutter = Cutter::default();
            let samples: Vec<Stereo> = (0..9_600_u16)
                .map(|at| [f32::from(at) + 1.0, -f32::from(at)])
                .collect();

            let mut frames = Vec::new();
            let mut given = 0;
            for block in samples.chunks(len) {
                given += block.len();
                let end = Duration::from_secs(1) + lasting(given);
                frames.extend(cut(&mut cutter, block, end));
            }

            assert_eq!(frames.len(), 20, "blocks of {len}");
            let cut: Vec<Stereo> = frames.iter().flat_map(|frame| *frame.samples).collect();
            assert_eq!(cut, samples);
            let wanted: Vec<u128> = (0..20).map(|number| 1_000 + number * 10).collect();
            assert_eq!(millis(&frames), wanted, "blocks of {len}");
        }
    }

    #[test]
    fn a_block_that_comes_late_moves_its_frame_by_a_little() {
        let mut cutter = Cutter::default();
        let block = [LOUD; FRAME_LEN];
        cut(&mut cutter, &block, Duration::from_millis(10));

        let late = cut(&mut cutter, &block, Duration::from_micros(26_400));

        assert_eq!(late[0].pts, Duration::from_micros(10_100));
    }

    #[test]
    fn a_clock_that_drifts_is_followed() {
        let mut cutter = Cutter::default();
        let block = [LOUD; FRAME_LEN];

        // A sound card that is 200 millionths slow, for 100 s: 20 ms.
        let mut last = Vec::new();
        for number in 1..=10_000 {
            last = cut(&mut cutter, &block, Duration::from_micros(10_002) * number);
        }

        let captured = Duration::from_millis(100_020 - 10);
        let off = last[0].pts.abs_diff(captured);
        assert!(off < Duration::from_millis(1), "{off:?} off");
    }

    #[test]
    fn after_a_gap_sound_begins_anew() {
        let mut cutter = Cutter::default();
        cut(&mut cutter, &[LOUD; 200], Duration::from_millis(100));

        let after = cut(&mut cutter, &[[0.1; 2]; 480], Duration::from_secs(5));

        assert_eq!(millis(&after), [4_990]);
        // The rest of a frame from before the gap is not in it.
        assert_eq!(*after[0].samples, [[0.1; 2]; 480]);
    }

    #[test]
    fn silence_is_given_for_a_while_and_then_left_out() {
        let mut cutter = Cutter::default();
        let mut given = |sample: Stereo, frames: std::ops::Range<u32>| {
            frames
                .flat_map(|number| {
                    let end = FRAME_TIME * (number + 1);
                    cut(&mut cutter, &[sample; FRAME_LEN], end)
                })
                .collect::<Vec<Sound>>()
        };

        assert_eq!(given(LOUD, 0..5).len(), 5);
        assert_eq!(given([1e-6; 2], 5..100).len(), 30);
        // The first that sounds again says when it was.
        assert_eq!(millis(&given(LOUD, 100..101)), [1_000]);
        assert_eq!(given(SILENCE, 101..102).len(), 1);
    }

    #[test]
    fn silence_from_the_start_is_left_out_too() {
        let mut cutter = Cutter::default();

        let frames = cut(
            &mut cutter,
            &vec![SILENCE; 480 * 40],
            Duration::from_secs(1),
        );

        assert_eq!(frames.len(), 30);
    }
}
