//! Which hosts are there, and who is asking for them.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use cast_core::origin::Origin;
use cast_identity::Fingerprint;
use tokio::sync::mpsc;

use crate::message::Message;
use crate::relay::Pass;

/// Messages that wait to leave for a host. One that takes nothing any more
/// has those lost that come beyond.
const TO_A_HOST: usize = 64;

/// The same for a client, which has one visit.
const TO_A_CLIENT: usize = 32;

/// How many clients may ask for one host at once, or talk to it.
const MOST_VISITS: usize = 32;

/// How many of those may be from one address, so that nobody who has heard
/// the name of a host keeps all others from it with one machine.
const MOST_FROM_ONE_ADDRESS: usize = 4;

/// Bytes that a pipe carries each way: some times what two machines say to
/// open a path, and nothing to stream by.
pub(super) const MOST_BYTES: usize = 16 * 1024;

/// The hosts that are there. What one entry holds goes with the connection
/// it is about.
#[derive(Debug, Default)]
pub(super) struct Register(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    hosts: HashMap<[u8; 32], Host>,
    /// Numbers the connections of hosts, by which each is told from the one
    /// that took its place.
    next_host: u64,
}

#[derive(Debug)]
struct Host {
    number: u64,
    say: mpsc::Sender<Message>,
    visits: HashMap<u32, Visit>,
    next_visit: u32,
}

#[derive(Debug)]
struct Visit {
    client: Fingerprint,
    origin: Origin,
    say: mpsc::Sender<ToClient>,
    is_answered: bool,
    /// What the pipe carries yet, each way.
    from_the_host: usize,
    from_the_client: usize,
}

/// What a client is told of its visit. That it is over is told by the end of
/// the queue.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ToClient {
    /// By the pipe.
    Answered,
    /// By the relay, for which this is its pass.
    Relay(Pass),
    Words(Vec<u8>),
}

impl Register {
    /// How many hosts are there.
    pub(super) fn hosts(&self) -> usize {
        self.state().hosts.len()
    }

    /// Enters the host that proved `who`, until what is returned is dropped,
    /// with the queue of what there is to say to it. That ends when the same
    /// host connects again: the newer connection counts, since the older one
    /// may be dead and nobody know it yet.
    pub(super) fn enter(&self, who: Fingerprint) -> (Entered<'_>, mpsc::Receiver<Message>) {
        let (say, queue) = mpsc::channel(TO_A_HOST);
        let mut state = self.state();
        let number = state.next_host;
        state.next_host += 1;
        let host = Host {
            number,
            say,
            visits: HashMap::new(),
            next_visit: 0,
        };
        state.hosts.insert(*who.as_bytes(), host);
        let entered = Entered {
            register: self,
            who: *who.as_bytes(),
            number,
        };
        (entered, queue)
    }

    /// Tells `host` that `client`, which is from `origin`, asks for it.
    /// Returns nothing if the host is not there or cannot be told, which is
    /// for nobody else to know.
    pub(super) fn ask(
        &self,
        host: Fingerprint,
        client: Fingerprint,
        origin: Origin,
    ) -> Option<(Asking<'_>, mpsc::Receiver<ToClient>)> {
        let who = *host.as_bytes();
        let mut state = self.state();
        let host = state.hosts.get_mut(&who)?;
        let alike = host.visits.values().filter(|visit| visit.origin == origin);
        if host.visits.len() >= MOST_VISITS || alike.count() >= MOST_FROM_ONE_ADDRESS {
            return None;
        }
        let visit = host.next_visit;
        host.say.try_send(Message::Asked(visit, client)).ok()?;
        host.next_visit = visit.wrapping_add(1);
        let (say, queue) = mpsc::channel(TO_A_CLIENT);
        host.visits.insert(
            visit,
            Visit {
                client,
                origin,
                say,
                is_answered: false,
                from_the_host: MOST_BYTES,
                from_the_client: MOST_BYTES,
            },
        );
        let asking = Asking {
            register: self,
            who,
            number: host.number,
            visit,
        };
        Some((asking, queue))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a task panicked while holding it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// The host `who`, if it is there by its connection `number`.
    fn host(&mut self, who: &[u8; 32], number: u64) -> Option<&mut Host> {
        self.hosts.get_mut(who).filter(|host| host.number == number)
    }
}

/// A host that is there until this is dropped.
#[derive(Debug)]
pub(super) struct Entered<'a> {
    register: &'a Register,
    who: [u8; 32],
    number: u64,
}

impl Entered<'_> {
    /// Takes note that the host answered `visit`. Unless `relay` has passes
    /// for the host and this client, their pipe is open from now on. Tells
    /// both which of the two it is. Returns whether anything came of it: the client may have left.
    pub(super) fn answer(
        &self,
        visit: u32,
        relay: impl FnOnce(Fingerprint) -> Option<[Pass; 2]>,
    ) -> bool {
        let mut state = self.register.state();
        let Some(host) = state.host(&self.who, self.number) else {
            return false;
        };
        let Some(open) = host.visits.get_mut(&visit) else {
            return false;
        };
        if std::mem::replace(&mut open.is_answered, true) {
            return false;
        }
        let (to_client, to_host) = match relay(open.client) {
            Some([of_the_host, of_the_client]) => (
                ToClient::Relay(of_the_client),
                Message::Relay(visit, of_the_host),
            ),
            None => (ToClient::Answered, Message::Answer(visit)),
        };
        open.say.try_send(to_client).is_ok() && host.say.try_send(to_host).is_ok()
    }

    /// Hands `words` of the host to the client of `visit`. The visit is over
    /// if it takes them no more, or the pipe has carried its share.
    pub(super) fn say(&self, visit: u32, words: Vec<u8>) {
        let mut state = self.register.state();
        let Some(host) = state.host(&self.who, self.number) else {
            return;
        };
        let Some(open) = host.visits.get_mut(&visit) else {
            return;
        };
        let is_carried = open.is_answered
            && spend(&mut open.from_the_host, words.len())
            && open.say.try_send(ToClient::Words(words)).is_ok();
        if !is_carried {
            host.visits.remove(&visit);
            let _ = host.say.try_send(Message::Over(visit));
        }
    }

    /// Ends `visit`, which the host is done with.
    pub(super) fn end(&self, visit: u32) {
        if let Some(host) = self.register.state().host(&self.who, self.number) {
            host.visits.remove(&visit);
        }
    }
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        let mut state = self.register.state();
        if state.host(&self.who, self.number).is_some() {
            state.hosts.remove(&self.who);
        }
    }
}

/// A client that asks for a host, or talks to it, until this is dropped.
#[derive(Debug)]
pub(super) struct Asking<'a> {
    register: &'a Register,
    who: [u8; 32],
    /// The connection of the host that it asked.
    number: u64,
    visit: u32,
}

impl Asking<'_> {
    /// Hands `words` of the client to the host. Returns whether the pipe
    /// goes on.
    pub(super) fn say(&self, words: Vec<u8>) -> bool {
        let mut state = self.register.state();
        let Some(host) = state.host(&self.who, self.number) else {
            return false;
        };
        let Some(visit) = host.visits.get_mut(&self.visit) else {
            return false;
        };
        visit.is_answered
            && spend(&mut visit.from_the_client, words.len())
            && host.say.try_send(Message::Words(self.visit, words)).is_ok()
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut state = self.register.state();
        if let Some(host) = state.host(&self.who, self.number)
            && host.visits.remove(&self.visit).is_some()
        {
            // If it cannot be told it finds out by the silence.
            let _ = host.say.try_send(Message::Over(self.visit));
        }
    }
}

/// Takes `bytes` off what is `left`, if that much is.
fn spend(left: &mut usize, bytes: usize) -> bool {
    match left.checked_sub(bytes) {
        Some(rest) => {
            *left = rest;
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests;
