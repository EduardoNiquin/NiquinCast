//! What a Linux desktop plays, through PipeWire.
//!
//! PipeWire lets any program of the session listen to what goes to an
//! output, without a question to its user. This capturer listens to the
//! default one and is moved along when another becomes the default, which
//! the session manager does. It need not be a sound card.
//!
//! # Threads
//!
//! PipeWire calls back on a thread of this capturer that runs its loop.
//! There the samples are cut into frames, which wait for `next_sound`.

mod cutter;
mod queue;
mod stream;

use std::sync::Arc;
use std::time::{Duration, Instant};

use self::queue::Queue;
use self::stream::Following;
use crate::{AudioError, Heard, SoundCapturer};

/// Hears what goes to the default output of the session.
#[derive(Debug)]
pub(super) struct PipewireCapturer {
    queue: Arc<Queue>,
    _following: Following,
}

impl PipewireCapturer {
    /// Starts to listen. The timestamps of the sound count from `epoch`.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when PipeWire cannot be reached.
    pub(super) fn open(epoch: Instant) -> Result<Self, AudioError> {
        let queue = Arc::new(Queue::default());
        let following = Following::start(Arc::clone(&queue), epoch)?;
        Ok(Self {
            queue,
            _following: following,
        })
    }
}

impl SoundCapturer for PipewireCapturer {
    fn next_sound(&mut self, timeout: Duration) -> Result<Heard, AudioError> {
        self.queue.take(timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::{FRAME_TIME, peak};

    /// Listens to the session's own PipeWire, or to one that
    /// `PIPEWIRE_RUNTIME_DIR` leads to, which plays nothing aloud if its
    /// only output is a null sink.
    ///
    /// A test cannot bring a session along, so this one runs only when
    /// asked. Something has to play meanwhile, for instance:
    ///
    /// ```text
    /// pw-cat --playback music.wav
    /// cargo test -p cast-audio --features pipewire -- --ignored what_is_played
    /// ```
    #[test]
    #[ignore = "needs a PipeWire session in which something plays"]
    fn what_is_played_is_heard_without_a_gap() {
        const PATIENCE: Duration = Duration::from_secs(5);
        let epoch = Instant::now();
        let mut capturer = PipewireCapturer::open(epoch).unwrap();

        let mut loudest = 0.0_f32;
        let mut last: Option<Duration> = None;
        for _ in 0..200 {
            let sound = match capturer.next_sound(PATIENCE).unwrap() {
                Heard::Sound(sound) => sound,
                other => panic!("expected sound, got {other:?}"),
            };
            assert!(epoch.elapsed() + FRAME_TIME > sound.pts);
            if let Some(last) = last {
                let step = sound.pts.saturating_sub(last);
                assert!(step.abs_diff(FRAME_TIME) < FRAME_TIME / 2, "{step:?}");
            }
            last = Some(sound.pts);
            loudest = loudest.max(peak(&sound.samples[..]));
        }
        assert!(loudest > 0.0, "nothing but silence was heard");
    }
}
