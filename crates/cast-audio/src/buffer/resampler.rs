//! Plays sound a little faster or slower than it was recorded.
//!
//! Each sample that comes out is worked out from the sixteen around its
//! place in what went in, by a windowed sinc. At the speed of the recording
//! the samples come out as they went in, eight samples later.

use std::collections::VecDeque;
use std::f64::consts::PI;

use crate::sound::{SILENCE, Stereo};

/// Samples that each new one is worked out from.
const TAPS: usize = 16;
/// Those of them that lie before its place, not counting the last one.
const BEFORE: usize = TAPS / 2 - 1;
/// Half of them, as a distance.
const HALF: f64 = 8.0;
/// Places between two samples for which the weights are kept. Between two
/// such places they are taken to lie on a line.
const PLACES: u32 = 256;

type Weights = [f32; TAPS];

/// What was put in and has not come out yet, and how far it was played.
#[derive(Debug)]
pub(super) struct Resampler {
    /// The weights for each place between two samples, and for the end.
    weights: Vec<Weights>,
    input: VecDeque<Stereo>,
    /// How far past the last of the samples `BEFORE` the next one lies, as
    /// a share of the way to the one after it. Less than 1.
    place: f64,
}

impl Resampler {
    pub(super) fn new() -> Self {
        Self {
            weights: (0..=PLACES)
                .map(|place| weights_at(f64::from(place) / f64::from(PLACES)))
                .collect(),
            input: VecDeque::from([SILENCE; BEFORE]),
            place: 0.0,
        }
    }

    /// Puts in what follows.
    pub(super) fn put(&mut self, samples: &[Stereo]) {
        self.input.extend(samples);
    }

    /// The next sample, after which the place moves on by `speed` samples:
    /// 1 plays as recorded. None until more is put in.
    pub(super) fn next(&mut self, speed: f64) -> Option<Stereo> {
        if self.input.len() < TAPS {
            return None;
        }
        let weights = self.weights();
        let mut sample = SILENCE;
        for (input, weight) in self.input.iter().zip(weights) {
            sample[0] += input[0] * weight;
            sample[1] += input[1] * weight;
        }

        self.place += speed;
        while self.place >= 1.0 {
            self.place -= 1.0;
            self.input.pop_front();
        }
        Some(sample)
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the place is from 0 to 1, so its number among 256 fits"
    )]
    fn weights(&self) -> Weights {
        let place = self.place * f64::from(PLACES);
        let below = place as usize;
        let share = place.fract() as f32;
        let (Some(low), Some(high)) = (self.weights.get(below), self.weights.get(below + 1)) else {
            return Weights::default();
        };
        std::array::from_fn(|tap| low[tap] + (high[tap] - low[tap]) * share)
    }
}

/// How much each of the samples around a new one counts, `place` of the way
/// from the one before it to the one after.
fn weights_at(place: f64) -> Weights {
    let mut distance = -HALF - place;
    let distances = [(); TAPS].map(|()| {
        distance += 1.0;
        distance
    });
    let weights = distances.map(|distance| sinc(distance) * window(distance));
    // Together they count for one, so that a level stays what it is.
    let sum: f64 = weights.iter().sum();
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a weight is rounded to the precision of a sample"
    )]
    weights.map(|weight| (weight / sum) as f32)
}

fn sinc(distance: f64) -> f64 {
    if distance == 0.0 {
        1.0
    } else {
        (PI * distance).sin() / (PI * distance)
    }
}

/// Blackman's window, over the samples that count.
fn window(distance: f64) -> f64 {
    if distance.abs() >= HALF {
        return 0.0;
    }
    let turn = PI * distance / HALF;
    0.42 + 0.5 * turn.cos() + 0.08 * (2.0 * turn).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone of `hertz` at sample `at`, in the left channel, and its
    /// opposite in the right.
    fn tone(hertz: f64, at: f64) -> Stereo {
        #[allow(clippy::cast_possible_truncation, reason = "a sample is an f32")]
        let sample = (2.0 * PI * hertz * at / 48_000.0).sin() as f32;
        [sample, -sample]
    }

    /// How much louder a tone is than what is wrong with it once it was
    /// played at `speed`, in decibels.
    fn cleanness(hertz: f64, speed: f64) -> f64 {
        const LEN: u32 = 9_600;
        let mut resampler = Resampler::new();
        let input: Vec<Stereo> = (0..LEN).map(|at| tone(hertz, f64::from(at))).collect();
        resampler.put(&input);

        let (mut signal, mut noise) = (0.0, 0.0);
        let mut at = 0.0;
        while let Some(sample) = resampler.next(speed) {
            let wanted = tone(hertz, at);
            // The first few are worked out from the silence before them.
            if at > 100.0 {
                signal += f64::from(wanted[0]).powi(2);
                noise += f64::from(sample[0] - wanted[0]).powi(2);
                noise += f64::from(sample[1] - wanted[1]).powi(2);
            }
            at += speed;
        }
        10.0 * (signal / noise).log10()
    }

    #[test]
    fn sound_at_its_own_speed_comes_out_as_it_went_in() {
        let mut resampler = Resampler::new();
        let input: Vec<Stereo> = (0..100).map(|at| tone(5_000.0, f64::from(at))).collect();
        resampler.put(&input);

        let output: Vec<Stereo> = std::iter::from_fn(|| resampler.next(1.0)).collect();

        assert_eq!(output.len(), input.len() - (TAPS - 1 - BEFORE));
        for (output, input) in output.iter().zip(&input) {
            assert!((output[0] - input[0]).abs() < 1e-6);
            assert!((output[1] - input[1]).abs() < 1e-6);
        }
    }

    #[test]
    fn a_tone_stays_clean_at_another_speed() {
        for speed in [0.995, 1.0001, 1.005] {
            for (hertz, at_least) in [(440.0, 80.0), (5_000.0, 70.0), (12_000.0, 50.0)] {
                let cleanness = cleanness(hertz, speed);
                assert!(
                    cleanness > at_least,
                    "{hertz} Hz at {speed}: {cleanness:.1} dB"
                );
            }
        }
    }

    #[test]
    fn a_higher_speed_takes_more_in_for_as_much_out() {
        for (speed, wanted) in [(0.995, 10_050), (1.005, 9_950)] {
            let mut resampler = Resampler::new();
            resampler.put(&vec![SILENCE; 10_000]);

            let came_out = std::iter::from_fn(|| resampler.next(speed)).count();

            assert!(came_out.abs_diff(wanted) < 12, "{came_out} at {speed}");
        }
    }
}
