//! The one place there is for a stream, and who has it.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use cast_transport::Fingerprint;

use crate::StopSignal;

/// The place of the client a host streams to.
///
/// Whoever has it keeps it from every other client for as long as its
/// stream lasts. The same client that comes again takes it over from its
/// own connection: that one crashed, or its network changed, and nobody
/// knows yet. The newest connection of a client is the one that counts.
#[derive(Debug, Default)]
pub(super) struct Place {
    state: Mutex<State>,
    /// Told when a stream has let go of the place, and when a claim to it
    /// gave way to a newer one.
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    /// Who has the place, or gets it once the stream before is over.
    holder: Option<Holder>,
    /// Whether a stream is in the place: the holder's, or that of an older
    /// connection of the same client, which was told to end.
    in_use: bool,
    /// How many claims there were, by which each is known.
    claims: u64,
}

#[derive(Debug)]
struct Holder {
    client: Fingerprint,
    claim: u64,
    /// Raised when another connection of the client takes over.
    replaced: StopSignal,
}

/// What came of a claim to the place.
#[derive(Debug)]
pub(super) enum Claim<'a> {
    /// It is the claimant's, and no stream is in it.
    Granted(Held<'a>),
    /// Another client has it.
    TakenByAnother,
    /// A newer connection of the same client claimed it meanwhile.
    Replaced,
    /// A stop was requested first.
    Stopped,
}

impl Place {
    /// Whether a client other than `client` has the place.
    pub(super) fn is_taken_from(&self, client: Fingerprint) -> bool {
        let state = self.state();
        state.holder.as_ref().is_some_and(|h| h.client != client)
    }

    /// Claims the place for a new connection of `client`. An older one that
    /// has it is told to end, and this waits until its stream has, however
    /// long that takes, or until `stop` is requested.
    pub(super) fn claim(&self, client: Fingerprint, stop: &StopSignal) -> Claim<'_> {
        let mut state = self.state();
        if let Some(holder) = &state.holder {
            if holder.client != client {
                return Claim::TakenByAnother;
            }
            holder.replaced.request();
            self.changed.notify_all();
        }
        state.claims += 1;
        let claim = state.claims;
        let replaced = StopSignal::new();
        state.holder = Some(Holder {
            client,
            claim,
            replaced: replaced.clone(),
        });

        while state.in_use && !stop.is_requested() && !replaced.is_requested() {
            let waited = self
                .changed
                .wait_timeout(state, StopSignal::CHECK_INTERVAL)
                .unwrap_or_else(PoisonError::into_inner);
            state = waited.0;
        }
        if replaced.is_requested() {
            return Claim::Replaced;
        }
        if stop.is_requested() {
            state.holder = None;
            return Claim::Stopped;
        }
        state.in_use = true;
        Claim::Granted(Held {
            place: self,
            claim,
            replaced,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The place, for as long as this is held.
#[derive(Debug)]
pub(super) struct Held<'a> {
    place: &'a Place,
    claim: u64,
    replaced: StopSignal,
}

impl Held<'_> {
    /// Raised when another connection of the client is to have the place,
    /// and waits for this to be let go of.
    pub(super) fn replaced(&self) -> &StopSignal {
        &self.replaced
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut state = self.place.state();
        state.in_use = false;
        // A newer connection may have it by now.
        state.holder.take_if(|holder| holder.claim == self.claim);
        self.place.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    /// Longer than anything here takes: a test that waits it out has failed.
    const PATIENCE: Duration = Duration::from_secs(10);

    fn client(number: u8) -> Fingerprint {
        Fingerprint::from([number; 32])
    }

    /// A stop that comes when a test has lost its patience: a claim that
    /// waits for what never happens fails its test instead of hanging it.
    fn stop_in_the_end() -> StopSignal {
        let stop = StopSignal::new();
        thread::spawn({
            let stop = stop.clone();
            move || {
                thread::sleep(PATIENCE);
                stop.request();
            }
        });
        stop
    }

    fn granted(claim: Claim<'_>) -> Held<'_> {
        match claim {
            Claim::Granted(held) => held,
            other => panic!("the place was not granted: {other:?}"),
        }
    }

    /// Waits for something that happens on another thread, within reason.
    fn eventually(condition: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + PATIENCE;
        while !condition() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        condition()
    }

    #[test]
    fn a_place_that_is_taken_is_not_given_to_another_client_until_it_is_free() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let held = granted(place.claim(client(1), &stop));

        assert!(place.is_taken_from(client(2)));
        assert!(!place.is_taken_from(client(1)));
        let refused = place.claim(client(2), &stop);
        assert!(matches!(refused, Claim::TakenByAnother), "got {refused:?}");
        assert!(!held.replaced().is_requested(), "it was pushed out");

        drop(held);
        assert!(!place.is_taken_from(client(2)));
        granted(place.claim(client(2), &stop));
    }

    #[test]
    fn a_client_that_comes_again_gets_its_place_once_its_older_stream_let_go() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let older = granted(place.claim(client(1), &stop));
        let let_go = AtomicBool::new(false);

        thread::scope(|threads| {
            let newer = threads.spawn(|| {
                let held = granted(place.claim(client(1), &stop));
                let after = let_go.load(Ordering::SeqCst);
                (after, held)
            });
            let told = eventually(|| older.replaced().is_requested());
            // Meanwhile it is nobody else's.
            let kept = place.is_taken_from(client(2));
            let_go.store(true, Ordering::SeqCst);
            drop(older);
            let (after, held) = newer.join().unwrap();

            assert!(told, "the older stream was never told to end");
            assert!(kept, "another client could have slipped in");
            assert!(after, "two streams had the place at once");
            assert!(place.is_taken_from(client(2)));
            drop(held);
        });
        assert!(!place.is_taken_from(client(2)));
    }

    #[test]
    fn of_the_connections_of_a_client_that_wait_for_its_place_the_newest_gets_it() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let oldest = granted(place.claim(client(1), &stop));

        thread::scope(|threads| {
            let older = threads.spawn(|| matches!(place.claim(client(1), &stop), Claim::Replaced));
            assert!(eventually(|| oldest.replaced().is_requested()));
            let newest =
                threads.spawn(|| matches!(place.claim(client(1), &stop), Claim::Granted(_)));
            // It ends although the place is still in use.
            let gave_way = eventually(|| older.is_finished());
            drop(oldest);

            assert!(gave_way && older.join().unwrap());
            assert!(newest.join().unwrap());
        });
        assert!(!place.is_taken_from(client(2)));
    }

    #[test]
    fn a_stop_ends_the_wait_for_an_older_stream() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let _held = granted(place.claim(client(1), &stop));
        stop.request();

        let stopped = place.claim(client(1), &stop);

        assert!(matches!(stopped, Claim::Stopped), "got {stopped:?}");
    }
}
