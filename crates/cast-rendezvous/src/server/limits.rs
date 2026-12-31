//! How much of the server one address may have, and all of them together.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cast_core::origin::Origin;
use tokio::time::Instant;

/// Connections there may be at once. Each has the server hold some tens of
/// kilobytes at the most, and a file: a service of systemd may have 1,024.
const MOST_CONNECTIONS: usize = 512;

/// How many of those may be from one address. A home or an office with a few
/// hosts and clients has one.
const MOST_FROM_ONE_ADDRESS: usize = 16;

/// How many connections one address may begin at once, and how often it may
/// begin another after that. Each costs the server the proof of who it is,
/// which is what a flood would be after.
const CONNECTIONS: Often = Often {
    burst: 20,
    pace: Duration::from_secs(3),
};

/// How often one address may ask for a host by a name, whether there is one of
/// that name or not. A user types a name once or twice. So one address guesses
/// the nine digits of a host once in some 28 million times while a code is
/// good. However many addresses somebody has, they share [`RATES`] paces, and
/// guess it once in some seven thousand (ADR 0085).
const NAMES: Often = Often {
    burst: 6,
    pace: Duration::from_secs(10),
};

/// How many paces are kept. Addresses that fall together share one: which
/// those are nobody outside can know.
const RATES: usize = 4_096;

/// The places for connections.
#[derive(Debug, Clone, Default)]
pub(super) struct Places(Arc<Mutex<HashMap<Origin, usize>>>);

impl Places {
    /// Takes a place for somebody from `origin`, if there is one.
    pub(super) fn take(&self, origin: Origin) -> Option<Place> {
        let mut taken = lock(&self.0);
        let own = taken.get(&origin).copied().unwrap_or(0);
        if own >= MOST_FROM_ONE_ADDRESS || taken.values().sum::<usize>() >= MOST_CONNECTIONS {
            return None;
        }
        taken.insert(origin, own + 1);
        Some(Place {
            places: self.clone(),
            origin,
        })
    }
}

/// A place that is taken until this is dropped.
#[derive(Debug)]
pub(super) struct Place {
    places: Places,
    origin: Origin,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut taken = lock(&self.places.0);
        if let Some(own) = taken.get_mut(&self.origin) {
            *own -= 1;
            if *own == 0 {
                taken.remove(&self.origin);
            }
        }
    }
}

/// How often something happens that may happen so many times at once and
/// then once every so often. It is due again when all it was allowed would
/// have happened at that pace.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pace {
    due: Option<Instant>,
}

impl Pace {
    /// Whether it may happen at `now`, which it then has: `burst` times at
    /// once, and then every `pace`.
    pub(super) fn allow(&mut self, now: Instant, burst: u32, pace: Duration) -> bool {
        let due = self.due.map_or(now, |due| due.max(now));
        if due > now + pace * (burst - 1) {
            return false;
        }
        self.due = Some(due + pace);
        true
    }
}

/// How often something may happen: `burst` times at once, and then once every
/// `pace`.
#[derive(Debug, Clone, Copy)]
struct Often {
    burst: u32,
    pace: Duration,
}

/// How often each address does something.
#[derive(Debug)]
pub(super) struct Rates {
    often: Often,
    paces: Mutex<Vec<Pace>>,
    /// Made up anew each time the server starts.
    places: RandomState,
}

impl Rates {
    /// For the connections that they begin.
    pub(super) fn of_connections() -> Self {
        Self::of(CONNECTIONS)
    }

    /// For the names by which they ask for a host.
    pub(super) fn of_names() -> Self {
        Self::of(NAMES)
    }

    fn of(often: Often) -> Self {
        Self {
            often,
            paces: Mutex::new(vec![Pace::default(); RATES]),
            places: RandomState::new(),
        }
    }

    /// Whether somebody from `origin` may do it at `now`, which they then have.
    pub(super) fn allow(&self, origin: Origin, now: Instant) -> bool {
        let mut paces = lock(&self.paces);
        let most = u64::try_from(paces.len()).unwrap_or(u64::MAX);
        let place = usize::try_from(self.places.hash_one(origin) % most).unwrap_or(0);
        paces[place].allow(now, self.often.burst, self.often.pace)
    }
}

/// Every change leaves what is locked consistent, so it is usable even if a
/// task panicked while holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    fn origin(number: u32) -> Origin {
        Origin::of(std::net::Ipv4Addr::from(0xC000_0200 + number).into())
    }

    #[test]
    fn one_address_has_few_places_and_all_have_so_many() {
        let places = Places::default();
        let take = |number| -> Vec<Place> {
            std::iter::from_fn(|| places.take(origin(number)))
                .take(MOST_CONNECTIONS + 1)
                .collect()
        };

        let first = take(0);
        assert_eq!(first.len(), MOST_FROM_ONE_ADDRESS);
        let others: Vec<Place> = (1..200).flat_map(take).collect();
        assert_eq!(first.len() + others.len(), MOST_CONNECTIONS);

        drop(others);
        assert!(places.take(origin(0)).is_none());
        drop(first);
        assert!(places.take(origin(0)).is_some());
        // Nothing is kept of those that have left.
        assert!(lock(&places.0).is_empty());
    }

    #[test]
    fn an_address_that_comes_too_often_has_to_wait_and_others_do_not() {
        let rates = Rates::of_connections();
        let pace = CONNECTIONS.pace;
        let now = Instant::now();
        let at_once = |now| {
            let allowed = std::iter::repeat_with(|| rates.allow(origin(0), now));
            allowed.take(100).filter(|allowed| *allowed).count()
        };

        assert_eq!(at_once(now), 20);
        assert_eq!(at_once(now + pace), 1);
        assert_eq!(at_once(now + pace * 4), 3);
        // Two of these may share a pace with the first. Not all do.
        assert!((1..10).any(|number| rates.allow(origin(number), now)));
        assert_eq!(at_once(now + pace * 1_000), 20);
    }

    #[test]
    fn names_are_tried_far_less_often_than_connections_are_begun() {
        let rates = Rates::of_names();
        let started = Instant::now();

        // As fast as it goes, for as long as a code is good.
        let tried = (0..5 * 60 * 10).filter(|tenths| {
            let now = started + Duration::from_millis(100) * *tenths;
            rates.allow(origin(0), now)
        });

        assert_eq!(tried.count(), 6 + 29);
    }

    #[test]
    fn whoever_has_any_number_of_addresses_tries_no_more_names_than_there_are_paces() {
        let rates = Rates::of_names();
        let now = Instant::now();

        // A network of IPv6 that one can rent has as many as these.
        let networks = (0..=u16::MAX).map(|number| {
            let address = Ipv6Addr::new(0x2001, 0xdb8, 0, number, 0, 0, 0, 1);
            Origin::of(address.into())
        });
        let origins: Vec<_> = networks.collect();
        let mut tried = 0;
        for _ in 0..NAMES.burst {
            tried += origins.iter().filter(|&&it| rates.allow(it, now)).count();
        }

        // Spelled out: the odds in ADR 0085 are worked out from it.
        assert!(tried <= 4_096 * 6, "{tried}");
    }
}
