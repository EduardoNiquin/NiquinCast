//! How long before a refresh the system has to have a frame to show it then.

use std::time::Duration;

/// By how much less every frame is given while less is tried, and by half of
/// how much more once one was late.
const STEP: Duration = Duration::from_micros(500);

/// The least that is tried: the card still has to draw once the processor is
/// done.
const LEAST: Duration = Duration::from_micros(500);

/// How many frames what was learned is kept to before it is learned anew, at
/// first and at most, twice as many every time: a second and two minutes of a
/// stream of 60 frames a second. It costs two frames that are a refresh late,
/// and some that are handed over earlier than they have to be.
const KEPT_FOR: (u32, u32) = (60, 7_200);

/// How many frames lie between two that are late at least, for them to be
/// chance and no reason to give more.
const CHANCE: u32 = 120;

/// Learns how long before a refresh the system has to have a frame, by when
/// it showed those it was given.
///
/// A desktop puts its picture together some time before a refresh, says
/// nowhere how long, and changes it as it goes. It may also show every frame
/// a refresh or two after the first it could: no margin helps against that,
/// and it is told from being late by beginning with the widest there is.
#[derive(Debug)]
pub(super) struct Margin {
    /// What a frame is given. None for the most it can be.
    given: Option<Duration>,
    /// How many refreshes after the first it could make a frame is shown, at
    /// best.
    usual: Option<u32>,
    /// Whether every frame is given less than the one before, until two were
    /// late at the same.
    is_learning: bool,
    /// What the last one had that was late meanwhile, which may have been
    /// chance.
    not_enough: Option<Duration>,
    /// Frames since that ended, and since one was late.
    kept: u32,
    since_late: u32,
    /// How many frames to keep to it.
    keeps_for: u32,
}

impl Default for Margin {
    fn default() -> Self {
        Self::kept_for(KEPT_FOR.0)
    }
}

impl Margin {
    /// One that knows nothing, and will keep to what it learns for so many
    /// frames.
    const fn kept_for(frames: u32) -> Self {
        Self {
            given: None,
            usual: None,
            is_learning: true,
            not_enough: None,
            kept: 0,
            since_late: CHANCE,
            keeps_for: frames,
        }
    }

    /// What to give the next frame, of the `most` it can be given.
    pub(super) fn given(&self, most: Duration) -> Duration {
        self.given.map_or(most, |given| given.min(most))
    }

    /// How many refreshes after the first it could make a frame is shown, at
    /// best. None before one was shown.
    pub(super) const fn usual(&self) -> Option<u32> {
        self.usual
    }

    /// Takes note that the system had a frame `margin` before a refresh, and
    /// showed it `later` refreshes after that one. `most` is what a frame can
    /// be given.
    pub(super) fn learn(&mut self, margin: Duration, later: u32, most: Duration) {
        let given = self.given(most);
        self.kept = self.kept.saturating_add(1);
        self.since_late = self.since_late.saturating_add(1);
        if self.usual.is_none_or(|usual| later <= usual) {
            self.usual = Some(later);
            if self.is_learning {
                self.given = Some(given.saturating_sub(STEP).max(LEAST));
                if given <= LEAST {
                    self.has_learned();
                }
            } else if self.kept >= self.keeps_for {
                *self = Self::kept_for((self.keeps_for * 2).min(KEPT_FOR.1));
            }
        } else if margin + STEP >= given {
            if self.is_learning {
                self.given = Some(margin + 2 * STEP);
                let before = self.not_enough.replace(margin);
                if before.is_some_and(|before| margin.abs_diff(before) <= 2 * STEP) {
                    self.has_learned();
                }
            } else if self.since_late < CHANCE {
                self.given = Some(given + 2 * STEP);
            }
            self.since_late = 0;
        }
        // Otherwise the frame had less than it was to have: it says nothing
        // of whether that would have been enough.
    }

    fn has_learned(&mut self) {
        self.is_learning = false;
        self.kept = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const REFRESH: Duration = Duration::from_micros(16_667);

    /// Gives `frames` frames to a system that needs each `needs` before a
    /// refresh and shows it `usual` refreshes after at best, and returns how
    /// many were late.
    fn frames(margin: &mut Margin, frames: u32, needs: Duration, usual: u32) -> u32 {
        (0..frames)
            .filter(|_| {
                let given = margin.given(REFRESH);
                let is_late = given < needs;
                margin.learn(given, usual + u32::from(is_late), REFRESH);
                is_late
            })
            .count()
            .try_into()
            .unwrap()
    }

    #[test]
    fn what_a_system_needs_is_found_in_less_than_a_second_and_kept_to() {
        for usual in [0, 1] {
            let mut margin = Margin::default();

            let late = frames(&mut margin, 60, 5 * MS, usual);

            assert_eq!(late, 2, "with {usual} refreshes at best");
            let given = margin.given(REFRESH);
            assert!((5 * MS..=6 * MS).contains(&given), "{given:?}");
        }
    }

    #[test]
    fn a_system_that_needs_nothing_is_given_the_least() {
        let mut margin = Margin::default();

        let late = frames(&mut margin, 60, Duration::ZERO, 1);

        assert_eq!((late, margin.given(REFRESH)), (0, LEAST));
    }

    #[test]
    fn less_is_tried_ever_more_seldom() {
        let mut margin = Margin::default();

        let first_minute = frames(&mut margin, 3_600, 5 * MS, 0);
        let hour = frames(&mut margin, 60 * 3_600, 5 * MS, 0);

        assert!((8..=16).contains(&first_minute), "{first_minute}");
        assert!((50..=70).contains(&hour), "{hour}");
    }

    #[test]
    fn a_system_that_needs_more_is_given_more_at_once() {
        let mut margin = Margin::default();
        frames(&mut margin, 600, 3 * MS, 0);

        let late = frames(&mut margin, 60, 7 * MS, 0);

        assert!(late <= 6, "{late}");
        assert!(margin.given(REFRESH) >= 7 * MS);
    }

    #[test]
    fn a_system_that_needs_less_again_is_given_less_after_a_while() {
        let mut margin = Margin::default();
        frames(&mut margin, 60, 18 * MS, 0);

        frames(&mut margin, 700, 5 * MS, 0);

        let given = margin.given(REFRESH);
        assert!((5 * MS..=6 * MS).contains(&given), "{given:?}");
    }

    #[test]
    fn a_frame_that_is_late_by_chance_is_no_reason_to_give_more() {
        let mut margin = Margin::default();
        // By now what was learned is kept to for more than a minute.
        frames(&mut margin, 5_000, 3 * MS, 0);
        let given = margin.given(REFRESH);

        for _ in 0..3 {
            frames(&mut margin, CHANCE, 3 * MS, 0);
            margin.learn(given, 1, REFRESH);
        }
        assert_eq!(margin.given(REFRESH), given);

        margin.learn(given, 1, REFRESH);
        assert_eq!(margin.given(REFRESH), given + 2 * STEP);
    }

    #[test]
    fn a_frame_that_came_late_itself_does_not_widen_the_margin() {
        let mut margin = Margin::default();
        frames(&mut margin, 600, 3 * MS, 0);
        let given = margin.given(REFRESH);

        margin.learn(MS, 1, REFRESH);

        assert_eq!(margin.given(REFRESH), given);
    }
}
