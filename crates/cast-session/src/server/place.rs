//! The one place there is for a stream, and who has it.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use cast_identity::{Fingerprint, Rights};
use cast_proto::Refusal;
use cast_transport::Route;

use super::eviction::Eviction;
use super::opened::Opened;
use crate::StopSignal;

/// The place of the client a host streams to.
///
/// Whoever has it keeps it from every other client for as long as its
/// stream lasts. The same client that comes again takes it over from its
/// own connection: that one crashed, or its network changed, and nobody
/// knows yet. The newest connection of a client is the one that counts, unless
/// it is that of a window which was [opened](Opened) before the one that has
/// the place.
/// And the host may take the place from a client that is to have it no
/// longer.
///
/// Whoever has the host serve keeps it, to see at any time who has it.
#[derive(Debug, Default)]
pub struct Place {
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
    is: Claimant,
    claim: u64,
}

/// A connection of a client that is to have the place.
#[derive(Debug)]
pub(super) struct Claimant {
    pub(super) client: Fingerprint,
    /// What it may do for as long as it has the place.
    pub(super) may: Rights,
    pub(super) opened: Opened,
    /// Ordered when it is to have the place no longer.
    pub(super) eviction: Eviction,
    /// How its stream gets to it.
    pub(super) route: Route,
}

/// What came of a claim to the place.
#[derive(Debug)]
pub(super) enum Claim<'a> {
    /// It is the claimant's, and no stream is in it.
    Granted(Held<'a>),
    /// Another client has it.
    TakenByAnother,
    /// It was taken from the claimant before it had it, for this reason: a
    /// newer connection of the same client claimed it meanwhile, the user has
    /// opened another window since, or the client may no longer come in.
    Evicted(Refusal),
    /// A stop was requested first.
    Stopped,
}

impl Place {
    /// The client that has the place, and what it may do.
    #[must_use]
    pub fn holder(&self) -> Option<(Fingerprint, Rights)> {
        let state = self.state();
        state.holder.as_ref().map(|h| (h.is.client, h.is.may))
    }

    /// Whether the stream of the client that has the place goes through the
    /// server which introduced the two, at the cost of whoever runs that.
    #[must_use]
    pub fn is_relayed(&self) -> bool {
        let state = self.state();
        state
            .holder
            .as_ref()
            .is_some_and(|h| h.is.route.is_relayed())
    }

    /// Whether a client other than `client` has the place.
    pub(super) fn is_taken_from(&self, client: Fingerprint) -> bool {
        let state = self.state();
        state.holder.as_ref().is_some_and(|h| h.is.client != client)
    }

    /// Claims the place for a new connection, the `claimant`, until its
    /// eviction is ordered. An older one of the same client that has it is told
    /// to end, and this waits until its stream has, however long that takes, or
    /// until `stop` is requested.
    pub(super) fn claim(&self, claimant: Claimant, stop: &StopSignal) -> Claim<'_> {
        let mut state = self.state();
        if let Some(Holder { is: holder, .. }) = &state.holder {
            if holder.client != claimant.client {
                return Claim::TakenByAnother;
            }
            if !holder.opened.gives_way_to(&claimant.opened) {
                return Claim::Evicted(Refusal::Replaced);
            }
            holder.eviction.order(Refusal::Replaced);
            self.changed.notify_all();
        }
        state.claims += 1;
        let claim = state.claims;
        let eviction = claimant.eviction.clone();
        state.holder = Some(Holder {
            is: claimant,
            claim,
        });

        while state.in_use && !stop.is_requested() && eviction.reason().is_none() {
            let waited = self
                .changed
                .wait_timeout(state, StopSignal::CHECK_INTERVAL)
                .unwrap_or_else(PoisonError::into_inner);
            state = waited.0;
        }
        if let Some(why) = eviction.reason() {
            state.holder.take_if(|holder| holder.claim == claim);
            return Claim::Evicted(why);
        }
        if stop.is_requested() {
            state.holder = None;
            return Claim::Stopped;
        }
        state.in_use = true;
        Claim::Granted(Held {
            place: self,
            claim,
            eviction,
        })
    }

    /// Takes the place from its holder if `objection`, asked about the
    /// client and what it may do, has a reason to. The stream ends soon
    /// after.
    pub(super) fn reconsider(
        &self,
        objection: impl FnOnce(Fingerprint, Rights) -> Option<Refusal>,
    ) {
        let holder = {
            let state = self.state();
            let holder = state.holder.as_ref();
            holder.map(|h| (h.is.client, h.is.may, h.is.eviction.clone()))
        };
        // Asked without the lock: it may take a look into a file.
        if let Some((client, may, eviction)) = holder
            && let Some(why) = objection(client, may)
        {
            eviction.order(why);
            self.changed.notify_all();
        }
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
    eviction: Eviction,
}

impl Held<'_> {
    /// Raised when the place is taken away, and this is to be let go of.
    pub(super) fn evicted(&self) -> &StopSignal {
        self.eviction.signal()
    }

    /// Why the place was taken away, if it was.
    pub(super) fn why_evicted(&self) -> Option<Refusal> {
        self.eviction.reason()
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

    /// Claims `place` for a connection that only the place has evicted, of a
    /// window that was just opened.
    fn claim<'a>(
        place: &'a Place,
        client: Fingerprint,
        may: Rights,
        stop: &StopSignal,
    ) -> Claim<'a> {
        let claimant = Claimant {
            client,
            may,
            opened: Opened::said_by(None, Instant::now()),
            eviction: Eviction::default(),
            route: Route::default(),
        };
        place.claim(claimant, stop)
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
        let held = granted(claim(&place, client(1), Rights::Watch, &stop));

        assert_eq!(place.holder(), Some((client(1), Rights::Watch)));
        assert!(place.is_taken_from(client(2)));
        assert!(!place.is_taken_from(client(1)));
        let refused = claim(&place, client(2), Rights::Watch, &stop);
        assert!(matches!(refused, Claim::TakenByAnother), "got {refused:?}");
        assert!(!held.evicted().is_requested(), "it was pushed out");

        drop(held);
        assert_eq!(place.holder(), None);
        assert!(!place.is_taken_from(client(2)));
        granted(claim(&place, client(2), Rights::Watch, &stop));
    }

    #[test]
    fn a_client_that_comes_again_gets_its_place_once_its_older_stream_let_go() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let older = granted(claim(&place, client(1), Rights::Watch, &stop));
        let let_go = AtomicBool::new(false);

        thread::scope(|threads| {
            let newer = threads.spawn(|| {
                let held = granted(claim(&place, client(1), Rights::Watch, &stop));
                let after = let_go.load(Ordering::SeqCst);
                (after, held)
            });
            let told = eventually(|| older.evicted().is_requested());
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
        let oldest = granted(claim(&place, client(1), Rights::Watch, &stop));

        thread::scope(|threads| {
            let older = threads.spawn(|| {
                matches!(
                    claim(&place, client(1), Rights::Watch, &stop),
                    Claim::Evicted(Refusal::Replaced)
                )
            });
            assert!(eventually(|| oldest.evicted().is_requested()));
            let newest = threads.spawn(|| {
                matches!(
                    claim(&place, client(1), Rights::Watch, &stop),
                    Claim::Granted(_)
                )
            });
            // It ends although the place is still in use.
            let gave_way = eventually(|| older.is_finished());
            drop(oldest);

            assert!(gave_way && older.join().unwrap());
            assert!(newest.join().unwrap());
        });
        assert!(!place.is_taken_from(client(2)));
    }

    #[test]
    fn a_window_that_was_opened_before_the_one_that_has_the_place_leaves_it_there() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let newer = granted(claim(&place, client(1), Rights::Watch, &stop));
        let long_ago = Instant::now().checked_sub(Duration::from_secs(5));
        let older = Claimant {
            client: client(1),
            may: Rights::Watch,
            opened: Opened::said_by(None, long_ago.unwrap()),
            eviction: Eviction::default(),
            route: Route::default(),
        };

        let too_late = place.claim(older, &stop);

        assert!(
            matches!(too_late, Claim::Evicted(Refusal::Replaced)),
            "got {too_late:?}"
        );
        assert!(!newer.evicted().is_requested());
        assert!(place.is_taken_from(client(2)));
    }

    #[test]
    fn a_stop_ends_the_wait_for_an_older_stream() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let _held = granted(claim(&place, client(1), Rights::Watch, &stop));
        stop.request();

        let stopped = claim(&place, client(1), Rights::Watch, &stop);

        assert!(matches!(stopped, Claim::Stopped), "got {stopped:?}");
    }

    #[test]
    fn a_place_is_taken_from_a_client_that_is_objected_to_and_from_no_other() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        // Nobody has it, so there is nobody to ask about.
        place.reconsider(|_, _| panic!("asked about nobody"));
        let held = granted(claim(&place, client(1), Rights::Control, &stop));

        place.reconsider(|_, _| None);
        assert!(!held.evicted().is_requested());
        assert_eq!(held.why_evicted(), None);
        place.reconsider(|about, may| {
            assert_eq!((about, may), (client(1), Rights::Control));
            Some(Refusal::Unpaired)
        });

        assert!(held.evicted().is_requested());
        assert_eq!(held.why_evicted(), Some(Refusal::Unpaired));
        drop(held);
        granted(claim(&place, client(2), Rights::Watch, &stop));
    }

    #[test]
    fn a_client_that_is_objected_to_while_it_waits_for_its_place_does_not_get_it() {
        let (place, stop) = (Place::default(), stop_in_the_end());
        let older = granted(claim(&place, client(1), Rights::Watch, &stop));

        thread::scope(|threads| {
            let newer = threads.spawn(|| match claim(&place, client(1), Rights::Watch, &stop) {
                Claim::Evicted(why) => Some(why),
                _ => None,
            });
            assert!(eventually(|| older.evicted().is_requested()));
            place.reconsider(|_, _| Some(Refusal::Unpaired));

            assert_eq!(newer.join().unwrap(), Some(Refusal::Unpaired));
        });
        drop(older);
        assert!(!place.is_taken_from(client(2)));
    }
}
