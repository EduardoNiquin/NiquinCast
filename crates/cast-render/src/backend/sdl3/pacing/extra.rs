//! What frames are given beyond what was learned, once some are late.

use std::time::Duration;

/// How much more they are given at once: many a frame that is late needs no
/// more than that. It is also the most where more does not help.
pub(super) const A_LITTLE: Duration = Duration::from_millis(2);

/// By how much it grows with each late frame until then.
const STEP: Duration = Duration::from_millis(1);

/// How many are late in spite of it before twice as much is tried.
const LATE_BEFORE_MORE: u32 = 3;

/// Finds out whether more helps.
///
/// A desktop that needs more now and then shows fewer frames late the more
/// they are given. Another one leaves out a refresh now and then whatever they
/// are given, and more would only make every other frame older. The two are
/// told apart by trying: twice as much each time, up to a whole refresh, and
/// back to a little if frames are late even then.
#[derive(Debug, Clone, Copy)]
pub(super) struct Extra {
    given: Duration,
    /// The most to give now.
    most: Duration,
    /// Frames that were late with the most.
    late: u32,
    /// How often in a row it did not help.
    in_vain: u32,
    /// How many times what is needed is learned anew before it is tried again.
    rests: u32,
}

impl Default for Extra {
    fn default() -> Self {
        Self {
            given: Duration::ZERO,
            most: A_LITTLE,
            late: 0,
            in_vain: 0,
            rests: 0,
        }
    }
}

impl Extra {
    pub(super) const fn given(&self) -> Duration {
        self.given
    }

    /// Takes note that a frame was late again, soon after another, where there
    /// is `room` for so much more at the most.
    pub(super) fn was_late(&mut self, room: Duration) {
        if self.given < self.most.min(room) {
            self.given = (self.given + STEP).min(self.most);
            return;
        }
        if self.rests > 0 {
            return;
        }
        self.late += 1;
        if self.late < LATE_BEFORE_MORE {
            return;
        }
        self.late = 0;
        if self.given < room {
            self.most *= 2;
            self.given = self.most.min(room);
        } else {
            self.in_vain += 1;
            self.rests = 1 << self.in_vain.min(8);
            self.most = A_LITTLE;
            self.given = A_LITTLE.min(room);
        }
    }

    /// Takes note that a frame was late long after the one before it.
    pub(super) const fn was_late_by_chance(&mut self) {
        self.late = 0;
    }

    /// What is left of it once what is needed was learned anew. Where it was
    /// in vain, it is tried again ever more seldom.
    pub(super) fn learned_anew(self) -> Self {
        let has_helped = self.most > A_LITTLE;
        Self {
            in_vain: if has_helped { 0 } else { self.in_vain },
            rests: self.rests.saturating_sub(1),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const ROOM: Duration = Duration::from_millis(14);

    /// How many frames are late, one soon after the other, before `extra` is
    /// `enough`, of 100 at most.
    fn late(extra: &mut Extra, enough: Duration) -> usize {
        (0..100)
            .take_while(|_| {
                let is_late = extra.given() < enough;
                if is_late {
                    extra.was_late(ROOM);
                }
                is_late
            })
            .count()
    }

    #[test]
    fn a_little_more_is_given_at_once_and_far_more_soon() {
        assert_eq!(late(&mut Extra::default(), 2 * MS), 2);
        assert_eq!(late(&mut Extra::default(), 8 * MS), 8);
        assert_eq!(late(&mut Extra::default(), ROOM), 11);
    }

    #[test]
    fn where_more_does_not_help_it_is_a_little() {
        let mut extra = Extra::default();

        assert_eq!(late(&mut extra, Duration::MAX), 100);

        assert_eq!(extra.given(), A_LITTLE);
    }

    #[test]
    fn what_was_in_vain_is_tried_ever_more_seldom() {
        let mut extra = Extra::default();
        let mut tried = Vec::new();
        for time in 0..15 {
            late(&mut extra, Duration::MAX);
            let has_tried = extra.in_vain > tried.len().try_into().unwrap();
            if has_tried {
                tried.push(time);
            }
            extra = extra.learned_anew();
        }

        assert_eq!(tried, [0, 2, 6, 14]);
    }

    #[test]
    fn frames_that_are_late_now_and_then_are_no_reason_to_try() {
        let mut extra = Extra::default();
        for _ in 0..20 {
            extra.was_late(ROOM);
            extra.was_late(ROOM);
            extra.was_late_by_chance();
        }

        assert_eq!(extra.given(), A_LITTLE);
    }
}
