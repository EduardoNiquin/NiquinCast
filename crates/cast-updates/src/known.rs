//! What is known of the versions there are, and since when.

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::Version;

/// How long what is known is good for: nobody is asked twice in that time.
const GOOD_FOR: Duration = Duration::from_hours(24);

/// What came of asking for the newest version, to be kept in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    asked: SystemTime,
    newest: Option<Version>,
}

impl Known {
    /// That of a program which has never asked, and which is not to ask before
    /// a day has passed since `now`.
    #[must_use]
    pub const fn nothing(now: SystemTime) -> Self {
        Self {
            asked: now,
            newest: None,
        }
    }

    /// Whether it is time to ask again. A clock that was set back would have
    /// the time never come.
    #[must_use]
    pub fn is_old(&self, now: SystemTime) -> bool {
        now.duration_since(self.asked)
            .map_or(true, |ago| ago >= GOOD_FOR)
    }

    /// Says that somebody is asked at `now`, whatever comes of it.
    pub const fn ask(&mut self, now: SystemTime) {
        self.asked = now;
    }

    /// Takes in the answer: the newest version, if there is any.
    pub const fn learn(&mut self, newest: Option<Version>) {
        self.newest = newest;
    }

    /// The newest version, if it is newer than `this`.
    #[must_use]
    pub fn newer_than(&self, this: Version) -> Option<Version> {
        self.newest.filter(|&newest| newest > this)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: SystemTime = SystemTime::UNIX_EPOCH;

    #[test]
    fn nobody_is_asked_twice_in_a_day() {
        let mut known = Known::nothing(NOW);

        assert!(!known.is_old(NOW + GOOD_FOR - Duration::from_secs(1)));
        assert!(known.is_old(NOW + GOOD_FOR));
        known.ask(NOW + GOOD_FOR);
        assert!(!known.is_old(NOW + GOOD_FOR));
    }

    #[test]
    fn a_clock_that_was_set_back_does_not_keep_it_from_asking() {
        let mut known = Known::nothing(NOW + 9 * GOOD_FOR);

        assert!(known.is_old(NOW));
        known.ask(NOW);
        assert!(!known.is_old(NOW));
    }

    #[test]
    fn only_a_later_version_is_newer() {
        let [earlier, this, later] =
            ["v0.1.9", "v0.2.0", "v0.3.0"].map(|tag| Version::of_tag(tag).unwrap());
        let mut known = Known::nothing(NOW);
        assert_eq!(known.newer_than(this), None);

        for (newest, newer) in [
            (Some(earlier), None),
            (Some(this), None),
            (Some(later), Some(later)),
            // As when a release was taken back.
            (None, None),
        ] {
            known.learn(newest);
            assert_eq!(known.newer_than(this), newer);
        }
    }
}
