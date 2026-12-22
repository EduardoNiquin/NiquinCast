//! What a host sends once the screen stops changing.
//!
//! A screen that stands still gives no frames, so the last frame a client
//! got is what it goes on showing. That frame had to keep to the bitrate
//! and may be coarse, and a decoder that is a frame late shows it only when
//! another frame comes. So the host sends the same picture again: while
//! its encoder can make it finer, and once more after that, for a decoder
//! that is a frame late to show the finest. Then it sends nothing until the
//! screen changes.

use std::time::{Duration, Instant};

use cast_frame::Frame;

/// How long a picture stands before the host sends it again, the first
/// time and every time after that.
///
/// Longer than a frame of a video that plays at 24 frames a second or
/// more, so that a picture that keeps changing is never sent twice. Sent
/// at this pace, a picture takes a third of what the encoder may spend at
/// 60 frames a second, which leaves the connection room for the next
/// change.
pub(crate) const STILL_AFTER: Duration = Duration::from_millis(50);

/// The most times a picture is sent again after it last changed, unless a
/// client asks for a keyframe: a second and a half at [`STILL_AFTER`].
///
/// An encoder that never stops refining costs no more than this. One at
/// 2 Mbit/s took 20 to refine a 1080p desktop after a window changed.
pub(crate) const MOST_REPEATS: u32 = 30;

/// The picture a host sent last, and whether it is due again.
#[derive(Debug)]
pub(crate) struct StillPicture {
    /// The picture, unless the host has nothing to send again: no frame
    /// was sent yet, the screen has changed since, or the picture is on its
    /// way again.
    picture: Option<Frame>,
    /// When it was sent last.
    sent_at: Instant,
    /// How many times it was sent again since it last changed.
    repeats: u32,
    /// Whether the encoder could make the last frame of it finer.
    refinable: bool,
    /// Whether it has been sent as often as it is worth.
    finished: bool,
}

/// How a frame that was sent came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sent {
    /// It was the picture sent again, and not a change of the screen.
    pub(crate) again: bool,
    /// It answered what the client asked for: a keyframe, or a frame made
    /// from older ones than the frame before it. It is refined anew, and
    /// sent again for a decoder that is a frame late.
    pub(crate) answered: bool,
    /// The encoder could make it finer: what [`cast_codec::Encoder::can_refine`]
    /// said after it.
    pub(crate) refinable: bool,
}

impl StillPicture {
    /// Nothing sent yet, and nothing to send again.
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            picture: None,
            sent_at: now,
            repeats: 0,
            refinable: false,
            finished: true,
        }
    }

    /// Takes note that `frame` was sent at `now`, as `how` says, and keeps
    /// it to send again.
    pub(crate) fn sent(&mut self, frame: Frame, now: Instant, how: Sent) {
        if how.again && !how.answered {
            self.repeats = self.repeats.saturating_add(1);
            // A frame that is as fine as the one before it, which was as
            // fine as it gets, refines nothing. It went for a decoder that
            // is a frame late, which now shows the finest.
            let refined = !self.refinable && !how.refinable;
            self.finished = refined || self.repeats >= MOST_REPEATS;
        } else {
            self.repeats = 0;
            self.finished = false;
        }
        self.refinable = how.refinable;
        self.picture = Some(frame);
        self.sent_at = now;
    }

    /// Takes note that the screen has changed: the picture is no longer
    /// worth sending again.
    pub(crate) fn changed(&mut self) {
        self.picture = None;
        self.finished = true;
    }

    /// The picture, if it is due again at `now`: it has stood for
    /// [`STILL_AFTER`] and is worth sending, or a keyframe is due, which
    /// it can be made into. Until it is sent again, nothing else is due.
    pub(crate) fn take_if_due(&mut self, now: Instant, keyframe_due: bool) -> Option<Frame> {
        let stood = now.saturating_duration_since(self.sent_at) >= STILL_AFTER;
        if keyframe_due || (stood && !self.finished) {
            self.picture.take()
        } else {
            None
        }
    }

    /// How long from `now` until the picture is due again by the time it
    /// has stood, if it ever is.
    pub(crate) fn due_in(&self, now: Instant) -> Option<Duration> {
        if self.finished || self.picture.is_none() {
            return None;
        }
        Some((self.sent_at + STILL_AFTER).saturating_duration_since(now))
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{PixelFormat, Size};

    use super::*;

    fn picture() -> Frame {
        Frame::from_packed(
            Size::new(1, 1),
            PixelFormat::Bgrx8,
            vec![7; 4],
            Duration::ZERO,
        )
        .unwrap()
    }

    const CHANGE: Sent = Sent {
        again: false,
        answered: false,
        refinable: false,
    };
    const AGAIN: Sent = Sent {
        again: true,
        ..CHANGE
    };

    /// A picture sent at `start`, as a change of the screen that `refinable`
    /// says the encoder could make finer.
    fn sent_at(start: Instant, refinable: bool) -> StillPicture {
        let mut still = StillPicture::new(start);
        still.sent(
            picture(),
            start,
            Sent {
                refinable,
                ..CHANGE
            },
        );
        still
    }

    /// Sends the picture again every time it is due from `start` on, the
    /// encoder saying after each frame what `refinable` says of how many
    /// were sent again, and counts them. Gives up long after the most.
    fn repeats(still: &mut StillPicture, start: Instant, refinable: impl Fn(u32) -> bool) -> u32 {
        let mut now = start;
        let mut count = 0;
        for _ in 0..10 * MOST_REPEATS {
            now += STILL_AFTER;
            if let Some(frame) = still.take_if_due(now, false) {
                count += 1;
                still.sent(
                    frame,
                    now,
                    Sent {
                        refinable: refinable(count),
                        ..AGAIN
                    },
                );
            }
        }
        count
    }

    #[test]
    fn a_picture_is_due_again_once_it_has_stood_long_enough() {
        let start = Instant::now();
        let almost = STILL_AFTER.saturating_sub(Duration::from_millis(1));
        let mut still = sent_at(start, false);

        assert_eq!(still.due_in(start), Some(STILL_AFTER));
        assert!(still.take_if_due(start + almost, false).is_none());
        let again = still.take_if_due(start + STILL_AFTER, false);

        assert!(again.is_some_and(|frame| frame.size() == Size::new(1, 1)));
    }

    #[test]
    fn a_picture_that_is_as_fine_as_it_gets_is_sent_again_once() {
        let start = Instant::now();
        let mut still = sent_at(start, false);

        assert_eq!(repeats(&mut still, start, |_| false), 1);
        assert_eq!(still.due_in(start), None);
    }

    #[test]
    fn a_picture_is_sent_again_while_it_gets_finer_and_once_after() {
        let start = Instant::now();
        let mut still = sent_at(start, true);

        // Finer after the first and second time, as fine as it gets after
        // the third: the fourth is for a decoder that is a frame late.
        let sent = repeats(&mut still, start, |count| count < 3);

        assert_eq!(sent, 4);
    }

    #[test]
    fn a_picture_that_comes_out_coarser_when_sent_again_is_sent_until_it_is_fine_again() {
        let start = Instant::now();
        let mut still = sent_at(start, false);

        // Coarser the first time, as an encoder that made a keyframe of its
        // own would make it, and as fine as it gets after that.
        let sent = repeats(&mut still, start, |count| count == 1);

        assert_eq!(sent, 3);
    }

    #[test]
    fn a_picture_that_never_stops_getting_finer_is_sent_again_a_bounded_number_of_times() {
        let start = Instant::now();
        let mut still = sent_at(start, true);

        assert_eq!(repeats(&mut still, start, |_| true), MOST_REPEATS);
    }

    #[test]
    fn a_change_of_the_screen_ends_what_was_due_of_the_picture_before() {
        let start = Instant::now();
        let mut still = sent_at(start, true);

        still.changed();

        assert!(still.take_if_due(start + STILL_AFTER, false).is_none());
        assert!(still.take_if_due(start + STILL_AFTER, true).is_none());
        assert_eq!(still.due_in(start), None);
    }

    #[test]
    fn a_change_sent_after_the_last_was_finished_is_sent_again_in_turn() {
        let start = Instant::now();
        let mut still = sent_at(start, true);
        repeats(&mut still, start, |_| true);

        let later = start + 100 * STILL_AFTER;
        let coarse = Sent {
            refinable: true,
            ..CHANGE
        };
        still.sent(picture(), later, coarse);

        assert_eq!(repeats(&mut still, later, |count| count < 2), 3);
    }

    #[test]
    fn a_keyframe_that_is_due_takes_the_picture_at_once_even_when_finished() {
        let start = Instant::now();
        let mut still = sent_at(start, false);
        repeats(&mut still, start, |_| false);
        let later = start + 100 * STILL_AFTER;

        assert!(still.take_if_due(later, false).is_none());
        assert!(still.take_if_due(later, true).is_some());
    }

    #[test]
    fn a_picture_sent_again_as_a_keyframe_is_refined_anew() {
        let start = Instant::now();
        let mut still = sent_at(start, true);
        repeats(&mut still, start, |_| true);
        let later = start + 100 * STILL_AFTER;
        let frame = still.take_if_due(later, true).unwrap();

        let keyframe = Sent {
            answered: true,
            refinable: true,
            ..AGAIN
        };
        still.sent(frame, later, keyframe);

        assert_eq!(repeats(&mut still, later, |_| true), MOST_REPEATS);
    }
}
