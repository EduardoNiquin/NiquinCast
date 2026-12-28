//! When to hand a frame to a window that waits for the display: as late
//! as it can be and still reach the screen at the next refresh, so that
//! it is the newest frame there is by then.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many of the last frames drawn say how long drawing takes.
const DRAWINGS_KEPT: usize = 8;

/// What a frame is handed over before the refresh beyond the longest
/// drawing of late: what the card still has to do once the processor is
/// done, and what the processor may be late by. Set without measuring it
/// on a card.
const SLACK: Duration = Duration::from_millis(2);

/// The fewest and the most times a second a display is taken to refresh.
/// A length of a refresh outside of them was measured wrong.
const REFRESHES_A_SECOND: (u32, u32) = (20, 1_000);

/// When a display refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Refreshes {
    /// When one refresh came.
    one: Instant,
    /// How long a refresh lasts.
    every: Duration,
}

/// How long drawing a frame took of late.
#[derive(Debug, Default)]
pub(super) struct Drawing {
    took: VecDeque<Duration>,
    /// Whether the window was painted again since the last frame.
    is_behind_another: bool,
}

impl Refreshes {
    /// Refreshes that last `every`, one of which came at `one`. None if no
    /// display refreshes that often or that seldom.
    pub(super) fn new(one: Instant, every: Duration) -> Option<Self> {
        let (fewest, most) = REFRESHES_A_SECOND;
        let plausible = Duration::from_secs(1) / most..=Duration::from_secs(1) / fewest;
        plausible.contains(&every).then_some(Self { one, every })
    }

    /// The first refresh at `after` or later.
    fn first_after(&self, after: Instant) -> Option<Instant> {
        let every = self.every.as_nanos();
        if let Some(since) = after.checked_duration_since(self.one) {
            let refreshes = since.as_nanos().div_ceil(every);
            self.one.checked_add(nanos(refreshes * every)?)
        } else {
            let before = self.one.duration_since(after).as_nanos();
            self.one.checked_sub(nanos(before / every * every)?)
        }
    }
}

impl Drawing {
    /// Takes note that drawing a frame and handing it to the system took
    /// `took`.
    ///
    /// Not of a frame that came after the window was painted again: it may
    /// have waited for the display to take that picture, and the frames
    /// after it would be handed over early for it.
    pub(super) fn drew(&mut self, took: Duration) {
        if std::mem::take(&mut self.is_behind_another) {
            return;
        }
        if self.took.len() == DRAWINGS_KEPT {
            self.took.pop_front();
        }
        self.took.push_back(took);
    }

    /// Takes note that the window was painted again, with no new frame.
    pub(super) fn painted_again(&mut self) {
        self.is_behind_another = true;
    }

    /// The latest moment, from `now` on, at which a frame can be handed
    /// over and still be shown at the next refresh it can make.
    ///
    /// Drawing is given the longest it took of late and some slack, and at
    /// most a refresh: a frame handed over earlier would wait in the
    /// system for the one before it.
    pub(super) fn handover(&self, now: Instant, refreshes: Refreshes) -> Option<Instant> {
        let longest = self.took.iter().max().copied().unwrap_or_default();
        let ahead = (longest + SLACK).min(refreshes.every);
        refreshes
            .first_after(now.checked_add(ahead)?)?
            .checked_sub(ahead)
    }
}

fn nanos(nanos: u128) -> Option<Duration> {
    u64::try_from(nanos).ok().map(Duration::from_nanos)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn at_60_hz(one: Instant) -> Refreshes {
        Refreshes::new(one, Duration::from_micros(16_667)).unwrap()
    }

    #[test]
    fn the_next_refresh_is_counted_from_one_that_came() {
        let start = Instant::now() + Duration::from_secs(1);
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();

        assert_eq!(refreshes.first_after(start), Some(start));
        assert_eq!(refreshes.first_after(start + MS), Some(start + 10 * MS));
        assert_eq!(
            refreshes.first_after(start + 25 * MS),
            Some(start + 30 * MS)
        );
        let before = |time: Duration| start.checked_sub(time).unwrap();
        assert_eq!(
            refreshes.first_after(before(25 * MS)),
            Some(before(20 * MS))
        );
        assert_eq!(
            refreshes.first_after(before(20 * MS)),
            Some(before(20 * MS))
        );
    }

    #[test]
    fn a_refresh_no_display_has_is_refused() {
        let now = Instant::now();

        assert_eq!(Refreshes::new(now, Duration::ZERO), None);
        assert_eq!(Refreshes::new(now, 100 * MS), None);
        assert!(Refreshes::new(now, 6_944 * Duration::from_micros(1)).is_some());
    }

    #[test]
    fn a_frame_is_handed_over_as_long_before_the_refresh_as_drawing_takes_and_some() {
        let start = Instant::now();
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();
        let mut drawing = Drawing::default();
        drawing.drew(MS);
        drawing.drew(3 * MS);
        drawing.drew(2 * MS);

        // Drawing took 3 ms at most: handed over 5 ms before a refresh.
        assert_eq!(drawing.handover(start, refreshes), Some(start + 5 * MS));
        assert_eq!(
            drawing.handover(start + 5 * MS, refreshes),
            Some(start + 5 * MS)
        );
        // Too late for that refresh: the next one.
        assert_eq!(
            drawing.handover(start + 6 * MS, refreshes),
            Some(start + 15 * MS)
        );
    }

    #[test]
    fn only_the_last_drawings_count() {
        let start = Instant::now();
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();
        let mut drawing = Drawing::default();
        drawing.drew(6 * MS);
        for _ in 0..DRAWINGS_KEPT {
            drawing.drew(MS);
        }

        assert_eq!(drawing.handover(start, refreshes), Some(start + 7 * MS));
    }

    #[test]
    fn a_frame_that_waited_behind_a_window_painted_again_does_not_count() {
        let start = Instant::now();
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();
        let mut drawing = Drawing::default();
        drawing.drew(MS);
        drawing.painted_again();
        drawing.drew(8 * MS);
        assert_eq!(drawing.handover(start, refreshes), Some(start + 7 * MS));

        // The frame after it does.
        drawing.drew(2 * MS);
        assert_eq!(drawing.handover(start, refreshes), Some(start + 6 * MS));
    }

    #[test]
    fn a_frame_is_handed_over_at_most_a_refresh_ahead() {
        let start = Instant::now();
        let refreshes = at_60_hz(start);
        let mut drawing = Drawing::default();
        // A drawing that waited for the display, as before frames were
        // handed over at their time.
        drawing.drew(40 * MS);

        let handover = drawing.handover(start + MS, refreshes).unwrap();

        // Right after the refresh before the one it is shown at.
        assert_eq!(handover, start + refreshes.every);
    }

    #[test]
    fn a_frame_drawn_before_anything_was_measured_is_given_the_slack() {
        let start = Instant::now();
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();

        let handover = Drawing::default().handover(start + MS, refreshes);

        assert_eq!(handover, Some(start + 8 * MS));
    }
}
