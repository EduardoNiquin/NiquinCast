//! The capturer: a thread that listens, and the frames it leaves.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::thread::Listening;
use crate::backend::capture::Queue;
use crate::{AudioError, Heard, SoundCapturer};

/// Hears what goes to the default output of the machine.
#[derive(Debug)]
pub(in crate::backend) struct WasapiCapturer {
    queue: Arc<Queue>,
    _listening: Listening,
}

impl WasapiCapturer {
    /// Starts to listen. The timestamps of the sound count from `epoch`.
    ///
    /// That there is no output to listen to is no failure: one may come.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when there is no thread to listen on. When
    /// WASAPI cannot be reached, the first call of `next_sound` says so.
    pub(in crate::backend) fn open(epoch: Instant) -> Result<Self, AudioError> {
        let queue = Arc::new(Queue::default());
        let listening = Listening::start(Arc::clone(&queue), epoch)?;
        Ok(Self {
            queue,
            _listening: listening,
        })
    }
}

impl SoundCapturer for WasapiCapturer {
    fn next_sound(&mut self, timeout: Duration) -> Result<Heard, AudioError> {
        self.queue.take(timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::{FRAME_TIME, peak};

    const PATIENCE: Duration = Duration::from_secs(5);

    #[test]
    fn a_machine_is_listened_to_whether_it_has_an_output_or_not() {
        let mut capturer = WasapiCapturer::open(Instant::now()).unwrap();

        // Long enough for an output to be asked for more than once.
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(600) {
            let heard = capturer.next_sound(Duration::from_millis(100)).unwrap();
            assert_ne!(heard, Heard::Ended);
        }

        let dropped = Instant::now();
        drop(capturer);
        assert!(dropped.elapsed() < PATIENCE, "the thread did not end");
    }

    /// Something has to play meanwhile, and nothing else than the default
    /// output needs to be there:
    ///
    /// ```text
    /// cast-audio-tests --ignored what_is_played
    /// ```
    #[test]
    #[ignore = "needs an output on which something plays"]
    fn what_is_played_is_heard_without_a_gap() {
        let epoch = Instant::now();
        let mut capturer = WasapiCapturer::open(epoch).unwrap();

        let mut loudest = 0.0_f32;
        let mut oldest = Duration::ZERO;
        let mut last: Option<Duration> = None;
        for _ in 0..500 {
            let sound = match capturer.next_sound(PATIENCE).unwrap() {
                Heard::Sound(sound) => sound,
                other => panic!("expected sound, got {other:?}"),
            };
            let age = epoch.elapsed().saturating_sub(sound.pts);
            assert!(age + FRAME_TIME / 2 > FRAME_TIME, "from the future");
            oldest = oldest.max(age);
            if let Some(last) = last {
                let step = sound.pts.saturating_sub(last);
                assert!(step.abs_diff(FRAME_TIME) < FRAME_TIME / 2, "{step:?}");
            }
            last = Some(sound.pts);
            loudest = loudest.max(peak(&sound.samples[..]));
        }
        assert!(loudest > 0.0, "nothing but silence was heard");
        // The frame itself, and a period of the output or two.
        assert!(oldest < Duration::from_millis(50), "{oldest:?} old");
    }

    /// Nothing may play: the output is kept awake with silence, of which
    /// the capturer gives a moment and then no more.
    #[test]
    #[ignore = "needs an output on which nothing plays"]
    fn an_idle_output_gives_a_moment_of_silence_and_then_nothing() {
        let mut capturer = WasapiCapturer::open(Instant::now()).unwrap();

        let mut given = 0;
        while let Heard::Sound(sound) = capturer.next_sound(Duration::from_secs(1)).unwrap() {
            assert!(peak(&sound.samples[..]) < 1e-4, "something plays");
            given += 1;
            assert!(given <= 30, "silence without end");
        }

        assert_eq!(given, 30);
    }
}
