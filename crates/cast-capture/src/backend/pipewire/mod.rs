//! The screen of a Linux desktop, through its portal and PipeWire.
//!
//! The desktop decides what a program may see. This capturer asks the
//! portal for a screen, which makes the desktop ask its user the first
//! time, and then follows the PipeWire stream in which the desktop shows
//! that screen. The pointer comes beside the picture where the desktop can
//! do that, and is part of the picture elsewhere.
//!
//! A desktop sends a picture when the screen changes, not at a fixed rate:
//! a screen that stands still sends nothing, and capturing it times out. A
//! pointer that moves over it is told, and is no picture.
//!
//! # Threads
//!
//! PipeWire calls back on a thread of this capturer that runs its loop.
//! There each picture is copied out of the memory PipeWire lends and left
//! for the next call to `next_frame`: in memory, or, given an encoder's
//! card, on that card (ADR 0031). Only the newest picture waits. A second
//! thread carries the few messages exchanged with the portal.

mod answer;
mod card;
mod cursor;
#[cfg(test)]
mod desktop;
mod frames;
mod offer;
mod picture;
mod portal;
mod stream;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_frame::GpuDevice;

use self::answer::Answer;
use self::frames::Frames;
pub(super) use self::offer::offered;
use self::portal::Shared;
use self::stream::Following;
use super::Wanted;
use crate::{CaptureError, Captured, Capturer, Pictures, Region};

/// Captures a screen that the user of the desktop agreed to share.
#[derive(Debug)]
pub(super) struct PipewireCapturer {
    frames: Arc<Frames>,
    /// What the timestamps of its frames count from.
    epoch: Instant,
    /// What the user answered when they were asked for the screen.
    answer: Answer,
    // Declared in the order they have to end: first the thread that reads
    // the stream, then the session that feeds it.
    following: Following,
    shared: Shared,
}

impl PipewireCapturer {
    /// Asks the desktop for a screen and starts to capture it: onto
    /// `device` where the desktop lends its screen on that card, in memory
    /// otherwise.
    ///
    /// The desktop asks its user which screen to share, and this call waits
    /// for the answer. Once the screen shows something the answer is
    /// remembered where `wanted` says, so that the same one is shared the next
    /// time without a question.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::Refused`] when the user says no, and another
    /// [`CaptureError`] when the portal or PipeWire cannot be reached.
    pub(super) fn open(wanted: &Wanted, device: Option<&GpuDevice>) -> Result<Self, CaptureError> {
        let frames = Arc::new(Frames::new());
        let mut answer = Answer::to(wanted);
        let (shared, source) = Shared::ask(&mut answer, Arc::clone(&frames))?;
        let epoch = Instant::now();
        let following = Following::start(source, Arc::clone(&frames), epoch, device.cloned())?;
        Ok(Self {
            frames,
            epoch,
            answer,
            following,
            shared,
        })
    }
}

impl Capturer for PipewireCapturer {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        let captured = self.frames.take(timeout)?;
        self.answer.hear(&captured);
        Ok(captured)
    }

    fn region(&self) -> Option<Region> {
        self.shared.region()
    }

    fn pictures(&mut self) -> Option<Pictures> {
        Some(self.frames.pictures())
    }

    fn keep_to_rate(&mut self, most: Option<NonZeroU32>) {
        self.following.keep_to_rate(most);
    }

    fn frame_rate(&self) -> Option<NonZeroU32> {
        self.frames.at_most()
    }

    fn keep_to_memory(&mut self) {
        self.following.keep_to_memory();
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Place, PointerNews, PointerShape, Size};

    use self::stream::Source;
    use super::desktop::{Desktop, Sent};
    use super::*;

    /// Follows a video node of the session's own PipeWire, without the
    /// portal and so without a question to the user.
    ///
    /// A test cannot bring such a node along, so this one runs only when
    /// asked. Something has to offer video first, for instance:
    ///
    /// ```text
    /// gst-launch-1.0 videotestsrc ! video/x-raw,format=BGRx ! pipewiresink
    /// ```
    ///
    /// and the test is told the id that `pw-cli ls Node` shows for it:
    ///
    /// ```text
    /// CAST_PIPEWIRE_NODE=<id> cargo test -p cast-capture --features pipewire -- --ignored
    /// ```
    #[test]
    #[ignore = "needs a video node in PipeWire, named by CAST_PIPEWIRE_NODE"]
    fn frames_arrive_from_a_node_of_pipewire() {
        const PATIENCE: Duration = Duration::from_secs(5);
        let node = std::env::var("CAST_PIPEWIRE_NODE")
            .expect("CAST_PIPEWIRE_NODE is not set")
            .parse()
            .expect("CAST_PIPEWIRE_NODE is not a node id");
        let frames = Arc::new(Frames::new());
        let source = Source {
            remote: None,
            node,
            pointer_beside: false,
        };
        let _following =
            Following::start(source, Arc::clone(&frames), Instant::now(), None).unwrap();

        let mut last = None;
        for _ in 0..3 {
            let frame = match frames.take(PATIENCE).unwrap() {
                Captured::Frame(frame) => frame,
                other => panic!("expected a frame, got {other:?}"),
            };
            assert!(!frame.size().is_empty());
            // Time goes on from one frame to the next.
            assert!(last.is_none_or(|last| frame.pts() > last));
            last = Some(frame.pts());
        }
    }

    /// Follows the screen of a desktop that the test plays, which says of
    /// its pointer what `KWin` does, by its source, and in the same buffers.
    ///
    /// ```text
    /// cargo test -p cast-capture --features pipewire -- --ignored beside_the_pictures
    /// ```
    #[test]
    #[ignore = "needs a session with PipeWire and what joins its nodes"]
    fn a_pointer_comes_beside_the_pictures_and_is_none() {
        const PATIENCE: Duration = Duration::from_secs(5);
        let (desktop, node) = Desktop::start();
        let frames = Arc::new(Frames::new());
        let source = Source {
            remote: None,
            node,
            pointer_beside: true,
        };
        let _following =
            Following::start(source, Arc::clone(&frames), Instant::now(), None).unwrap();
        desktop.is_followed();
        let next = || frames.take(PATIENCE).unwrap();
        let size = Size::new(64, 64);
        let at = |x, y| PointerNews::At(Place::at(x, y, size).unwrap());
        let expect = |expected: PointerNews| {
            let captured = next();
            assert!(
                matches!(&captured, Captured::Pointer(news) if *news == expected),
                "expected {expected:?}, got {captured:?}"
            );
        };

        desktop.sends(Sent {
            picture: Some(7),
            pointer: (5, 6),
            looks: Some(24),
        });
        let looks = PointerShape::new(Size::new(24, 24), (0, 0), vec![0xFF; 24 * 24 * 4]);
        expect(PointerNews::Looks(looks.unwrap()));
        expect(at(5.0, 6.0));
        let frame = next();
        assert!(matches!(frame, Captured::Frame(_)), "got {frame:?}");

        for x in 10..20_u8 {
            desktop.sends(Sent {
                picture: None,
                pointer: (x.into(), 6),
                looks: None,
            });
            expect(at(x.into(), 6.0));
        }
        // No picture came with any of those.
        let nothing = frames.take(Duration::from_millis(100)).unwrap();
        assert!(matches!(nothing, Captured::TimedOut), "got {nothing:?}");
    }

    /// Follows the same desktop, whose screen refreshes 165 times a second, for
    /// somebody who sees 60, 144 and then more than there are.
    ///
    /// ```text
    /// cargo test -p cast-capture --features pipewire -- --ignored as_many_pictures
    /// ```
    #[test]
    #[ignore = "needs a session with PipeWire and what joins its nodes"]
    fn a_desktop_is_asked_for_as_many_pictures_as_are_seen_while_it_is_followed() {
        const PATIENCE: Duration = Duration::from_secs(5);
        let (desktop, node) = Desktop::start();
        let frames = Arc::new(Frames::new());
        let source = Source {
            remote: None,
            node,
            pointer_beside: true,
        };
        let following =
            Following::start(source, Arc::clone(&frames), Instant::now(), None).unwrap();
        desktop.is_followed();
        let settles_on = |rate: u32| {
            let since = Instant::now();
            while frames.at_most() != NonZeroU32::new(rate) {
                assert!(since.elapsed() < PATIENCE, "{:?}", frames.at_most());
                std::thread::sleep(Duration::from_micros(100));
            }
        };
        settles_on(60);

        for (asked, settled) in [(Some(144), 144), (Some(240), 165), (None, 60)] {
            following.keep_to_rate(asked.and_then(NonZeroU32::new));
            settles_on(settled);
        }
    }

    /// Follows a node of the session's own PipeWire that lends its
    /// pictures as DMA-BUFs, as a desktop on an NVIDIA card does, and copies
    /// them onto a card as the host does for its encoder; then takes them
    /// in memory once asked to.
    ///
    /// Something has to offer such a node, and its id is given as for
    /// `frames_arrive_from_a_node_of_pipewire`; it needs an NVIDIA card:
    ///
    /// ```text
    /// CAST_PIPEWIRE_NODE=<id> cargo test -p cast-capture --features pipewire -- --ignored on_the_card_from
    /// ```
    #[test]
    #[ignore = "needs a node in PipeWire that lends DMA-BUFs, named by CAST_PIPEWIRE_NODE, and an NVIDIA card"]
    fn frames_arrive_on_the_card_from_a_node_of_pipewire_and_in_memory_once_asked() {
        use cast_frame::FrameBuffer;

        const PATIENCE: Duration = Duration::from_secs(5);
        let node = std::env::var("CAST_PIPEWIRE_NODE")
            .expect("CAST_PIPEWIRE_NODE is not set")
            .parse()
            .expect("CAST_PIPEWIRE_NODE is not a node id");
        let (device, _driver) = card::tests::encoders_card();
        let frames = Arc::new(Frames::new());
        let source = Source {
            remote: None,
            node,
            pointer_beside: false,
        };
        let following =
            Following::start(source, Arc::clone(&frames), Instant::now(), Some(device)).unwrap();
        let next = || match frames.take(PATIENCE).unwrap() {
            Captured::Frame(frame) => frame,
            other => panic!("expected a frame, got {other:?}"),
        };

        for _ in 0..3 {
            let frame = next();
            assert!(
                matches!(frame.buffer(), FrameBuffer::Gpu(_)),
                "a picture lent on the card came in memory"
            );
        }
        following.keep_to_memory();

        // Pictures already on their way may come on the card; once one
        // comes in memory, every one after it does.
        let mut in_memory = 0;
        for _ in 0..30 {
            let frame = next();
            let on_the_card = matches!(frame.buffer(), FrameBuffer::Gpu(_));
            assert!(
                !(on_the_card && in_memory > 0),
                "a picture came on the card after one in memory"
            );
            in_memory += usize::from(!on_the_card);
            if in_memory == 3 {
                break;
            }
        }
        assert_eq!(in_memory, 3, "the pictures did not come in memory");
    }
}
