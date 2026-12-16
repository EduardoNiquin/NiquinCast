//! Where the thread that follows the screen leaves its frames.
//!
//! Only the newest frame waits to be captured. A host that falls behind the
//! screen is handed what the screen shows now, not what it showed a while
//! ago.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cast_frame::Frame;

use crate::{CaptureError, Captured};

/// The newest frame of a screen, and how its stream ended once it has.
#[derive(Debug)]
pub(super) struct Frames {
    state: Mutex<State>,
    /// Told when a frame is left and when the stream ends.
    changed: Condvar,
}

#[derive(Debug)]
struct State {
    newest: Option<Frame>,
    end: Option<End>,
}

/// How a stream came to its end.
#[derive(Debug)]
enum End {
    /// The screen is no longer shared.
    Over,
    /// The stream failed, for the reason given.
    Failed(String),
}

impl Frames {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                newest: None,
                end: None,
            }),
            changed: Condvar::new(),
        }
    }

    /// Leaves `frame` to be captured, in place of one that was not.
    pub(super) fn put(&self, frame: Frame) {
        let replaced = self.state().newest.replace(frame);
        self.changed.notify_one();
        // Freed here, where nobody waits for it.
        drop(replaced);
    }

    /// Says that the screen is no longer shared.
    pub(super) fn end(&self) {
        self.finish(End::Over);
    }

    /// Says that the stream failed, and why.
    pub(super) fn fail(&self, reason: impl Into<String>) {
        self.finish(End::Failed(reason.into()));
    }

    /// Waits up to `timeout` for a frame and takes it.
    ///
    /// A frame that waits is still handed out after the stream has ended.
    /// How it ended is what every call after that reports.
    pub(super) fn take(&self, timeout: Duration) -> Result<Captured, CaptureError> {
        let nothing_yet = |state: &mut State| state.newest.is_none() && state.end.is_none();
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.state(), timeout, nothing_yet)
            .unwrap_or_else(PoisonError::into_inner);

        if let Some(frame) = state.newest.take() {
            return Ok(Captured::Frame(frame));
        }
        match &state.end {
            Some(End::Over) => Ok(Captured::Ended),
            Some(End::Failed(reason)) => Err(CaptureError::Backend(reason.clone().into())),
            None => Ok(Captured::TimedOut),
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

    use cast_frame::{PixelFormat, Size};

    use super::*;

    const NO_WAIT: Duration = Duration::ZERO;
    /// Longer than any of these tests waits: one that waits it out has
    /// failed.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// A frame that can be told from others by its timestamp.
    fn frame(millis: u64) -> Frame {
        let pts = Duration::from_millis(millis);
        Frame::from_packed(Size::new(1, 1), PixelFormat::Bgrx8, vec![0; 4], pts).unwrap()
    }

    /// The timestamp of the frame that `frames` hands out, in milliseconds.
    fn taken(frames: &Frames) -> u128 {
        match frames.take(NO_WAIT).unwrap() {
            Captured::Frame(frame) => frame.pts().as_millis(),
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    #[test]
    fn the_newest_frame_is_the_one_captured() {
        let frames = Frames::new();

        frames.put(frame(1));
        frames.put(frame(2));

        assert_eq!(taken(&frames), 2);
        assert!(matches!(frames.take(NO_WAIT), Ok(Captured::TimedOut)));
    }

    #[test]
    fn a_wait_ends_when_its_time_is_up() {
        const TIMEOUT: Duration = Duration::from_millis(50);
        let frames = Frames::new();

        let started = Instant::now();
        let nothing = frames.take(TIMEOUT);

        assert!(matches!(nothing, Ok(Captured::TimedOut)), "got {nothing:?}");
        assert!(started.elapsed() >= TIMEOUT);
    }

    #[test]
    fn a_wait_ends_as_soon_as_a_frame_is_left() {
        let frames = Frames::new();
        let started = Instant::now();

        let captured = thread::scope(|threads| {
            let waiting = threads.spawn(|| frames.take(PATIENCE));
            // Time for the other thread to start waiting.
            thread::sleep(Duration::from_millis(50));
            frames.put(frame(1));
            waiting.join().unwrap()
        });

        assert!(
            matches!(captured, Ok(Captured::Frame(_))),
            "got {captured:?}"
        );
        assert!(started.elapsed() < PATIENCE, "nobody woke the wait");
    }

    #[test]
    fn a_frame_that_waits_is_captured_before_the_end_is_reported() {
        let frames = Frames::new();

        frames.put(frame(1));
        frames.end();

        assert_eq!(taken(&frames), 1);
        for _ in 0..2 {
            assert!(matches!(frames.take(NO_WAIT), Ok(Captured::Ended)));
        }
    }

    #[test]
    fn a_stream_that_failed_says_why_every_time() {
        let frames = Frames::new();

        frames.fail("the desktop went away");

        for _ in 0..2 {
            let failure = frames.take(NO_WAIT).unwrap_err();
            assert!(
                matches!(&failure, CaptureError::Backend(reason) if reason.to_string().contains("went away")),
                "got {failure:?}"
            );
        }
    }

    #[test]
    fn only_the_first_end_counts() {
        let frames = Frames::new();

        frames.end();
        frames.fail("too late to matter");

        assert!(matches!(frames.take(NO_WAIT), Ok(Captured::Ended)));
    }

    #[test]
    fn the_end_wakes_whoever_waits() {
        let frames = Frames::new();
        let started = Instant::now();

        let captured = thread::scope(|threads| {
            let waiting = threads.spawn(|| frames.take(PATIENCE));
            thread::sleep(Duration::from_millis(50));
            frames.end();
            waiting.join().unwrap()
        });

        assert!(matches!(captured, Ok(Captured::Ended)), "got {captured:?}");
        assert!(started.elapsed() < PATIENCE, "nobody woke the wait");
    }
}
