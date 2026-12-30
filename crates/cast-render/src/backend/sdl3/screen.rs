//! Which frame reached the screen when, from what the system says of the
//! frames it showed.
//!
//! A system that says anything numbers the frames presented to it, and
//! tells, now and then, the number of the last one it showed and the
//! refresh of the display that showed it. It numbers every picture shown,
//! also those that are not frames of the stream: a window painted again.

use std::collections::VecDeque;
use std::time::Instant;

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

/// Follows the frames of a renderer to the screen.
#[derive(Debug, Default)]
pub(super) struct Screen {
    /// Frames presented and not yet known to be shown, oldest first: the
    /// renderer's count and the system's number.
    followed: VecDeque<(u64, u32)>,
    /// The newest frame known to have reached the screen, and when it did.
    shown: Option<(u64, Instant)>,
    /// When the display refreshes, as far as the system says.
    refreshes: Option<Refreshes>,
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

    /// Takes note that the last picture the system showed is the one it gave
    /// `number`, and when the refresh that began to show it came, if that is
    /// known.
    pub(super) fn shown(&mut self, number: u32, at: Option<Instant>) {
        while let Some(&(frame, followed)) = self.followed.front() {
            if followed > number {
                break;
            }
            self.followed.pop_front();
            if followed < number {
                // Shown before the system was asked, and replaced since,
                // or never shown: its time is not known.
                continue;
            }
            if let Some(at) = at {
                self.shown = Some((frame, at));
                self.unmatched = 0;
            }
        }
    }

    /// Takes note that the system will never show the picture it gave
    /// `number`, as a newer one took its place. Those before it may still be
    /// on their way to the screen.
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn left_out(&mut self, number: u32) {
        self.followed.retain(|&(_, followed)| followed != number);
    }

    /// Takes note that the window is another one to the system, which may
    /// number its pictures from the start again. What it had is not shown any
    /// more.
    pub(super) fn is_made_anew(&mut self) {
        self.followed.clear();
    }

    /// Takes note of when the display refreshes, if the system says so now.
    pub(super) fn refreshing(&mut self, refreshes: Option<Refreshes>) {
        self.refreshes = refreshes;
    }

    /// What is known of when the frames reached the screen.
    pub(super) fn on_screen(&self) -> OnScreen {
        if self.numbered && self.unmatched <= UNTOLD_AFTER {
            OnScreen::Told(self.shown.map(|(frame, at)| Shown {
                frame,
                at,
                every: self.refreshes.map(Refreshes::every),
            }))
        } else {
            OnScreen::Untold
        }
    }

    /// When the display refreshes, if the system says so.
    pub(super) fn refreshes(&self) -> Option<Refreshes> {
        self.refreshes
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const MS: Duration = Duration::from_millis(1);
    /// How long a refresh lasts in these tests.
    const REFRESH: Duration = Duration::from_micros(16_667);

    #[test]
    fn a_frame_is_shown_at_the_refresh_the_system_names() {
        let start = Instant::now();
        let mut screen = Screen::default();
        screen.presented(1, Some(40));
        assert_eq!(screen.on_screen(), OnScreen::Told(None));

        screen.shown(40, Some(start + 5 * MS));

        let shown = Shown {
            frame: 1,
            at: start + 5 * MS,
            every: None,
        };
        assert_eq!(screen.on_screen(), OnScreen::Told(Some(shown)));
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
        screen.shown(23, Some(start));
        assert_eq!(screen.on_screen(), OnScreen::Told(None));

        screen.shown(24, Some(start + REFRESH));
        screen.refreshing(Refreshes::new(start, REFRESH));
        let shown = Shown {
            frame: 3,
            at: start + REFRESH,
            every: Some(REFRESH),
        };
        assert_eq!(screen.on_screen(), OnScreen::Told(Some(shown)));
    }

    #[test]
    fn a_picture_that_was_left_out_does_not_take_the_one_before_it_along() {
        let start = Instant::now();
        let mut screen = Screen::default();
        for number in 1..=3 {
            screen.presented(number.into(), Some(number));
        }

        // The first is on its way to the display when the third takes the
        // place of the second.
        screen.left_out(2);
        screen.shown(1, Some(start));

        let OnScreen::Told(Some(shown)) = screen.on_screen() else {
            panic!("no frame is known to be shown");
        };
        assert_eq!((shown.frame, shown.at), (1, start));
        assert_eq!(screen.followed, [(3, 3)]);
    }

    #[test]
    fn a_window_that_is_made_anew_is_followed_by_its_new_numbers() {
        let start = Instant::now();
        let mut screen = Screen::default();
        screen.presented(1, Some(5_000));

        screen.is_made_anew();
        screen.presented(2, Some(1));
        screen.shown(1, Some(start));

        let OnScreen::Told(Some(shown)) = screen.on_screen() else {
            panic!("no frame is known to be shown");
        };
        assert_eq!(shown.frame, 2);
    }

    #[test]
    fn a_picture_the_system_did_not_number_anew_stands_for_the_newer_frame() {
        let start = Instant::now();
        let mut screen = Screen::default();
        // A window that is hidden is not shown anew, and its picture keeps
        // the number it had.
        screen.presented(1, Some(30));
        screen.presented(2, Some(30));

        screen.shown(30, Some(start));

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
        screen.shown(1_000, Some(start));
        assert!(matches!(screen.on_screen(), OnScreen::Told(Some(_))));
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
