//! Capturer that hears a steady tone.
//!
//! It stands in for the sound of a real machine in tests and CI.

use std::f32::consts::TAU;
use std::thread;
use std::time::{Duration, Instant};

use crate::sound::{FRAME_LEN, FRAME_TIME, Frame, SILENCE, Sound};
use crate::{AudioError, Heard, SoundCapturer};

/// Periods of the tone in a frame, which makes it one of 500 Hz. They are
/// whole, so every frame is the same and each goes on where the one before
/// it ended.
const PERIODS: u8 = 5;

/// How loud the tone is, at its loudest.
const PEAK: f32 = 0.25;

/// Hears the frames of [`tone`] at the pace of a real machine.
///
/// No frame is ever left out: one that is asked for late is given at once.
#[derive(Debug)]
pub struct SyntheticCapturer {
    epoch: Instant,
    next: u32,
    limit: Option<u32>,
}

impl SyntheticCapturer {
    /// Hears a tone that began at `epoch`, from which its timestamps count
    /// too, and ends after `limit` frames, or never.
    #[must_use]
    pub fn new(epoch: Instant, limit: Option<u32>) -> Self {
        Self {
            epoch,
            next: 0,
            limit,
        }
    }
}

impl SoundCapturer for SyntheticCapturer {
    fn next_sound(&mut self, timeout: Duration) -> Result<Heard, AudioError> {
        if self.limit.is_some_and(|limit| self.next >= limit) {
            return Ok(Heard::Ended);
        }
        let pts = FRAME_TIME.saturating_mul(self.next);
        // A frame is there once its last sample is.
        let due = (pts + FRAME_TIME).saturating_sub(self.epoch.elapsed());
        thread::sleep(due.min(timeout));
        if due > timeout {
            return Ok(Heard::TimedOut);
        }
        self.next = self.next.saturating_add(1);
        Ok(Heard::Sound(Sound {
            pts,
            samples: Box::new(tone()),
        }))
    }
}

/// A frame of the tone: the same in both channels.
#[must_use]
pub fn tone() -> Frame {
    let mut frame = [SILENCE; FRAME_LEN];
    for (at, sample) in (0_u16..).zip(&mut frame) {
        let turns = f32::from(at) * f32::from(PERIODS) / 480.0;
        *sample = [(turns * TAU).sin() * PEAK; 2];
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_once_they_are_over_until_the_limit() {
        let epoch = Instant::now();
        let mut capturer = SyntheticCapturer::new(epoch, Some(3));

        for number in 0..3 {
            let heard = capturer.next_sound(Duration::from_secs(5)).unwrap();
            let Heard::Sound(sound) = heard else {
                panic!("expected sound, got {heard:?}");
            };
            assert_eq!(sound.pts, FRAME_TIME * number);
            assert!(epoch.elapsed() >= sound.pts + FRAME_TIME);
        }

        for _ in 0..2 {
            let heard = capturer.next_sound(Duration::ZERO).unwrap();
            assert_eq!(heard, Heard::Ended);
        }
    }

    #[test]
    fn a_wait_ends_when_its_time_is_up() {
        let epoch = Instant::now() + Duration::from_secs(60);
        let mut capturer = SyntheticCapturer::new(epoch, None);

        let heard = capturer.next_sound(Duration::from_millis(1)).unwrap();

        assert_eq!(heard, Heard::TimedOut);
    }

    #[test]
    fn the_tone_goes_on_from_one_frame_to_the_next() {
        let frame = tone();

        let step = (frame[1][0] - frame[0][0]).abs();
        let seam = (frame[0][0] - frame[FRAME_LEN - 1][0]).abs();

        assert!((step - seam).abs() < 1e-4, "{step} and {seam}");
        assert!((crate::sound::peak(&frame) - PEAK).abs() < 1e-3);
    }
}
