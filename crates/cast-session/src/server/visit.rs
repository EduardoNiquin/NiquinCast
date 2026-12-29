//! How long a client may stay, and what is done about one that stays longer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use cast_transport::HangUp;

use super::eviction::Eviction;

/// How long a client may take from when it comes until it is let in: the
/// four waits of a pairing, of five seconds each. One that is turned away is
/// gone by then too.
const AT_THE_DOOR: Duration = Duration::from_secs(20);

/// How long a client may take to leave once it has to: until it was sent
/// what was on its way, was told why and has hung up.
pub(super) const PARTING: Duration = Duration::from_secs(3);

/// The time one client is with the host.
///
/// The thread that attends to a client waits for it again and again, and a
/// client that takes a byte now and then makes each wait as long as it
/// likes. So that thread only says here how things stand, and the one that
/// waits for clients sees to it that nobody stays too long.
pub(super) struct Visit {
    hang_up: Box<dyn HangUp>,
    eviction: Eviction,
    /// When it has to be over, if it does.
    gone_by: Mutex<Option<Instant>>,
    hung_up: AtomicBool,
}

impl Visit {
    /// That of a client that comes at `now`, whose connection `hang_up`
    /// ends.
    pub(super) fn begun(hang_up: Box<dyn HangUp>, now: Instant) -> Self {
        Self {
            hang_up,
            eviction: Eviction::default(),
            gone_by: Mutex::new(Some(now + AT_THE_DOOR)),
            hung_up: AtomicBool::new(false),
        }
    }

    /// What takes the place from the client, once it has one.
    pub(super) fn eviction(&self) -> &Eviction {
        &self.eviction
    }

    /// The client is let in, and may stay for as long as it is not evicted.
    pub(super) fn may_stay(&self) {
        self.set_gone_by(None);
    }

    /// The client has nothing to stay for any more, as of `now`.
    pub(super) fn is_over(&self, now: Instant) {
        self.set_gone_by(Some(now + PARTING));
    }

    /// Whether the client should have been gone at `now`.
    pub(super) fn is_overdue(&self, now: Instant) -> bool {
        let gone_by = *self.gone_by.lock().unwrap_or_else(PoisonError::into_inner);
        let evicted = self.eviction.since().map(|since| since + PARTING);
        [gone_by, evicted].into_iter().flatten().any(|by| by <= now)
    }

    /// Ends the connection, whatever the client and the thread that attends
    /// to it are doing.
    pub(super) fn hang_up(&self) {
        if !self.hung_up.swap(true, Ordering::Relaxed) {
            self.hang_up.hang_up();
        }
    }

    fn set_gone_by(&self, by: Option<Instant>) {
        *self.gone_by.lock().unwrap_or_else(PoisonError::into_inner) = by;
    }
}

#[cfg(test)]
mod tests {
    use cast_proto::Refusal;

    use super::*;

    /// Just before `time` has passed.
    fn almost(time: Duration) -> Duration {
        time.saturating_sub(Duration::from_millis(1))
    }

    struct Nothing;

    impl HangUp for Nothing {
        fn hang_up(&self) {}
    }

    fn begun(now: Instant) -> Visit {
        Visit::begun(Box::new(Nothing), now)
    }

    #[test]
    fn a_client_that_is_not_let_in_is_overdue_after_the_time_it_has_at_the_door() {
        let came = Instant::now();
        let visit = begun(came);

        assert!(!visit.is_overdue(came + almost(AT_THE_DOOR)));
        assert!(visit.is_overdue(came + AT_THE_DOOR));
    }

    #[test]
    fn a_client_that_was_let_in_stays_until_there_is_nothing_to_stay_for() {
        let came = Instant::now();
        let later = came + Duration::from_secs(3_600);
        let visit = begun(came);

        visit.may_stay();
        assert!(!visit.is_overdue(later));
        visit.is_over(later);

        assert!(!visit.is_overdue(later + almost(PARTING)));
        assert!(visit.is_overdue(later + PARTING));
    }

    #[test]
    fn a_client_that_was_evicted_is_overdue_soon_after() {
        let visit = begun(Instant::now());
        visit.may_stay();

        visit.eviction().order(Refusal::Unpaired);

        let since = visit.eviction().since().unwrap();
        assert!(!visit.is_overdue(since + almost(PARTING)));
        assert!(visit.is_overdue(since + PARTING));
    }

    #[test]
    fn the_time_at_the_door_and_to_leave_are_those_the_documents_give() {
        assert_eq!(AT_THE_DOOR, Duration::from_secs(20));
        assert_eq!(PARTING, Duration::from_secs(3));
    }
}
