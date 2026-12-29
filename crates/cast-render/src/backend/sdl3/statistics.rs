//! What the statistics of a swap chain say of the frames it showed.
//!
//! A system that keeps some numbers the frames presented to it, and tells,
//! whenever it is asked, the number of the last one it showed, the refresh of
//! the display that showed it, and when a refresh came: all by counts of its
//! own.

use std::time::{Duration, Instant};

use super::pacing::Refreshes;
use super::screen::Screen;

/// What a system says, at one moment, of the last frame it showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Statistics {
    /// The number the system gave the last frame it showed, when it was
    /// presented.
    pub(super) frame: u32,
    /// The refresh that began to show it, in the count of `refresh`.
    pub(super) shown_at: u32,
    /// The refresh that the system last knew the time of, counted from a
    /// moment of its own.
    pub(super) refresh: u32,
    /// When that refresh came.
    pub(super) refreshed: Instant,
}

/// Turns the counts of a system into moments.
#[derive(Debug, Default)]
pub(super) struct Counts {
    /// What the system said last.
    last: Option<Statistics>,
    /// How long a refresh lasts, once the system has said when two of
    /// them came.
    refresh: Option<Duration>,
}

impl Counts {
    /// Tells `screen` what the system says now.
    pub(super) fn tell(&mut self, statistics: Statistics, screen: &mut Screen) {
        self.learn_the_refresh(statistics);
        screen.shown(
            statistics.frame,
            self.time_of(statistics.shown_at, statistics),
        );
        let refreshes = self
            .refresh
            .and_then(|every| Refreshes::new(statistics.refreshed, every));
        screen.refreshing(refreshes);
    }

    /// Learns how long a refresh lasts from two refreshes the system said
    /// the time of.
    fn learn_the_refresh(&mut self, statistics: Statistics) {
        if let Some(last) = self.last.replace(statistics) {
            let refreshes = statistics.refresh.checked_sub(last.refresh);
            let elapsed = statistics.refreshed.checked_duration_since(last.refreshed);
            self.refresh = match (refreshes, elapsed) {
                (Some(0), Some(_)) => self.refresh,
                (Some(refreshes), Some(elapsed)) => Some(elapsed / refreshes),
                // The count or the clock went back: the system counts
                // anew, for a window it shows anew.
                _ => None,
            };
        }
    }

    /// When the refresh numbered `refresh` came, by what `statistics` say.
    fn time_of(&self, refresh: u32, statistics: Statistics) -> Option<Instant> {
        let before = statistics.refresh.checked_sub(refresh)?;
        if before == 0 {
            return Some(statistics.refreshed);
        }
        statistics
            .refreshed
            .checked_sub(self.refresh?.checked_mul(before)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OnScreen;

    /// How long a refresh lasts in these tests.
    const REFRESH: Duration = Duration::from_micros(16_667);

    /// What a system says when the last frame it showed is `frame`, shown
    /// at refresh `shown_at`, and refresh `refresh` came at `refreshed`.
    fn said(frame: u32, shown_at: u32, refresh: u32, refreshed: Instant) -> Statistics {
        Statistics {
            frame,
            shown_at,
            refresh,
            refreshed,
        }
    }

    #[test]
    fn a_frame_shown_refreshes_before_the_last_one_timed_is_dated_back_by_them() {
        let start = Instant::now();
        let (mut counts, mut screen) = (Counts::default(), Screen::default());
        // Two refreshes the system said the time of: one lasts REFRESH.
        counts.tell(said(1, 10, 10, start), &mut screen);
        screen.presented(1, Some(2));

        counts.tell(said(2, 11, 13, start + 3 * REFRESH), &mut screen);

        let OnScreen::Told(Some(shown)) = screen.on_screen() else {
            panic!("no frame is known to be shown");
        };
        assert_eq!(shown.frame, 1);
        assert_eq!(shown.at, start + REFRESH);
    }

    #[test]
    fn a_frame_shown_before_its_refresh_is_timed_is_not_dated() {
        let start = Instant::now();
        let (mut counts, mut screen) = (Counts::default(), Screen::default());
        screen.presented(1, Some(2));

        // How long a refresh lasts is not known yet.
        counts.tell(said(2, 11, 13, start), &mut screen);

        assert_eq!(screen.on_screen(), OnScreen::Told(None));
    }

    #[test]
    fn a_system_that_counts_refreshes_anew_is_timed_anew() {
        let start = Instant::now();
        let (mut counts, mut screen) = (Counts::default(), Screen::default());
        counts.tell(said(1, 100, 100, start), &mut screen);
        counts.tell(said(1, 100, 101, start + REFRESH), &mut screen);
        screen.presented(1, Some(2));

        // The count starts again: what a refresh lasts is not known until
        // two more have been timed.
        counts.tell(said(2, 1, 3, start + 2 * REFRESH), &mut screen);

        assert_eq!(screen.on_screen(), OnScreen::Told(None));
    }

    #[test]
    fn the_refreshes_are_known_once_two_were_timed() {
        let start = Instant::now();
        let (mut counts, mut screen) = (Counts::default(), Screen::default());
        assert_eq!(screen.refreshes(), None);
        counts.tell(said(0, 10, 10, start), &mut screen);
        assert_eq!(screen.refreshes(), None);

        counts.tell(said(0, 10, 13, start + 3 * REFRESH), &mut screen);

        assert_eq!(
            screen.refreshes(),
            Refreshes::new(start + 3 * REFRESH, REFRESH)
        );
    }
}
