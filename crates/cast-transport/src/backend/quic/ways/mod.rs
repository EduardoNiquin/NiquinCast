//! One connection that goes on by whichever of two ways works.
//!
//! A client and its host that were told to look for direct paths keep the
//! connection they began with, the first way, for as long as they talk. The
//! messages go by the direct path while there is one. When it dies they go
//! on by the first way, and once another path opens they take that one.
//! Whoever sends and receives messages does not see it, but for the
//! unreliable messages that were lost and, on the side that sends frames,
//! [`was_interrupted`](crate::MessageSender::was_interrupted). See ADR 0065.
//!
//! - Every way is a QUIC connection of its own, on which both ends proved
//!   the same identities, with its own congestion controller, its own losses
//!   and its own numbers of unreliable messages.
//! - Both sides [beat](mod@beat) over every way, and [watch] what the
//!   first brings and the path does not. Either side may give a path up. It
//!   says so in every beat from then on, and the other does the same. A path
//!   that was given up is never taken again: another is looked for.
//! - Reliable messages have [numbers](unconfirmed), the same by every way.
//!   Those the peer has not confirmed go again by the way that is taken
//!   next, and the side that receives leaves out what it has.
//!
//! No task keeps a [`Way`] or the endpoint one runs on: letting go of an
//! endpoint waits for its last packets, which nothing on a runtime may.

mod beat;
mod carrier;
mod search;
mod sender;
mod unconfirmed;
mod watch;

#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc, watch as signal};
use tokio::time::{MissedTickBehavior, interval};

use self::beat::{BEAT_INTERVAL, Beat};
pub(super) use self::search::Search;
use self::sender::WaysSender;
use self::unconfirmed::Unconfirmed;
use self::watch::Watch;
use super::config::RECEIVE_QUEUE_CAPACITY;
use super::datagrams::Datagrams;
use super::direct::Found;
use super::inbox::{End, Event, Inbox};
use super::line::{CLOSE_MOVED, Line, Violation};
use super::link::{self, Aside, Endpoint};
use super::outgoing::Outgoing;
use super::receiver::QuicReceiver;
use crate::{Connection, HangUp, ReceiveLimits, Route, TransportError};

const NO_BEAT: Violation = "the peer sent a malformed beat";
/// Why a connection ended that this side did not close.
const DROPPED: &str = "this side dropped the connection";
const SKIPPED: Violation = "the peer left out a reliable message";

/// The number of the first way. Direct paths count from 1.
const FIRST: u32 = 0;

/// The connection that two begin with, and go back to.
#[derive(Debug)]
pub(super) enum First {
    /// By the address that the client was given.
    Given(quinn::Connection),
    /// Through a relay.
    Relayed(quinn::Connection),
}

/// What all that send, receive and watch over a connection share.
#[derive(Debug)]
pub(super) struct Ways {
    /// Whether the first way goes through a relay.
    begins_by_a_relay: bool,
    /// Says whether messages do now.
    route: Route,
    limits: ReceiveLimits,
    stall_timeout: Duration,
    events: mpsc::Sender<Event>,
    /// How many reliable messages were taken, from all the ways together.
    /// Held while one is handed on, so that they stay in order.
    taken: tokio::sync::Mutex<u64>,
    state: Mutex<State>,
    /// Told whenever the state changes in a way somebody may wait for.
    changed: signal::Sender<()>,
    /// Told when the peer is to have a beat now.
    say_now: Notify,
}

#[derive(Debug)]
struct State {
    /// The first way, until the connection is let go of. It may have ended.
    first: Option<Arc<Way>>,
    /// The direct path in use, if there is one.
    direct: Option<Arc<Way>>,
    watch: Watch,
    /// The last direct path that this side, or its peer, gave up.
    over: u32,
    /// Whether a path was given up since the sender last asked.
    interrupted: bool,
    unconfirmed: Unconfirmed,
    /// How many reliable messages of the peer were taken.
    taken: u64,
    farewell: Farewell,
    /// How the whole connection ended, once it has: in order, or for the
    /// reason given.
    ended: Option<Result<(), String>>,
    /// Whether the receiving half was told that it did.
    end_told: bool,
}

/// How far this side is with closing the connection in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Farewell {
    /// There may be more to send.
    NotYet,
    /// There is nothing more to send.
    Said,
    /// The peer has acknowledged that, and all before it.
    Heard,
}

impl Farewell {
    /// Says that there is nothing more to send, which the peer may have
    /// acknowledged already by another way.
    fn say(&mut self) {
        if *self == Self::NotYet {
            *self = Self::Said;
        }
    }
}

/// One of the ways of a connection.
struct Way {
    number: u32,
    line: Line,
    /// Locked by nobody but the sending half, which waits while it sends.
    datagrams: tokio::sync::Mutex<Datagrams>,
    outgoing: Outgoing,
    /// Whether it has ended, and all that came by it was taken.
    read_out: AtomicBool,
    /// What a direct path runs on. That of the first way is the [`Owner`]'s.
    /// Declared after the connection so that it outlives it on drop.
    endpoint: Option<Aside>,
}

/// Keeps the ways open while a half of the connection is alive.
#[derive(Debug)]
struct Owner {
    ways: Arc<Ways>,
    /// What the first way runs on, and what times every wait.
    endpoint: Arc<Endpoint>,
}

/// Wraps the first connection to a peer, on `endpoint`, in the two halves of
/// a [`Connection`] that may move to a direct path and back. It begins on
/// the one `found` already, if there is one, and others are found by
/// `search`. Returns with it what ends it from outside.
pub(super) fn establish(
    endpoint: &Arc<Endpoint>,
    first: First,
    found: Option<Found>,
    search: Search,
    limits: ReceiveLimits,
    stall_timeout: Duration,
) -> (Connection, Box<dyn HangUp>) {
    let (events, queue) = mpsc::channel(RECEIVE_QUEUE_CAPACITY);
    let runtime = endpoint.runtime.handle();
    let (first, relayed) = match first {
        First::Given(first) => (first, false),
        First::Relayed(first) => (first, true),
    };
    let ways = Ways::beginning_with(
        first.clone(),
        relayed,
        runtime,
        events,
        limits,
        stall_timeout,
    );
    let begins_on_a_path = found.is_some_and(|found| ways.adopt(found));
    endpoint.runtime.spawn(beat(Arc::clone(&ways)));
    endpoint
        .runtime
        .spawn(search.run(Arc::clone(&ways), first, begins_on_a_path));

    if relayed {
        tracing::info!(
            "the connection goes through the server, until a direct path to the other machine opens"
        );
    }

    let route = ways.route.clone();
    let hang_up = Box::new(WaysHangUp(Arc::clone(&ways)));
    let owner = Arc::new(Owner {
        ways,
        endpoint: Arc::clone(endpoint),
    });
    let connection = Connection {
        sender: Box::new(WaysSender::new(Arc::clone(&owner))),
        receiver: Box::new(QuicReceiver::new(owner, Arc::clone(endpoint), queue)),
        route,
    };
    (connection, hang_up)
}

/// Ends a connection by all its ways, and with it the search for others. A
/// path that is found just then is not taken.
struct WaysHangUp(Arc<Ways>);

impl HangUp for WaysHangUp {
    fn hang_up(&self) {
        self.0.finish(Err(DROPPED.to_owned()));
    }
}

// What the ways themselves do.
impl Ways {
    /// Those of a connection that has only the `first`, `relayed` or not,
    /// which `runtime` drives. What comes is left with `events`.
    fn beginning_with(
        first: quinn::Connection,
        relayed: bool,
        runtime: &Handle,
        events: mpsc::Sender<Event>,
        limits: ReceiveLimits,
        stall_timeout: Duration,
    ) -> Arc<Self> {
        let route = Route::default();
        route.set_relayed(relayed);
        let ways = Arc::new(Self {
            begins_by_a_relay: relayed,
            route,
            limits,
            stall_timeout,
            events,
            taken: tokio::sync::Mutex::new(0),
            state: Mutex::new(State {
                first: None,
                direct: None,
                watch: Watch::default(),
                over: 0,
                interrupted: false,
                unconfirmed: Unconfirmed::default(),
                taken: 0,
                farewell: Farewell::NotYet,
                ended: None,
                end_told: false,
            }),
            changed: signal::Sender::new(()),
            say_now: Notify::new(),
        });
        let mut state = ways.state();
        state.first = Some(Arc::new(ways.open(FIRST, first, runtime, None)));
        drop(state);
        ways
    }

    /// Starts to read and to write the way `number`, which is `connection`,
    /// on `runtime`. It keeps the endpoint that it is given.
    ///
    /// Whoever opens a way holds the state until the way is in its place there.
    /// The connection may have ended already, and whoever reads it looks for
    /// the way there to say so: one that is put there later would never end.
    fn open(
        self: &Arc<Self>,
        number: u32,
        connection: quinn::Connection,
        runtime: &Handle,
        endpoint: Option<Aside>,
    ) -> Way {
        let line = Line::of(connection, self.stall_timeout);
        let inbox = Inbox::OneOf(Arc::clone(self), number);
        let (datagrams, outgoing) = link::speak(&line, inbox, self.limits, runtime);
        runtime.spawn(carrier::carry(Arc::clone(self), number, line.clone()));
        Way {
            number,
            line,
            datagrams: tokio::sync::Mutex::new(datagrams),
            outgoing,
            read_out: AtomicBool::new(false),
            endpoint,
        }
    }

    /// Goes on by the direct path that was `found`, from now on, unless the
    /// peer has given it up already or the connection has ended. Returns
    /// whether it does.
    fn adopt(self: &Arc<Self>, found: Found) -> bool {
        let Found {
            number,
            connection,
            endpoint,
        } = found;
        let remote = connection.remote_address();
        let round_trip = connection.rtt();
        let runtime = endpoint.runtime.clone();
        let mut state = self.state();
        let way = self.open(number, connection, &runtime, Some(endpoint));
        if state.ended.is_some() || number <= state.over {
            drop(state);
            way.leave();
            return false;
        }
        let before = state.direct.replace(Arc::new(way));
        state.watch = Watch::default();
        self.route.set_relayed(false);
        drop(state);
        self.tell();
        // A peer that found another path does without the one before it,
        // whether this side had noticed or not.
        if let Some(before) = before {
            before.leave();
        }
        tracing::info!(
            number,
            %remote,
            round_trip_ms = round_trip.as_millis(),
            "the connection goes on by a direct path"
        );
        true
    }

    /// Gives up the direct path `number`, if that is the one in use, for the
    /// reason `why`: what it carried goes on by the first way.
    fn give_up(&self, number: u32, why: &str) {
        let mut state = self.state();
        // A connection that has ended goes on by no way.
        if state.ended.is_some() {
            return;
        }
        let Some(path) = state.direct.take_if(|path| path.number == number) else {
            return;
        };
        state.over = state.over.max(number);
        state.interrupted = true;
        let works = state
            .first
            .as_ref()
            .is_some_and(|first| !first.is_read_out());
        if works {
            self.route.set_relayed(self.begins_by_a_relay);
        } else {
            state.end(Err(why.to_owned()));
        }
        drop(state);
        path.leave();
        self.tell();
        self.say_now.notify_one();
        if works {
            tracing::warn!(
                number,
                why,
                relayed = self.begins_by_a_relay,
                "the direct path stopped working: the connection goes on by the first way"
            );
        }
    }

    /// Waits until `look` finds something in the state.
    async fn until<T>(&self, mut look: impl FnMut(&mut State) -> Option<T>) -> T {
        let mut changes = self.changed.subscribe();
        loop {
            if let Some(found) = look(&mut self.state()) {
                return found;
            }
            // Never fails: the sender of it is in `self`.
            let _ = changes.changed().await;
        }
    }

    /// Wakes whoever waits for the state to change.
    fn tell(&self) {
        self.changed.send_replace(());
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the whole connection as `end` says, unless it has ended, and closes
    /// its ways.
    fn finish(&self, end: Result<(), String>) {
        {
            // At once: a task that hears of the end lets go of its stream, and
            // on a way that is still open that says that all is in order.
            let mut state = self.state();
            state.end(end);
            state.close_what_is_left();
        }
        self.tell();
    }
}

// What the tasks that read tell, by the number of their way.
impl Ways {
    /// Where unreliable messages are left: they need no order, and those of
    /// a way that is no longer in use still count.
    pub(super) const fn events(&self) -> &mpsc::Sender<Event> {
        &self.events
    }

    /// Takes the reliable message `number`, unless it has come already by
    /// another way.
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer that left out one before it: whatever
    /// this side did not confirm comes first by any way.
    pub(super) async fn take(&self, number: u64, message: Vec<u8>) -> Result<(), Violation> {
        let mut taken = self.taken.lock().await;
        if number < *taken {
            return Ok(());
        }
        if number > *taken {
            return Err(SKIPPED);
        }
        // Counted once there is a place for it, and handed on in the same
        // breath: a task that ends while it waits has taken nothing.
        let Ok(place) = self.events.reserve().await else {
            return Ok(());
        };
        *taken += 1;
        self.state().taken = *taken;
        place.send(Event::Message(message, Instant::now()));
        Ok(())
    }

    /// Takes the beat in `bytes`, which came by the way `number`.
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer whose beat is none, or says that it
    /// took what it was never sent.
    pub(super) fn heard(&self, number: u32, bytes: &[u8]) -> Result<(), Violation> {
        let beat = Beat::read(bytes).ok_or(NO_BEAT)?;
        let mut state = self.state();
        let confirmed = state.unconfirmed.confirm(beat.taken)?;
        let gone = state.path_that_is_gone(number, beat);
        // Said in this side's beats too from now on. A path that was found
        // here meanwhile, and that the peer let go of, is not taken.
        state.over = state.over.max(beat.over);
        drop(state);
        if confirmed {
            self.tell();
        }
        if let Some((path, why)) = gone {
            self.give_up(path, why);
        }
        Ok(())
    }

    /// Takes note that the way `number` ended and that all that came by it was
    /// taken. If the whole connection has ended with it, closes the others,
    /// and tells the receiving half once they are read out too: what came by
    /// them came before the end.
    pub(super) async fn ended(&self, number: u32, end: End) {
        self.state().read_out(number);
        match end {
            End::InOrder => self.finish(Ok(())),
            End::Broken(reason) => self.finish(Err(reason)),
            End::Lost(reason) if number == FIRST => self.first_way_ended(reason),
            End::Lost(reason) => self.give_up(number, &reason),
        }
        let told = {
            let mut state = self.state();
            state.close_what_is_left();
            state.end_to_tell()
        };
        if let Some(event) = told {
            // Nobody is listening if the receiver is already gone.
            let _ = self.events.send(event).await;
        }
    }

    /// The first way ended for `reason`: the connection goes on for as long
    /// as the direct path works, if there is one.
    fn first_way_ended(&self, reason: String) {
        let mut state = self.state();
        if state.direct.is_none() {
            state.end(Err(reason));
        } else if state.ended.is_none() {
            tracing::warn!(
                reason,
                "the first way is gone: if the direct path stops working too, the connection ends"
            );
        }
        drop(state);
        self.tell();
    }
}

impl State {
    /// The way by which messages go now, if the connection is held yet.
    fn current(&self) -> Option<&Arc<Way>> {
        self.direct.as_ref().or(self.first.as_ref())
    }

    /// Whether messages go by the way `number` now.
    fn goes_by(&self, number: u32) -> bool {
        self.current().is_some_and(|way| way.number == number)
    }

    /// The direct path that is to be given up by what `beat` says, which
    /// came by the way `number`, and why.
    fn path_that_is_gone(&mut self, number: u32, beat: Beat) -> Option<(u32, &'static str)> {
        let path = self.direct.as_ref()?;
        if beat.over >= path.number {
            return Some((path.number, "the peer gave it up"));
        }
        if number == path.number {
            self.watch.path_brought(beat.number);
        } else if number == FIRST {
            let heard = path.line.heard();
            let dead = self.watch.first_brought(beat.number, heard, Instant::now());
            if dead {
                return Some((path.number, "nothing comes by it any more"));
            }
        }
        None
    }

    fn end(&mut self, end: Result<(), String>) {
        self.ended.get_or_insert(end);
    }

    fn ways(&self) -> impl Iterator<Item = &Arc<Way>> {
        [&self.first, &self.direct].into_iter().flatten()
    }

    /// Takes note that all that came by the way `number` was taken.
    fn read_out(&self, number: u32) {
        for way in self.ways().filter(|way| way.number == number) {
            way.read_out.store(true, Ordering::Relaxed);
        }
    }

    /// Closes the ways of a connection that has ended.
    fn close_what_is_left(&self) {
        let Some(end) = &self.ended else { return };
        for way in self.ways().filter(|way| !way.is_read_out()) {
            match end {
                Ok(()) => way.line.close_in_order(),
                Err(_) => way.line.let_go(),
            }
        }
    }

    /// What the receiving half is to be told of the end of the connection,
    /// if that has come, nothing is left to be read, and it was not told.
    fn end_to_tell(&mut self) -> Option<Event> {
        let end = self.ended.as_ref()?;
        if self.end_told || !self.ways().all(|way| way.is_read_out()) {
            return None;
        }
        let event = match end {
            Ok(()) => Event::Ended,
            Err(reason) => Event::Lost(reason.clone()),
        };
        self.end_told = true;
        Some(event)
    }

    /// The error of whoever sends on a connection that has ended.
    fn error(&self) -> Option<TransportError> {
        let end = self.ended.as_ref()?;
        Some(match end {
            Ok(()) => TransportError::Closed,
            Err(reason) => TransportError::Lost(reason.clone()),
        })
    }
}

impl Way {
    /// Closes a direct path that is not to be used, or no more. The peer goes
    /// on by the first way at once if it can still be told by this one.
    fn leave(&self) {
        let close = &self.line.connection;
        close.close(CLOSE_MOVED, b"the path is given up");
    }

    fn is_read_out(&self) -> bool {
        self.read_out.load(Ordering::Relaxed)
    }

    /// Queues the datagram of a beat, ahead of all that waits.
    fn beat(&self, datagram: Bytes) {
        // One that cannot leave is one that is lost.
        let _ = self.outgoing.prompt(datagram);
    }
}

impl fmt::Debug for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Way")
            .field("number", &self.number)
            .field("line", &self.line)
            .finish_non_exhaustive()
    }
}

impl Drop for Way {
    fn drop(&mut self) {
        self.line.let_go();
    }
}

impl Owner {
    /// Closes every way, and waits until their last packets have left, but
    /// for those of the first, whose endpoint does.
    fn let_go(&self) {
        self.ways.finish(Err(DROPPED.to_owned()));
        let (direct, first) = {
            let mut state = self.ways.state();
            (state.direct.take(), state.first.take())
        };
        for way in [&direct, &first].into_iter().flatten() {
            way.line.let_go();
        }
        if let Some(endpoint) = direct.as_ref().and_then(|way| way.endpoint.as_ref()) {
            endpoint.drain();
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.let_go();
    }
}

/// Says over every way, many times a second, that it works and what this
/// side knows, until the connection ends.
async fn beat(ways: Arc<Ways>) {
    let mut due = interval(BEAT_INTERVAL);
    // A machine that was held up has nothing to catch up on.
    due.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut number = 0;
    loop {
        tokio::select! {
            _ = due.tick() => {}
            () = ways.say_now.notified() => {}
        }
        let state = ways.state();
        if state.ended.is_some() {
            return;
        }
        let beat = Beat {
            number,
            taken: state.taken,
            over: state.over,
        };
        let datagram = Bytes::from(beat.datagram());
        for way in state.ways() {
            way.beat(datagram.clone());
        }
        number = number.wrapping_add(1);
    }
}
