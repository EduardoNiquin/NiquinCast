//! Something a client says that holds until it says otherwise, and that costs
//! its host something each time it changes.

use std::time::{Duration, Instant};

/// The least time between two changes of what is in force. A client that says
/// more often is heard less often, with the newest thing it said.
pub(crate) const CHANGE_SPACING: Duration = Duration::from_secs(1);

/// What a client said last, and what of it is in force. That is nothing until
/// it says something, which is in force at once.
#[derive(Debug, Default)]
pub(super) struct Spaced<T> {
    said: T,
    in_force: T,
    /// When what is in force last changed.
    changed_at: Option<Instant>,
}

impl<T: Copy + PartialEq> Spaced<T> {
    /// Takes note that the client said `what` at `now`.
    pub(super) fn said(&mut self, what: T, now: Instant) {
        self.said = what;
        self.settle(now);
    }

    /// Puts what the client said last in force at `now`, if it is time to,
    /// and returns what is.
    pub(super) fn settle(&mut self, now: Instant) -> T {
        let is_spaced = |at: Instant| now.saturating_duration_since(at) >= CHANGE_SPACING;
        if self.said != self.in_force && self.changed_at.is_none_or(is_spaced) {
            self.in_force = self.said;
            self.changed_at = Some(now);
        }
        self.in_force
    }

    /// What is in force.
    pub(super) const fn in_force(&self) -> T {
        self.in_force
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn what_a_client_says_takes_effect_at_once_and_then_once_a_second_with_the_newest() {
        let start = Instant::now();
        let mut spaced = Spaced::default();

        spaced.said(40, start);
        assert_eq!(spaced.in_force(), 40);

        spaced.said(30, start + 100 * MS);
        spaced.said(20, start + 200 * MS);
        assert_eq!(spaced.settle(start + 999 * MS), 40, "within a second");
        assert_eq!(spaced.settle(start + CHANGE_SPACING), 20);

        // Said again, it changes nothing, and does not hold back what comes
        // after it.
        spaced.said(20, start + 2_000 * MS);
        spaced.said(0, start + 2_100 * MS);
        assert_eq!(spaced.in_force(), 0);
    }

    #[test]
    fn the_spacing_of_changes_is_the_one_the_protocol_document_gives() {
        assert_eq!(CHANGE_SPACING, Duration::from_secs(1));
    }
}
