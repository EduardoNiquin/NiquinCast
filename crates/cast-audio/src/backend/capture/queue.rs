//! Where the thread that listens leaves its frames.
//!
//! Unlike pictures, every frame of sound counts, so they wait in line. The
//! line is short: whoever does not take them for long is handed what plays
//! now, not what played a while ago.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::sound::Sound;
use crate::{AudioError, Heard};

/// The most frames that wait: 200 ms.
const MOST: usize = 20;

/// Frames that wait, and how the stream ended once it has.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    state: Mutex<State>,
    /// Told when a frame is left and when the stream ends.
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    waiting: VecDeque<Sound>,
    end: Option<End>,
}

/// How a stream came to its end.
#[derive(Debug)]
enum End {
    /// There is nothing to listen to any more.
    Over,
    /// The stream failed.
    Failed(Failure),
}

/// Why a stream failed, kept so that it can be said again every time it is
/// asked for.
#[derive(Debug, Clone)]
struct Failure(Arc<dyn Error + Send + Sync>);

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}

impl Queue {
    /// Leaves `sound` to be taken after what waits. When too much does, the
    /// oldest goes.
    pub(crate) fn put(&self, sound: Sound) {
        let mut state = self.state();
        if state.waiting.len() == MOST {
            state.waiting.pop_front();
        }
        state.waiting.push_back(sound);
        drop(state);
        self.changed.notify_one();
    }

    /// Says that there will be no more.
    pub(crate) fn end(&self) {
        self.finish(End::Over);
    }

    /// Says that the stream failed, and why.
    pub(crate) fn fail(&self, cause: impl Into<Box<dyn Error + Send + Sync>>) {
        self.finish(End::Failed(Failure(Arc::from(cause.into()))));
    }

    /// Waits up to `timeout` for a frame and takes it.
    ///
    /// Frames that wait are still handed out after the stream has ended.
    /// How it ended is what every call after that reports.
    pub(crate) fn take(&self, timeout: Duration) -> Result<Heard, AudioError> {
        let nothing_yet = |state: &mut State| state.waiting.is_empty() && state.end.is_none();
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.state(), timeout, nothing_yet)
            .unwrap_or_else(PoisonError::into_inner);

        if let Some(sound) = state.waiting.pop_front() {
            return Ok(Heard::Sound(sound));
        }
        match &state.end {
            Some(End::Over) => Ok(Heard::Ended),
            Some(End::Failed(failure)) => Err(AudioError::Backend(Box::new(failure.clone()))),
            None => Ok(Heard::TimedOut),
        }
    }

    /// Only the first end counts: it is the one that happened.
    fn finish(&self, end: End) {
        self.state().end.get_or_insert(end);
        self.changed.notify_one();
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use super::*;
    use crate::sound::{FRAME_LEN, SILENCE};

    /// Longer than any of these tests waits: one that waits it out has
    /// failed.
    const PATIENCE: Duration = Duration::from_secs(10);

    fn sound(millis: u64) -> Sound {
        Sound {
            pts: Duration::from_millis(millis),
            samples: Box::new([SILENCE; FRAME_LEN]),
        }
    }

    /// The timestamps of what waits, in milliseconds.
    fn waiting(queue: &Queue) -> Vec<u128> {
        std::iter::from_fn(|| match queue.take(Duration::ZERO) {
            Ok(Heard::Sound(sound)) => Some(sound.pts.as_millis()),
            _ => None,
        })
        .collect()
    }

    #[test]
    fn frames_are_taken_in_the_order_they_were_left() {
        let queue = Queue::default();

        for millis in 0..3 {
            queue.put(sound(millis));
        }

        assert_eq!(waiting(&queue), [0, 1, 2]);
        assert_eq!(queue.take(Duration::ZERO).unwrap(), Heard::TimedOut);
    }

    #[test]
    fn the_oldest_frames_go_when_nobody_takes_them() {
        let queue = Queue::default();

        for millis in 0..25 {
            queue.put(sound(millis));
        }

        assert_eq!(waiting(&queue), (5..25).collect::<Vec<u128>>());
    }

    #[test]
    fn a_wait_ends_as_soon_as_a_frame_is_left() {
        let queue = Queue::default();
        let started = Instant::now();

        let heard = thread::scope(|threads| {
            let taking = threads.spawn(|| queue.take(PATIENCE));
            // Time for the other thread to start waiting.
            thread::sleep(Duration::from_millis(50));
            queue.put(sound(1));
            taking.join().unwrap()
        });

        assert_eq!(heard.unwrap(), Heard::Sound(sound(1)));
        assert!(started.elapsed() < PATIENCE, "nobody woke the wait");
    }

    #[test]
    fn what_waits_is_taken_before_the_end_is_reported() {
        let queue = Queue::default();

        queue.put(sound(1));
        queue.fail("the sound went away");
        queue.end();

        assert_eq!(waiting(&queue), [1]);
        for _ in 0..2 {
            let failure = queue.take(Duration::ZERO).unwrap_err();
            assert!(
                matches!(&failure, AudioError::Backend(why) if why.to_string().contains("went away")),
                "got {failure:?}"
            );
        }
    }

    #[test]
    fn an_end_is_reported_every_time() {
        let queue = Queue::default();

        queue.end();

        for _ in 0..2 {
            assert_eq!(queue.take(PATIENCE).unwrap(), Heard::Ended);
        }
    }
}
