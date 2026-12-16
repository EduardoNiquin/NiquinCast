//! A place for one value, where a newer one replaces one that was not taken.
//!
//! It joins a thread that produces values to one that consumes them when
//! only the newest value matters: a consumer that falls behind is handed
//! what is current, not everything it missed.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Holds the newest value that one thread left for another.
#[derive(Debug)]
pub(crate) struct Latest<T> {
    state: Mutex<State<T>>,
    /// Told when a value is left and when no more will be.
    changed: Condvar,
}

#[derive(Debug)]
struct State<T> {
    waiting: Option<T>,
    /// Values that were replaced before they were taken.
    replaced: u64,
    finished: bool,
}

/// What a wait for a value ended with.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Taken<T> {
    /// The newest value, which nobody had taken yet.
    Value(T),
    /// No value was left in the time allowed.
    Nothing,
    /// No value waits and no more will come.
    Finished,
}

impl<T> Latest<T> {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                waiting: None,
                replaced: 0,
                finished: false,
            }),
            changed: Condvar::new(),
        }
    }

    /// Leaves `value` to be taken, in place of one that was not taken yet.
    pub(crate) fn put(&self, value: T) {
        let replaced = {
            let mut state = self.state();
            let replaced = state.waiting.replace(value);
            state.replaced += u64::from(replaced.is_some());
            replaced
        };
        self.changed.notify_one();
        // Freed here, where nobody waits for it.
        drop(replaced);
    }

    /// Says that no more values will come. One that waits can still be
    /// taken.
    pub(crate) fn finish(&self) {
        self.state().finished = true;
        self.changed.notify_one();
    }

    /// Waits up to `timeout` for a value and takes it.
    pub(crate) fn take(&self, timeout: Duration) -> Taken<T> {
        let nothing_yet = |state: &mut State<T>| state.waiting.is_none() && !state.finished;
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.state(), timeout, nothing_yet)
            .unwrap_or_else(PoisonError::into_inner);

        match state.waiting.take() {
            Some(value) => Taken::Value(value),
            None if state.finished => Taken::Finished,
            None => Taken::Nothing,
        }
    }

    /// How many values were replaced before they were taken.
    pub(crate) fn replaced(&self) -> u64 {
        self.state().replaced
    }

    fn state(&self) -> MutexGuard<'_, State<T>> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use super::*;

    const NO_WAIT: Duration = Duration::ZERO;
    /// Longer than any of these tests waits: one that waits it out has
    /// failed.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// Waits for a value on another thread while `act` runs on this one,
    /// and returns what the wait ended with. The wait must end because of
    /// what `act` did, not because its time ran out.
    fn taken_while<T: Send>(latest: &Latest<T>, act: impl FnOnce()) -> Taken<T> {
        let started = Instant::now();
        let taken = thread::scope(|threads| {
            let waiting = threads.spawn(|| latest.take(PATIENCE));
            // Time for the other thread to start waiting.
            thread::sleep(Duration::from_millis(50));
            act();
            waiting.join().unwrap()
        });
        assert!(started.elapsed() < PATIENCE, "nobody woke the wait");
        taken
    }

    #[test]
    fn a_value_is_taken_once() {
        let latest = Latest::new();

        latest.put(1);

        assert_eq!(latest.take(NO_WAIT), Taken::Value(1));
        assert_eq!(latest.take(NO_WAIT), Taken::Nothing);
        assert_eq!(latest.replaced(), 0);
    }

    #[test]
    fn a_newer_value_replaces_one_that_was_not_taken() {
        let latest = Latest::new();

        latest.put(1);
        latest.put(2);
        latest.put(3);

        assert_eq!(latest.take(NO_WAIT), Taken::Value(3));
        assert_eq!(latest.take(NO_WAIT), Taken::Nothing);
        assert_eq!(latest.replaced(), 2);
    }

    #[test]
    fn a_value_that_was_taken_is_not_counted_as_replaced() {
        let latest = Latest::new();

        latest.put(1);
        assert_eq!(latest.take(NO_WAIT), Taken::Value(1));
        latest.put(2);

        assert_eq!(latest.take(NO_WAIT), Taken::Value(2));
        assert_eq!(latest.replaced(), 0);
    }

    #[test]
    fn the_last_value_is_still_taken_after_the_end() {
        let latest = Latest::new();

        latest.put(1);
        latest.finish();

        assert_eq!(latest.take(NO_WAIT), Taken::Value(1));
        assert_eq!(latest.take(NO_WAIT), Taken::Finished);
        // And it stays that way.
        assert_eq!(latest.take(NO_WAIT), Taken::Finished);
    }

    #[test]
    fn a_wait_ends_when_its_time_is_up() {
        const TIMEOUT: Duration = Duration::from_millis(50);
        let latest = Latest::<u8>::new();

        let started = Instant::now();
        let taken = latest.take(TIMEOUT);

        assert_eq!(taken, Taken::Nothing);
        assert!(started.elapsed() >= TIMEOUT);
    }

    #[test]
    fn a_wait_ends_as_soon_as_a_value_is_left() {
        let latest = Latest::new();

        let taken = taken_while(&latest, || latest.put(1));

        assert_eq!(taken, Taken::Value(1));
    }

    #[test]
    fn a_wait_ends_as_soon_as_no_more_values_will_come() {
        let latest = Latest::<u8>::new();

        let taken = taken_while(&latest, || latest.finish());

        assert_eq!(taken, Taken::Finished);
    }
}
