//! Where clients wait between connecting and being accepted.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use tokio::sync::Notify;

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
/// It has a fixed number of places. A client is given one when it arrives,
/// before anything is spent on it, and frees it when it is accepted, when
/// it leaves, or when its connection attempt fails.
#[derive(Debug)]
pub(super) struct WaitingRoom {
    places: usize,
    state: Mutex<State>,
    /// Told whenever a client is seated.
    seated: Notify,
}

#[derive(Debug)]
struct State {
    /// Connected clients, in the order they arrived.
    waiting: VecDeque<Client>,
    /// Places held for clients that are still connecting.
    held: usize,
    /// Cleared when the listener is gone: nobody waits or arrives any more.
    open: bool,
}

impl WaitingRoom {
    pub(super) fn with_places(places: usize) -> Arc<Self> {
        Arc::new(Self {
            places,
            state: Mutex::new(State {
                waiting: VecDeque::new(),
                held: 0,
                open: true,
            }),
            seated: Notify::new(),
        })
    }

    /// Holds a place for a client that is about to connect, if one is free.
    pub(super) fn hold_a_place(self: &Arc<Self>) -> Option<Place> {
        // A client that left no longer needs its place.
        self.forget_the_gone();
        let mut state = self.state();
        if !state.open || state.waiting.len() + state.held >= self.places {
            return None;
        }
        state.held += 1;
        Some(Place {
            room: Arc::clone(self),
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
        for client in &turned_away {
            client.turn_away();
        }
    }

    fn first_present(&self) -> Option<Client> {
        // A client that left while it waited is not worth a session.
        self.forget_the_gone();
        self.state().waiting.pop_front()
    }

    fn forget_the_gone(&self) {
        let gone: VecDeque<Client> = {
            let mut state = self.state();
            let waiting = std::mem::take(&mut state.waiting);
            let (present, gone) = waiting.into_iter().partition(Client::is_present);
            state.waiting = present;
            gone
        };
        // One that had found a direct path leaves its endpoint to be shut
        // down, which blocks, and this may run where nothing should.
        if gone.iter().any(|client| client.moves.is_some()) {
            thread::spawn(move || drop(gone));
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A place held for a client while it connects. Dropping it frees the place.
pub(super) struct Place {
    room: Arc<WaitingRoom>,
}

impl Place {
    /// Seats `client`, now connected, in the place that was held for it.
    pub(super) fn seat(self, client: Client) {
        {
            let mut state = self.room.state();
            if state.open {
                state.waiting.push_back(client);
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
        state.held = state.held.saturating_sub(1);
    }
}
