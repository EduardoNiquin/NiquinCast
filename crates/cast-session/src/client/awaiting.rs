//! Frames that were presented and are not yet known to have reached the
//! screen.
//!
//! A renderer whose system says when a frame reached the screen says it a
//! refresh or two after the frame was presented. Until then the way of the
//! frame is not over, and it waits here to be measured.

use std::collections::VecDeque;
use std::time::Instant;

use cast_render::{OnScreen, Shown};

use super::journey::{Journey, Stages};

/// How many frames wait at most to be told of. A system says within a few
/// refreshes when a frame was shown, or never: a hidden window shows none.
const AWAITED_AT_MOST: usize = 8;

/// Frames on their way to the screen, oldest first.
#[derive(Debug, Default)]
pub(crate) struct Awaiting {
    frames: VecDeque<Presented>,
}

/// A frame that the renderer has taken.
#[derive(Debug)]
struct Presented {
    /// How many frames had been presented with it.
    count: u64,
    /// When the renderer had taken it.
    at: Instant,
    journey: Option<Journey>,
}

impl Awaiting {
    /// Takes note of the `count`-th frame presented, which the renderer had
    /// taken at `at`. A frame that waited longest makes room for it, and is
    /// `measured` without its stages: its time to the screen is not known.
    pub(crate) fn presented(
        &mut self,
        count: u64,
        at: Instant,
        journey: Option<Journey>,
        mut measured: impl FnMut(Option<Stages>),
    ) {
        if self.frames.len() == AWAITED_AT_MOST {
            self.frames.pop_front();
            measured(None);
        }
        self.frames.push_back(Presented { count, at, journey });
    }

    /// Ends the way of every frame that `on_screen` tells of, and hands
    /// their stages to `measured`.
    ///
    /// Where the system does not say, a frame's way ends once the renderer
    /// has taken it. Where it says, a frame it does not date is shown all
    /// the same, without stages: they would leave out a time that is not
    /// known.
    pub(crate) fn learn(&mut self, on_screen: OnScreen, mut measured: impl FnMut(Option<Stages>)) {
        match on_screen {
            OnScreen::Untold => {
                for frame in self.frames.drain(..) {
                    measured(
                        frame
                            .journey
                            .and_then(|journey| journey.shown_at(frame.at, None)),
                    );
                }
            }
            OnScreen::Told(None) => {}
            OnScreen::Told(Some(Shown { frame: shown, at })) => {
                while let Some(frame) = self.frames.pop_front() {
                    if frame.count > shown {
                        self.frames.push_front(frame);
                        break;
                    }
                    let screen = (frame.count == shown).then_some(at);
                    let stages = screen.and_then(|screen| {
                        frame
                            .journey
                            .and_then(|journey| journey.shown_at(frame.at, Some(screen)))
                    });
                    measured(stages);
                }
            }
        }
    }

    /// Ends the way of every frame that waits, without stages: the stream
    /// is over and the system is no longer asked.
    pub(crate) fn finish(&mut self, mut measured: impl FnMut(Option<Stages>)) {
        for _ in self.frames.drain(..) {
            measured(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::client::journey::{Arrival, Way};

    const MS: Duration = Duration::from_millis(1);

    /// The way of a frame that arrived at `start`, after 2 ms in its host,
    /// 10 ms on the path and 3 ms in a queue, and was decoded 4 ms later.
    fn journey(start: Instant) -> Journey {
        Journey {
            arrival: Arrival {
                host: 2 * MS,
                way: Some(Way {
                    path: 10 * MS,
                    queue: 3 * MS,
                }),
                received: start,
            },
            decoded: start + 4 * MS,
        }
    }

    /// What `awaiting` hands over when it learns `on_screen`.
    fn learned(awaiting: &mut Awaiting, on_screen: OnScreen) -> Vec<Option<Stages>> {
        let mut measured = Vec::new();
        awaiting.learn(on_screen, |stages| measured.push(stages));
        measured
    }

    fn present(awaiting: &mut Awaiting, count: u64, at: Instant, journey: Option<Journey>) {
        awaiting.presented(count, at, journey, |_| panic!("no frame makes room"));
    }

    #[test]
    fn a_frame_the_system_says_nothing_of_ends_its_way_when_it_was_taken() {
        let start = Instant::now();
        let mut awaiting = Awaiting::default();
        present(&mut awaiting, 1, start + 5 * MS, Some(journey(start)));

        let measured = learned(&mut awaiting, OnScreen::Untold);

        let stages = measured[0].unwrap();
        assert_eq!(measured.len(), 1);
        assert_eq!(stages.present, MS);
        assert_eq!(stages.screen, None);
        assert_eq!(stages.total(), 20 * MS);
    }

    #[test]
    fn a_frame_waits_until_the_system_says_it_reached_the_screen() {
        let start = Instant::now();
        let mut awaiting = Awaiting::default();
        present(&mut awaiting, 1, start + 5 * MS, Some(journey(start)));
        assert_eq!(learned(&mut awaiting, OnScreen::Told(None)), []);

        let shown = Shown {
            frame: 1,
            at: start + 12 * MS,
        };
        let measured = learned(&mut awaiting, OnScreen::Told(Some(shown)));

        let stages = measured[0].unwrap();
        assert_eq!(measured.len(), 1);
        assert_eq!(stages.screen, Some(7 * MS));
        assert_eq!(stages.total(), 27 * MS);
        // And it is not measured twice.
        assert_eq!(learned(&mut awaiting, OnScreen::Told(Some(shown))), []);
    }

    #[test]
    fn frames_the_system_did_not_date_are_shown_without_stages() {
        let start = Instant::now();
        let mut awaiting = Awaiting::default();
        for count in 1..=3 {
            present(&mut awaiting, count, start + 5 * MS, Some(journey(start)));
        }

        let shown = Shown {
            frame: 2,
            at: start + 20 * MS,
        };
        let measured = learned(&mut awaiting, OnScreen::Told(Some(shown)));

        assert_eq!(measured.len(), 2);
        assert_eq!(measured[0], None);
        assert_eq!(measured[1].unwrap().screen, Some(15 * MS));
        // The third still waits.
        assert_eq!(learned(&mut awaiting, OnScreen::Untold).len(), 1);
    }

    #[test]
    fn a_frame_that_waits_too_long_makes_room_without_stages() {
        let start = Instant::now();
        let mut awaiting = Awaiting::default();
        let mut measured = Vec::new();
        let frames = u64::try_from(AWAITED_AT_MOST).unwrap() + 2;

        for count in 1..=frames {
            awaiting.presented(count, start, Some(journey(start)), |stages| {
                measured.push(stages);
            });
        }

        assert_eq!(measured, [None, None]);
        assert_eq!(awaiting.frames.len(), AWAITED_AT_MOST);
    }

    #[test]
    fn frames_that_wait_when_the_stream_ends_are_shown_without_stages() {
        let start = Instant::now();
        let mut awaiting = Awaiting::default();
        present(&mut awaiting, 1, start, Some(journey(start)));
        present(&mut awaiting, 2, start, Some(journey(start)));

        let mut measured = Vec::new();
        awaiting.finish(|stages| measured.push(stages));

        assert_eq!(measured, [None, None]);
        assert!(awaiting.frames.is_empty());
    }
}
