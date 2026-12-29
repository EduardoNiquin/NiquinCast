//! Where clients wait between connecting and being accepted.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use tokio::sync::Notify;

use super::config::WAITING_FROM_ONE_ADDRESS;
use super::direct::Found;
use super::line::CLOSE_ABORTED;
use super::ways::Search;

/// What a client is told when the listener it waited for is gone.
const NOBODY_LISTENS: &[u8] = b"the host stopped listening";

/// A client that has connected.
#[derive(Debug)]
pub(super) struct Client {
    pub(super) connection: quinn::Connection,
    /// What it takes for the connection to go on by direct paths, if both
    /// ends look for them.
    pub(super) moves: Option<Moves>,
}

/// How the connection to a client moves to direct paths.
#[derive(Debug)]
pub(super) struct Moves {
    pub(super) search: Search,
    /// The path that was found already, if one was.
    pub(super) found: Option<Found>,
}

impl From<quinn::Connection> for Client {
    fn from(connection: quinn::Connection) -> Self {
        Self {
            connection,
            moves: None,
        }
    }
}

impl Client {
    fn is_present(&self) -> bool {
        self.connection.close_reason().is_none()
    }

    fn turn_away(&self) {
        self.connection.close(CLOSE_ABORTED, NOBODY_LISTENS);
    }
}

/// The clients a listener has admitted and not accepted yet.
///
/// It has a fixed number of places, and few of them for one address. A
/// client is given one when it arrives, before anything is spent on it, and
/// frees it when it is accepted, when it leaves, or when its connection
/// attempt fails.
#[derive(Debug)]
pub(super) struct WaitingRoom {
    places: usize,
    state: Mutex<State>,
    /// Told whenever a client is seated.
    seated: Notify,
}

#[derive(Debug)]
struct State {
    /// Connected clients, in the order they arrived, and where each is from.
    waiting: VecDeque<(Origin, Client)>,
    /// Where the clients are from that a place is held for while they
    /// connect.
    held: Vec<Origin>,
    /// Cleared when the listener is gone: nobody waits or arrives any more.
    open: bool,
}

impl WaitingRoom {
    pub(super) fn with_places(places: usize) -> Arc<Self> {
        Arc::new(Self {
            places,
            state: Mutex::new(State {
                waiting: VecDeque::new(),
                held: Vec::new(),
                open: true,
            }),
            seated: Notify::new(),
        })
    }

    /// Holds a place for a client that is about to connect from `address`,
    /// if one is free for it.
    pub(super) fn hold_a_place(self: &Arc<Self>, address: IpAddr) -> Option<Place> {
        // A client that left no longer needs its place.
        self.forget_the_gone();
        let mut state = self.state();
        let origin = Origin::of(address);
        let taken = state.waiting.len() + state.held.len();
        if !state.open || taken >= self.places || state.taken_by(origin) >= WAITING_FROM_ONE_ADDRESS
        {
            return None;
        }
        state.held.push(origin);
        Some(Place {
            room: Arc::clone(self),
            origin,
        })
    }

    /// Waits for a client and takes it from the room: the one that has
    /// waited longest among those still connected.
    pub(super) async fn next(&self) -> Client {
        loop {
            if let Some(client) = self.first_present() {
                return client;
            }
            // A client seated since the room was looked at is not missed:
            // the notification waits for whoever asks next.
            self.seated.notified().await;
        }
    }

    /// Turns away the clients that wait, and from now on every client that
    /// arrives.
    pub(super) fn close(&self) {
        let turned_away = {
            let mut state = self.state();
            state.open = false;
            std::mem::take(&mut state.waiting)
        };
        for (_, client) in &turned_away {
            client.turn_away();
        }
    }

    fn first_present(&self) -> Option<Client> {
        // A client that left while it waited is not worth a session.
        self.forget_the_gone();
        self.state().waiting.pop_front().map(|(_, client)| client)
    }

    fn forget_the_gone(&self) {
        let gone: VecDeque<_> = {
            let mut state = self.state();
            let waiting = std::mem::take(&mut state.waiting);
            let (present, gone) = waiting
                .into_iter()
                .partition(|(_, client)| client.is_present());
            state.waiting = present;
            gone
        };
        // One that had found a direct path leaves its endpoint to be shut
        // down, which blocks, and this may run where nothing should.
        if gone.iter().any(|(_, client)| client.moves.is_some()) {
            thread::spawn(move || drop(gone));
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// How many places clients from `origin` have.
    fn taken_by(&self, origin: Origin) -> usize {
        let waiting = self.waiting.iter().map(|(origin, _)| origin);
        waiting.chain(&self.held).filter(|&o| *o == origin).count()
    }
}

/// Where a client is from, as far as its address says who shares a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Origin(IpAddr);

impl Origin {
    /// One machine has all the addresses of its network of IPv6 for itself:
    /// those that begin with the same 64 bits are one.
    fn of(address: IpAddr) -> Self {
        Self(match address.to_canonical() {
            IpAddr::V6(address) => {
                let network = address.to_bits() >> 64 << 64;
                Ipv6Addr::from_bits(network).into()
            }
            address @ IpAddr::V4(_) => address,
        })
    }
}

/// A place held for a client while it connects. Dropping it frees the place.
pub(super) struct Place {
    room: Arc<WaitingRoom>,
    origin: Origin,
}

impl Place {
    /// Seats `client`, now connected, in the place that was held for it.
    pub(super) fn seat(self, client: Client) {
        {
            let mut state = self.room.state();
            if state.open {
                state.waiting.push_back((self.origin, client));
            } else {
                client.turn_away();
            }
        }
        self.room.seated.notify_one();
        // The place stops being held as `self` is dropped, and is taken by
        // the client that now waits.
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut state = self.room.state();
        let held = state.held.iter().position(|origin| *origin == self.origin);
        if let Some(held) = held {
            state.held.swap_remove(held);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Holds as many places as `address` is given, up to ten.
    fn places_for(room: &Arc<WaitingRoom>, address: &str) -> Vec<Place> {
        let address = address.parse().unwrap();
        (0..10).map_while(|_| room.hold_a_place(address)).collect()
    }

    #[test]
    fn one_address_gets_few_places_and_leaves_the_others_to_the_rest() {
        let room = WaitingRoom::with_places(10);

        let first = places_for(&room, "192.0.2.1");
        let second = places_for(&room, "192.0.2.2");
        let third = places_for(&room, "192.0.2.3");

        assert_eq!([first.len(), second.len(), third.len()], [4, 4, 2]);
        drop(first);
        assert_eq!(places_for(&room, "192.0.2.1").len(), 4);
    }

    #[test]
    fn the_addresses_of_one_machine_are_one() {
        let room = WaitingRoom::with_places(100);

        let _held = places_for(&room, "2001:db8:0:1::1");
        assert!(places_for(&room, "2001:db8:0:1:ffff::2").is_empty());
        assert_eq!(places_for(&room, "2001:db8:0:2::1").len(), 4);

        let _held = places_for(&room, "192.0.2.1");
        assert!(places_for(&room, "::ffff:192.0.2.1").is_empty());
    }
}
