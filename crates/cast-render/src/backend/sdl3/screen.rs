//! Which frame reached the screen when, from what the system says of the
//! frames it showed.
//!
//! A system that says anything numbers the frames presented to it, and
//! tells, now and then, the number of the last one it showed and the
//! refresh of the display that showed it. It numbers every picture shown,
//! also those that are not frames of the stream: a window painted again.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::pacing::Refreshes;
use crate::{OnScreen, Shown};

/// How many frames presented are followed to the screen at most. A system
/// shows a frame within a few refreshes, or not at all: a window that is
/// hidden shows nothing.
const FOLLOWED_AT_MOST: usize = 8;

/// How many frames in a row may go without the system saying when they
/// were shown before it is taken to say nothing: two seconds of a stream
/// of 60 frames a second. A window that is hidden shows nothing, and a
/// system may say what it says in a way that does not match its numbers.
const UNTOLD_AFTER: u64 = 120;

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

/// Follows the frames of a renderer to the screen.
#[derive(Debug, Default)]
pub(super) struct Screen {
    /// Frames presented and not yet known to be shown, oldest first: the
    /// renderer's count and the system's number.
    followed: VecDeque<(u64, u32)>,
    /// The newest frame known to have reached the screen.
    shown: Option<Shown>,
    /// What the system said last.
    last: Option<Statistics>,
    /// How long a refresh lasts, once the system has said when two of
    /// them came.
    refresh: Option<Duration>,
    /// Whether the system numbered the last frame presented.
    numbered: bool,
    /// Frames presented since the last one the system said was shown.
    unmatched: u64,
}

impl Screen {
    /// Takes note that the `frame`-th frame of the renderer was presented,
    /// and that the system gave it `number`, if it numbers frames.
    pub(super) fn presented(&mut self, frame: u64, number: Option<u32>) {
        self.numbered = number.is_some();
        self.unmatched = self.unmatched.saturating_add(1);
        let Some(number) = number else { return };
        if self.followed.len() == FOLLOWED_AT_MOST {
            self.followed.pop_front();
        }
        self.followed.push_back((frame, number));
    }

    /// Takes in what the system says now.
    pub(super) fn observe(&mut self, statistics: Statistics) {
        self.learn_the_refresh(statistics);
        while let Some(&(frame, number)) = self.followed.front() {
            if number > statistics.frame {
                break;
            }
            self.followed.pop_front();
            if number < statistics.frame {
                // Shown before the system was asked, and replaced since,
                // or never shown: its time is not known.
                continue;
            }
            if let Some(at) = self.time_of(statistics.shown_at, statistics) {
                self.shown = Some(Shown { frame, at });
                self.unmatched = 0;
            }
        }
    }

    /// What is known of when the frames reached the screen.
    pub(super) fn on_screen(&self) -> OnScreen {
        if self.numbered && self.unmatched <= UNTOLD_AFTER {
            OnScreen::Told(self.shown)
        } else {
            OnScreen::Untold
        }
    }

    /// When the display refreshes, once the system has said when two
    /// refreshes came.
    pub(super) fn refreshes(&self) -> Option<Refreshes> {
        Refreshes::new(self.last?.refreshed, self.refresh?)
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

    const MS: Duration = Duration::from_millis(1);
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
    fn a_frame_is_shown_at_the_refresh_the_system_names() {
        let start = Instant::now();
        let mut screen = Screen::default();
        screen.presented(1, Some(40));
        assert_eq!(screen.on_screen(), OnScreen::Told(None));

        screen.observe(said(40, 7, 7, start + 5 * MS));

        let shown = Shown {
            frame: 1,
            at: start + 5 * MS,
        };
        assert_eq!(screen.on_screen(), OnScreen::Told(Some(shown)));
    }

    #[test]
    fn a_frame_shown_refreshes_before_the_last_one_timed_is_dated_back_by_them() {
        let start = Instant::now();
        let mut screen = Screen::default();
        // Two refreshes the system said the time of: one lasts REFRESH.
        screen.observe(said(1, 10, 10, start));
        screen.presented(1, Some(2));

        screen.observe(said(2, 11, 13, start + 3 * REFRESH));

        let OnScreen::Told(Some(shown)) = screen.on_screen() else {
            panic!("no frame is known to be shown");
        };
        assert_eq!(shown.frame, 1);
        assert_eq!(shown.at, start + REFRESH);
    }

    #[test]
    fn a_frame_shown_before_its_refresh_is_timed_is_not_dated() {
        let start = Instant::now();
        let mut screen = Screen::default();
        screen.presented(1, Some(2));

        // How long a refresh lasts is not known yet.
        screen.observe(said(2, 11, 13, start));

        assert_eq!(screen.on_screen(), OnScreen::Told(None));
    }

    #[test]
    fn frames_the_system_replaced_before_it_was_asked_are_not_dated() {
        let start = Instant::now();
        let mut screen = Screen::default();
        screen.presented(1, Some(21));
        screen.presented(2, Some(22));
        // The system showed a picture of its own between the second frame
        // and the third: a window painted again.
        screen.presented(3, Some(24));

        // The system shows that picture: the first two frames came and
        // went, and the third is still to come.
        screen.observe(said(23, 5, 5, start));
        assert_eq!(screen.on_screen(), OnScreen::Told(None));

        screen.observe(said(24, 6, 6, start + REFRESH));
        let shown = Shown {
            frame: 3,
            at: start + REFRESH,
        };
        assert_eq!(screen.on_screen(), OnScreen::Told(Some(shown)));
    }

    #[test]
    fn a_picture_the_system_did_not_number_anew_stands_for_the_newer_frame() {
        let start = Instant::now();
        let mut screen = Screen::default();
        // A window that is hidden is not shown anew, and its picture keeps
        // the number it had.
        screen.presented(1, Some(30));
        screen.presented(2, Some(30));

        screen.observe(said(30, 4, 4, start));

        let OnScreen::Told(Some(shown)) = screen.on_screen() else {
            panic!("no frame is known to be shown");
        };
        assert_eq!(shown.frame, 2);
    }

    #[test]
    fn a_system_that_does_not_number_frames_says_nothing() {
        let mut screen = Screen::default();
        assert_eq!(screen.on_screen(), OnScreen::Untold);

        screen.presented(1, None);

        assert_eq!(screen.on_screen(), OnScreen::Untold);
    }

    #[test]
    fn a_system_that_never_says_which_frame_it_showed_is_taken_to_say_nothing() {
        let start = Instant::now();
        let mut screen = Screen::default();
        for frame in 1..=UNTOLD_AFTER {
            screen.presented(frame, Some(u32::try_from(frame).unwrap()));
        }
        assert_eq!(screen.on_screen(), OnScreen::Told(None));

        screen.presented(UNTOLD_AFTER + 1, Some(1_000));
        assert_eq!(screen.on_screen(), OnScreen::Untold);

        // Until it says it again.
        screen.observe(said(1_000, 1, 1, start));
        assert!(matches!(screen.on_screen(), OnScreen::Told(Some(_))));
    }

    #[test]
    fn a_system_that_counts_refreshes_anew_is_timed_anew() {
        let start = Instant::now();
        let mut screen = Screen::default();
        screen.observe(said(1, 100, 100, start));
        screen.observe(said(1, 100, 101, start + REFRESH));
        screen.presented(1, Some(2));

        // The count starts again: what a refresh lasts is not known until
        // two more have been timed.
        screen.observe(said(2, 1, 3, start + 2 * REFRESH));

        assert_eq!(screen.on_screen(), OnScreen::Told(None));
    }

    #[test]
    fn the_refreshes_are_known_once_two_were_timed() {
        let start = Instant::now();
        let mut screen = Screen::default();
        assert_eq!(screen.refreshes(), None);
        screen.observe(said(0, 10, 10, start));
        assert_eq!(screen.refreshes(), None);

        screen.observe(said(0, 10, 13, start + 3 * REFRESH));

        assert_eq!(
            screen.refreshes(),
            Refreshes::new(start + 3 * REFRESH, REFRESH)
        );
    }

    #[test]
    fn followed_frames_are_bounded() {
        let mut screen = Screen::default();
        for frame in 1..=100 {
            screen.presented(frame, Some(u32::try_from(frame).unwrap()));
        }

        assert_eq!(screen.followed.len(), FOLLOWED_AT_MOST);
        assert_eq!(screen.followed.front(), Some(&(93, 93)));
    }
}
