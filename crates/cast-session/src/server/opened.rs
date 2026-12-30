//! When the window of a client was opened, by the clock of its host.

use std::time::Instant;

use cast_proto::Window;

/// Which window of its client a connection is for, and since when there is
/// one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Opened {
    /// None for one that does not say, which is no other one that came before.
    number: Option<u64>,
    /// None for longer ago than this machine can tell.
    at: Option<Instant>,
}

impl Opened {
    /// By what the client said of its `window`, which was heard at `now`.
    pub(super) fn said_by(window: Option<Window>, now: Instant) -> Self {
        match window {
            Some(Window { number, age }) => Self {
                number: Some(number),
                at: now.checked_sub(age),
            },
            None => Self {
                number: None,
                at: Some(now),
            },
        }
    }

    /// Whether this one gives the stream to `other`, a window of the same
    /// client that has connected now. It does unless that was opened first. A
    /// window that is back takes it from its own older connection.
    ///
    /// A client can only say so to the harm of its own other windows.
    pub(super) fn gives_way_to(&self, other: &Self) -> bool {
        let is_itself = self.number.is_some() && self.number == other.number;
        is_itself || other.at >= self.at
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn window(number: u64, age: Duration, now: Instant) -> Opened {
        Opened::said_by(Some(Window { number, age }), now)
    }

    #[test]
    fn the_window_that_was_opened_last_has_the_stream_whichever_connects_last() {
        let start = Instant::now();
        let later = start + Duration::from_secs(60);
        let first = window(1, Duration::ZERO, start);
        let second = window(2, Duration::ZERO, start + Duration::from_secs(30));

        assert!(first.gives_way_to(&second));
        // The first one is back.
        let first = window(1, Duration::from_secs(60), later);
        assert!(!second.gives_way_to(&first));
        // Both were gone, and the first is back first.
        let second = window(2, Duration::from_secs(31), later + Duration::from_secs(1));
        assert!(first.gives_way_to(&second));
    }

    #[test]
    fn a_window_takes_the_stream_from_its_own_older_connection() {
        let start = Instant::now();
        let before = window(1, Duration::ZERO, start);
        // Its greeting took longer this time, so that it seems older.
        let back = window(1, Duration::from_secs(9), start + Duration::from_secs(8));

        assert!(before.gives_way_to(&back));
        let unnamed = |now| Opened::said_by(None, now);
        let another = unnamed(start + Duration::from_secs(8));
        assert!(!another.gives_way_to(&unnamed(start)));
    }

    #[test]
    fn a_window_older_than_this_machine_can_tell_is_the_oldest() {
        let now = Instant::now();
        let ancient = window(1, Duration::MAX, now);
        let new = window(2, Duration::ZERO, now);

        assert!(ancient.gives_way_to(&new));
        assert!(!new.gives_way_to(&ancient));
    }
}
