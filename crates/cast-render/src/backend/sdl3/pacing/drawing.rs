//! How long it takes to draw a frame and hand it to the system.

use std::collections::VecDeque;
use std::time::Duration;

/// How many of the last frames drawn say how long drawing takes: a quarter of
/// a second of a stream of 60 frames a second.
const DRAWINGS_KEPT: usize = 16;

/// How long drawing a frame took of late.
#[derive(Debug, Default)]
pub(super) struct Drawing {
    took: VecDeque<Duration>,
}

impl Drawing {
    /// Takes note that drawing a frame and handing it to the system took
    /// `took`.
    pub(super) fn drew(&mut self, took: Duration) {
        if self.took.len() == DRAWINGS_KEPT {
            self.took.pop_front();
        }
        self.took.push_back(took);
    }

    /// How long to allow for drawing the next frame, where one that takes
    /// longer is shown `every` later: at most as long as that.
    ///
    /// Of the times it took of late, the one by which frames would have
    /// reached the screen soonest on average: to allow for a rare slow one
    /// would hold up all the others.
    pub(super) fn allowance(&self, every: Duration) -> Duration {
        let mut took: Vec<Duration> = self.took.iter().copied().collect();
        took.sort_unstable();
        let frames = u32::try_from(took.len()).unwrap_or(u32::MAX);
        let costs = took.into_iter().zip((0..frames).rev());
        costs
            .min_by_key(|&(allowed, late)| allowed + every * late / frames)
            .map_or(Duration::ZERO, |(allowed, _)| allowed.min(every))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const REFRESH: Duration = Duration::from_micros(16_667);

    fn drew(times: impl IntoIterator<Item = u32>) -> Drawing {
        let mut drawing = Drawing::default();
        for time in times {
            drawing.drew(time * MS);
        }
        drawing
    }

    #[test]
    fn nothing_is_allowed_for_what_was_not_measured() {
        assert_eq!(Drawing::default().allowance(REFRESH), Duration::ZERO);
    }

    #[test]
    fn a_rare_slow_frame_does_not_hold_up_the_others() {
        let drawing = drew((0..DRAWINGS_KEPT).map(|frame| if frame == 9 { 9 } else { 2 }));

        assert_eq!(drawing.allowance(REFRESH), 2 * MS);
    }

    #[test]
    fn frames_that_are_often_slow_are_allowed_for() {
        let drawing = drew((0..16).map(|frame| if frame % 4 == 0 { 5 } else { 2 }));

        // One in four would be shown a refresh later.
        assert_eq!(drawing.allowance(REFRESH), 5 * MS);
    }

    #[test]
    fn only_the_last_drawings_count() {
        let slow = std::iter::repeat_n(8, DRAWINGS_KEPT);
        let drawing = drew(slow.chain(std::iter::repeat_n(1, DRAWINGS_KEPT)));

        assert_eq!(drawing.allowance(REFRESH), MS);
    }
}
