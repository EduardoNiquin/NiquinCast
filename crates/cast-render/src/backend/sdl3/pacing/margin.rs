//! How long before a refresh the system has to have a frame to show it then.

use std::time::Duration;

use super::extra::{A_LITTLE, Extra};

/// By how much less every frame is given while less is tried, and by half of
/// how much more once one was late.
const STEP: Duration = Duration::from_micros(500);

/// The least that is tried: the card still has to draw once the processor is
/// done.
const LEAST: Duration = Duration::from_micros(500);

/// The most that is not tried to be less than, after frames were late: a
/// system that had one wait behind another shows some more a refresh late,
/// which costs more than a few milliseconds would have.
const CAREFUL_AT_MOST: Duration = Duration::from_millis(8);

/// How many frames what was learned is kept to before less is tried, at first
/// and at most, twice as many every time: five seconds and two minutes of a
/// stream of 60 frames a second. It costs a frame that is a refresh late.
const KEPT_FOR: (u32, u32) = (300, 7_200);

/// How many it is kept to where far more was found to do than is usual: it may
/// have been a frame that was late by chance.
const DOUBTED_FOR: u32 = 60;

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
    /// What was found to do when learning ended.
    learned: Duration,
    /// What was found the time before.
    learned_before: Option<Duration>,
    /// What is given beyond it since frames were late.
    extra: Extra,
    /// How many refreshes after the first it could make a frame is shown, at
    /// best.
    usual: Option<u32>,
    /// Whether every frame is given less than the one before, until one is
    /// late.
    is_learning: bool,
    /// Frames since that ended, and since one was late.
    kept: u32,
    since_late: u32,
    /// How many frames to keep to it.
    keeps_for: u32,
    /// The least that is tried: more than [`LEAST`] once less went wrong.
    least: Duration,
}

impl Default for Margin {
    fn default() -> Self {
        Self::kept_for(KEPT_FOR.0, LEAST)
    }
}

impl Margin {
    /// One that knows nothing, and will keep to what it learns for so many
    /// frames. It tries nothing below `least`.
    fn kept_for(frames: u32, least: Duration) -> Self {
        Self {
            given: None,
            learned: Duration::ZERO,
            learned_before: None,
            extra: Extra::default(),
            usual: None,
            is_learning: true,
            kept: 0,
            since_late: CHANCE,
            keeps_for: frames,
            least,
        }
    }

    /// One that learns anew, after frames were late whatever they were given.
    /// It keeps to a little more than what they had, and for longer: with as
    /// much as that, the same would come again.
    pub(super) fn after_trouble(&self) -> Self {
        let had = self.given.unwrap_or(self.least);
        let least = (had + A_LITTLE).clamp(self.least, CAREFUL_AT_MOST);
        Self::kept_for(self.twice_as_long(), least)
    }

    /// How many frames to keep to what is learned next.
    fn twice_as_long(&self) -> u32 {
        (self.keeps_for * 2).min(KEPT_FOR.1)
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
                self.given = Some(given.saturating_sub(STEP).max(self.least));
                if given <= self.least {
                    self.has_learned();
                }
            } else if self.is_doubtful() && self.kept >= DOUBTED_FOR {
                *self = self.learned_anew(self.keeps_for);
            } else if self.kept >= self.keeps_for {
                *self = self.learned_anew(self.twice_as_long());
            }
        } else if margin + STEP >= given {
            if self.is_learning {
                self.given = Some(margin + 2 * STEP);
                self.has_learned();
            } else if self.since_late < CHANCE {
                self.extra.was_late(most.saturating_sub(self.learned));
                self.given = Some(self.learned + self.extra.given());
            } else {
                self.extra.was_late_by_chance();
            }
            self.since_late = 0;
        }
        // Otherwise the frame had less than it was to have: it says nothing
        // of whether that would have been enough.
    }

    /// One that tries less than now again, and keeps to what it learns for so
    /// many frames.
    ///
    /// Where frames are shown later than they could be, that may have changed,
    /// which only the widest margin tells: it begins with that again.
    fn learned_anew(&self, frames: u32) -> Self {
        let is_soonest = self.usual == Some(0);
        Self {
            given: self.given.filter(|_| is_soonest),
            usual: self.usual.filter(|_| is_soonest),
            learned_before: Some(self.learned),
            extra: self.extra.learned_anew(),
            ..Self::kept_for(frames, self.least.saturating_sub(A_LITTLE).max(LEAST))
        }
    }

    /// Whether far more was found to do than the time before, or than most
    /// systems need. A frame that was late by chance looks the same, so less is
    /// tried again soon.
    fn is_doubtful(&self) -> bool {
        let usual = self.learned_before.unwrap_or(CAREFUL_AT_MOST);
        self.learned > usual + A_LITTLE
    }

    fn has_learned(&mut self) {
        self.is_learning = false;
        self.learned = self.given.unwrap_or(self.least);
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

            assert_eq!(late, 1, "with {usual} refreshes at best");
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

        assert!((3..=6).contains(&first_minute), "{first_minute}");
        assert!((25..=35).contains(&hour), "{hour}");
    }

    #[test]
    fn a_system_that_needs_a_little_more_is_given_it_at_once() {
        let mut margin = Margin::default();
        frames(&mut margin, 600, 3 * MS, 0);

        let late = frames(&mut margin, 60, 5 * MS, 0);

        assert!(late <= 3, "{late}");
        assert!(margin.given(REFRESH) >= 5 * MS);
    }

    /// Here more is given without end no longer: once it was found not to help,
    /// it is a little more. Whoever hands the frames over also sees that all of
    /// them are late, and has the margin learned anew.
    #[test]
    fn frames_that_are_late_whatever_they_are_given_are_given_little_more() {
        let mut margin = Margin::default();
        frames(&mut margin, 600, 3 * MS, 0);
        let given = margin.given(REFRESH);

        frames(&mut margin, 60, REFRESH * 2, 0);

        assert_eq!(margin.given(REFRESH), given + A_LITTLE);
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

    #[test]
    fn a_margin_that_a_late_frame_made_wide_by_chance_is_tried_again_soon() {
        let mut margin = Margin::default();
        frames(&mut margin, 5, 3 * MS, 0);
        margin.learn(margin.given(REFRESH), 1, REFRESH);
        assert!(margin.given(REFRESH) > 12 * MS);

        let late = frames(&mut margin, 120, 3 * MS, 0);

        assert_eq!(late, 1);
        let given = margin.given(REFRESH);
        assert!((3 * MS..=4 * MS).contains(&given), "{given:?}");

        // One that does need as much is not asked about it every second.
        let mut margin = Margin::default();
        let late = frames(&mut margin, 5_000, 12 * MS, 0);
        assert!(late <= 6, "{late}");
    }

    #[test]
    fn trying_less_again_costs_one_frame_and_no_wider_margin() {
        let mut margin = Margin::default();
        frames(&mut margin, 200, 5 * MS, 0);
        let given = margin.given(REFRESH);

        let mut late = 0;
        for _ in 0..KEPT_FOR.0 {
            assert!(margin.given(REFRESH) <= given);
            late += frames(&mut margin, 1, 5 * MS, 0);
        }

        assert_eq!((late, margin.given(REFRESH)), (1, given));
    }

    #[test]
    fn what_went_wrong_is_not_tried_again_for_a_while() {
        let mut margin = Margin::default();
        frames(&mut margin, 60, 2 * MS, 0);
        let had = margin.given(REFRESH);
        margin = margin.after_trouble();

        // Now that everything would do.
        frames(&mut margin, 60, Duration::ZERO, 0);
        assert_eq!(margin.given(REFRESH), had + A_LITTLE);
        frames(&mut margin, 7_200, Duration::ZERO, 0);
        assert!(margin.given(REFRESH) < had);

        // From the most that is kept to it is down to the least within minutes.
        margin.least = CAREFUL_AT_MOST;
        margin = margin.after_trouble();
        frames(&mut margin, 4 * KEPT_FOR.1 + 200, Duration::ZERO, 0);
        assert_eq!(margin.given(REFRESH), LEAST);

        // However often it does, it is no reason to give half a refresh.
        margin = Margin::default();
        for _ in 0..10 {
            margin = margin.after_trouble();
            margin.given = Some(REFRESH);
        }
        assert_eq!(margin.least, CAREFUL_AT_MOST);
    }
}
