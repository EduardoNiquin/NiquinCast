//! Where the thread that follows the screen leaves its frames.
//!
//! Only the newest frame waits to be captured. A host that falls behind the
//! screen is handed what the screen shows now, not what it showed a while
//! ago. The same goes for the pointer, which waits beside it.

use std::error::Error;
use std::fmt;
use std::num::NonZeroU32;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cast_frame::{Frame, FrameBuffer, PointerNews, UntoldPointer};

use crate::{CaptureError, Captured, Pictures};

/// How many pictures in a row may be of no use before the stream fails: half
/// a second of a screen that moves. One is a slip of the desktop, and a
/// desktop that never makes sense is not waited for.
const MOST_LEFT_OUT: u32 = 30;

/// The newest frame of a screen, what became of its pointer since somebody
/// asked, and how its stream ended once it has.
#[derive(Debug)]
pub(super) struct Frames {
    state: Mutex<State>,
    /// Told when a frame or news of the pointer are left and when the stream
    /// ends.
    changed: Condvar,
}

#[derive(Debug)]
struct State {
    newest: Option<Frame>,
    pointer: UntoldPointer,
    /// What became of the pictures since somebody asked.
    pictures: Pictures,
    /// The most pictures a second the desktop sends, once it has said so.
    at_most: Option<NonZeroU32>,
    /// Pictures that were of no use since the last that was.
    left_out: u32,
    end: Option<End>,
}

/// How a stream came to its end.
#[derive(Debug)]
enum End {
    /// The screen is no longer shared.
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

impl Frames {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                newest: None,
                pointer: UntoldPointer::default(),
                pictures: Pictures::default(),
                at_most: None,
                left_out: 0,
                end: None,
            }),
            changed: Condvar::new(),
        }
    }

    /// Leaves `frame` to be captured, in place of one that was not.
    ///
    /// A frame that comes after the end of its stream is discarded: nothing
    /// follows an end.
    pub(super) fn put(&self, frame: Frame) {
        let unwanted = {
            let mut state = self.state();
            state.left_out = 0;
            if state.end.is_some() {
                Some(frame)
            } else {
                let replaced = state.newest.replace(frame);
                state.pictures.shown += 1;
                state.pictures.missed += u64::from(replaced.is_some());
                replaced
            }
        };
        self.changed.notify_one();
        // Freed here, where nobody waits for it.
        drop(unwanted);
    }

    /// Takes note of the most pictures a second the desktop sends from now on,
    /// if it says.
    pub(super) fn come_at_most(&self, at_most: Option<NonZeroU32>) {
        self.state().at_most = at_most;
    }

    /// The most pictures a second the desktop sends, if it has said so.
    pub(super) fn at_most(&self) -> Option<NonZeroU32> {
        self.state().at_most
    }

    /// Counts `pictures` that the desktop sent and that were not copied: a
    /// newer one had come by then.
    pub(super) fn passed_over(&self, pictures: u64) {
        let counted = &mut self.state().pictures;
        counted.shown += pictures;
        counted.missed += pictures;
    }

    /// What became of the pictures the desktop sent since this was last
    /// asked. It sends no more than it was asked for.
    pub(super) fn pictures(&self) -> Pictures {
        std::mem::take(&mut self.state().pictures)
    }

    /// Leaves `news` of the pointer to be captured, in place of what they
    /// make old. Those that come after the end of the stream are discarded,
    /// as a frame is.
    pub(super) fn say(&self, news: PointerNews) {
        {
            let mut state = self.state();
            if state.end.is_some() {
                return;
            }
            state.pointer.add(news);
        }
        self.changed.notify_one();
    }

    /// Leaves out the frame that waits, if its picture is on the graphics
    /// card: whoever takes frames from now on takes them in memory alone.
    pub(super) fn drop_any_on_the_card(&self) {
        let unwanted = {
            let mut state = self.state();
            let on_the_card = state
                .newest
                .as_ref()
                .is_some_and(|frame| matches!(frame.buffer(), FrameBuffer::Gpu(_)));
            if on_the_card {
                state.newest.take()
            } else {
                None
            }
        };
        // Freed here, where nobody waits for it.
        drop(unwanted);
    }

    /// Says that the screen is no longer shared.
    pub(super) fn end(&self) {
        self.finish(End::Over);
    }

    /// Says that the stream failed, and why.
    pub(super) fn fail(&self, cause: impl Into<Box<dyn Error + Send + Sync>>) {
        self.finish(End::Failed(Failure(Arc::from(cause.into()))));
    }

    /// Takes note of a picture that is of no use, and why. The screen goes on
    /// showing the one before, and the stream fails only when none is of use
    /// any more. The desktop had it, and nobody gets it: it is missed.
    pub(super) fn leave_out(&self, cause: impl Into<Box<dyn Error + Send + Sync>>) {
        let cause = cause.into();
        let left_out = {
            let mut state = self.state();
            state.left_out = state.left_out.saturating_add(1);
            state.pictures.shown += 1;
            state.pictures.missed += 1;
            state.left_out
        };
        if left_out >= MOST_LEFT_OUT {
            self.fail(cause);
        } else if left_out == 1 {
            tracing::warn!(%cause, "a picture of the screen is of no use and is left out");
        }
    }

    /// Whether the stream has ended, so that a frame would be discarded.
    pub(super) fn is_over(&self) -> bool {
        self.state().end.is_some()
    }

    /// Waits up to `timeout` for a frame or news of the pointer, and takes
    /// them: the pointer first, which is said in no time.
    ///
    /// A frame that waits is still handed out after the stream has ended.
    /// How it ended is what every call after that reports.
    pub(super) fn take(&self, timeout: Duration) -> Result<Captured, CaptureError> {
        let nothing_yet = |state: &mut State| {
            state.newest.is_none() && state.pointer.is_empty() && state.end.is_none()
        };
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.state(), timeout, nothing_yet)
            .unwrap_or_else(PoisonError::into_inner);

        if let Some(news) = state.pointer.take() {
            return Ok(Captured::Pointer(news));
        }
        if let Some(frame) = state.newest.take() {
            return Ok(Captured::Frame(frame));
        }
        match &state.end {
            Some(End::Over) => Ok(Captured::Ended),
            Some(End::Failed(failure)) => Err(CaptureError::Backend(Box::new(failure.clone()))),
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
    fn a_frame_that_was_replaced_is_counted_among_those_missed() {
        let frames = Frames::new();

        frames.put(frame(1));
        frames.put(frame(2));
        taken(&frames);
        frames.passed_over(3);
        frames.put(frame(3));

        let expected = Pictures {
            shown: 6,
            beyond_rate: 0,
            missed: 4,
        };
        assert_eq!(frames.pictures(), expected);
        assert_eq!(frames.pictures(), Pictures::default());
    }

    #[test]
    fn a_picture_that_is_of_no_use_is_counted_once_and_as_missed() {
        let frames = Frames::new();
        frames.put(frame(1));
        taken(&frames);
        frames.pictures();

        frames.leave_out("it does not add up");
        frames.put(frame(2));

        let expected = Pictures {
            shown: 2,
            beyond_rate: 0,
            missed: 1,
        };
        assert_eq!(frames.pictures(), expected);
    }

    #[test]
    fn a_picture_that_is_of_no_use_does_not_end_the_stream() {
        let frames = Frames::new();

        for millis in 0..u64::from(2 * MOST_LEFT_OUT) {
            frames.leave_out("it does not add up");
            assert!(matches!(frames.take(NO_WAIT), Ok(Captured::TimedOut)));
            frames.put(frame(millis));
            assert_eq!(taken(&frames), u128::from(millis));
        }
    }

    #[test]
    fn a_screen_whose_pictures_are_never_of_use_fails_with_the_reason() {
        let frames = Frames::new();

        for _ in 1..MOST_LEFT_OUT {
            frames.leave_out("it does not add up");
        }
        assert!(!frames.is_over());
        frames.leave_out("it does not add up");

        let failed = frames.take(NO_WAIT).unwrap_err();
        let CaptureError::Backend(cause) = &failed else {
            panic!("it failed with {failed:?}");
        };
        assert_eq!(cause.to_string(), "it does not add up");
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
    fn the_pointer_is_told_before_the_frame_that_waits_and_neither_is_lost() {
        let at = |x| PointerNews::At(cast_frame::Place { x, y: 0 });
        let told = |frames: &Frames| match frames.take(NO_WAIT).unwrap() {
            Captured::Pointer(news) => news,
            other => panic!("expected the pointer, got {other:?}"),
        };
        let frames = Frames::new();

        frames.put(frame(1));
        frames.say(at(1));
        frames.say(PointerNews::Unseen);
        frames.say(at(2));

        assert_eq!(told(&frames), PointerNews::Unseen);
        assert_eq!(told(&frames), at(2));
        assert_eq!(taken(&frames), 1);
        assert!(matches!(frames.take(NO_WAIT), Ok(Captured::TimedOut)));
    }

    #[test]
    fn a_wait_ends_as_soon_as_the_pointer_moves() {
        let frames = Frames::new();
        let started = Instant::now();

        let captured = thread::scope(|threads| {
            let waiting = threads.spawn(|| frames.take(PATIENCE));
            thread::sleep(Duration::from_millis(50));
            frames.say(PointerNews::Unseen);
            waiting.join().unwrap()
        });

        assert!(
            matches!(captured, Ok(Captured::Pointer(PointerNews::Unseen))),
            "got {captured:?}"
        );
        assert!(started.elapsed() < PATIENCE, "nobody woke the wait");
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
    fn a_failure_keeps_what_caused_it() {
        let frames = Frames::new();
        let cause = CaptureError::Frame(cast_frame::FrameError::EmptySize);

        frames.fail(cause);

        // Not flattened into one sentence: the cause can still be asked for.
        let failure = frames.take(NO_WAIT).unwrap_err();
        let CaptureError::Backend(reason) = failure else {
            panic!("got {failure:?}");
        };
        assert_eq!(reason.to_string(), "the captured frame is invalid");
        let cause = reason.source().expect("the cause was lost");
        assert_eq!(cause.to_string(), "a frame cannot have an empty size");
    }

    #[test]
    fn nothing_follows_the_end_of_a_stream() {
        let frames = Frames::new();
        frames.put(frame(1));
        frames.fail("one buffer too many");
        assert!(frames.is_over());

        // The frame that waited is still handed out, the late one never is.
        assert_eq!(taken(&frames), 1);
        frames.put(frame(2));
        frames.say(PointerNews::Unseen);

        assert!(frames.take(NO_WAIT).is_err());
    }

    #[test]
    fn only_the_first_end_counts() {
        let frames = Frames::new();

        frames.end();
        frames.fail("too late to matter");

        assert!(matches!(frames.take(NO_WAIT), Ok(Captured::Ended)));
    }

    /// A frame whose picture is on the graphics card. Nothing reads the
    /// card in these tests.
    fn on_the_card(millis: u64) -> Frame {
        let device = cast_frame::GpuDevice::new(0x1000, Arc::new(()));
        let picture = cast_frame::GpuPicture::new(
            device,
            cast_frame::GpuLayout::Rgbx,
            0xA000,
            64,
            Box::new(()),
        );
        Frame::from_gpu(Size::new(1, 1), picture, Duration::from_millis(millis)).unwrap()
    }

    #[test]
    fn a_frame_on_the_card_that_waits_is_left_out_for_one_in_memory() {
        let frames = Frames::new();

        frames.put(on_the_card(1));
        frames.drop_any_on_the_card();

        assert!(matches!(frames.take(NO_WAIT), Ok(Captured::TimedOut)));
    }

    #[test]
    fn a_frame_in_memory_that_waits_is_kept_when_frames_go_to_memory() {
        let frames = Frames::new();

        frames.put(frame(1));
        frames.drop_any_on_the_card();

        assert_eq!(taken(&frames), 1);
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
