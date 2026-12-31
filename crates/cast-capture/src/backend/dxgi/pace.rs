//! No more frames a second than a screen is asked for.
//!
//! A display may refresh more often than the encoder is told to expect
//! frames, and Windows hands out a picture for every refresh that changes
//! something. Asked later, it hands out the newest picture alone, so it is
//! enough to ask no sooner than the next frame is due.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

/// When the next frame may be taken.
#[derive(Debug)]
pub(super) struct Pace {
    interval: Duration,
    /// What the next frame is due an interval after: when the last one was
    /// shown, or was due if that was later.
    counted_from: Option<Instant>,
}

impl Pace {
    /// At most `rate` frames a second, and a twentieth more.
    ///
    /// Without the twentieth, a display that refreshes a hair more often
    /// than `rate` would have each of its frames wait a little longer than
    /// the one before, up to a whole refresh, over and over.
    pub(super) fn of(rate: NonZeroU32) -> Self {
        Self {
            interval: Duration::from_secs(20) / rate.get().saturating_mul(21),
            counted_from: None,
        }
    }

    /// At most `rate` frames a second from now on, counted from the last one.
    pub(super) fn keep_to(&mut self, rate: NonZeroU32) {
        let Self { interval, .. } = Self::of(rate);
        self.interval = interval;
    }

    /// Takes note of a frame taken that the screen showed at `shown`.
    ///
    /// What counts is when the screen showed it, not when it was ready:
    /// copying it takes time that the next one does not have to wait for.
    pub(super) fn taken(&mut self, shown: Instant) {
        self.counted_from = Some(self.due().map_or(shown, |due| due.max(shown)));
    }

    /// From when on the next frame may be taken, once one was.
    pub(super) fn due(&self) -> Option<Instant> {
        self.counted_from.map(|from| from + self.interval)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASKED: NonZeroU32 = NonZeroU32::new(60).unwrap();

    /// What a source that asks for `asked_for` frames a second as soon as they
    /// are due gets of a display that changes at each of its `refreshes` a
    /// second, for ten seconds: how many frames, and how long the one that
    /// waited longest had been on the screen.
    fn taken_of(refreshes: f64, asked_for: NonZeroU32) -> (u32, Duration) {
        let start = Instant::now();
        let end = start + Duration::from_secs(10);
        let shown = |refresh: u32| start + Duration::from_secs_f64(f64::from(refresh) / refreshes);
        let mut pace = Pace::of(asked_for);
        let (mut frames, mut longest) = (0, Duration::ZERO);
        let mut refresh = 0;
        while shown(refresh) < end {
            // Asked when it is due, or when the next one is shown if none
            // waits by then, the system gives the newest there is.
            let asked = pace
                .due()
                .map_or(shown(refresh), |due| due.max(shown(refresh)));
            while shown(refresh + 1) <= asked {
                refresh += 1;
            }
            pace.taken(shown(refresh));
            frames += 1;
            longest = longest.max(asked - shown(refresh));
            refresh += 1;
        }
        (frames, longest)
    }

    #[test]
    fn a_display_about_as_fast_as_asked_has_every_frame_taken_at_once() {
        for refreshes in [30.0, 59.94, 60.0, 60.01, 62.0] {
            let (frames, longest) = taken_of(refreshes, ASKED);

            assert!(
                f64::from(frames) >= refreshes * 10.0 - 1.0,
                "{frames} frames of {refreshes} a second"
            );
            assert!(
                longest < Duration::from_micros(1),
                "a frame of {refreshes} a second waited {longest:?}"
            );
        }
    }

    #[test]
    fn a_faster_display_gives_about_as_many_frames_as_asked_each_the_newest() {
        for refreshes in [75.0, 90.0, 120.0, 144.0, 240.0] {
            let (frames, longest) = taken_of(refreshes, ASKED);

            assert!(
                (595..=632).contains(&frames),
                "{frames} frames in ten seconds of {refreshes} a second"
            );
            // Never one that another has replaced.
            assert!(longest < Duration::from_secs_f64(1.0 / refreshes));
        }
    }

    #[test]
    fn a_display_a_little_faster_than_asked_does_not_lose_every_other_picture() {
        for (refreshes, asked_for) in [(165.0, 144), (144.0, 120), (240.0, 165)] {
            let asked_for = NonZeroU32::new(asked_for).unwrap();
            let (frames, longest) = taken_of(refreshes, asked_for);

            let asked = asked_for.get();
            assert!(
                (asked * 10 - 5..=asked * 21 / 2 + 2).contains(&frames),
                "{frames} frames in ten seconds, asked for {asked_for}"
            );
            assert!(longest < Duration::from_secs_f64(1.0 / refreshes));
        }
    }

    #[test]
    fn a_new_rate_counts_from_the_last_frame() {
        let start = Instant::now();
        let mut pace = Pace::of(ASKED);
        pace.keep_to(NonZeroU32::MIN);
        assert_eq!(pace.due(), None);

        pace.taken(start);
        assert!(pace.due().unwrap() > start + Duration::from_millis(900));
        pace.keep_to(ASKED);

        assert!(pace.due().unwrap() < start + Duration::from_millis(17));
    }

    #[test]
    fn a_screen_that_stood_still_is_owed_no_burst() {
        let start = Instant::now();
        let mut pace = Pace::of(ASKED);

        pace.taken(start);
        let later = start + Duration::from_secs(5);
        pace.taken(later);

        assert!(pace.due().unwrap() > later + Duration::from_millis(15));
    }
}
