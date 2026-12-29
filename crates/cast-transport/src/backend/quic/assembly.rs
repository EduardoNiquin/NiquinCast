//! Puts unreliable messages together from the datagrams they arrive in,
//! and asks for what is missing.
//!
//! A message is handed on as soon as as many of its fragments have arrived
//! as it has data fragments, whichever they are. One that cannot complete
//! from what came is asked for again: once a later message has begun to
//! arrive, or its own last fragment did, and the path has had a moment to
//! deliver what it reordered; or once nothing of it has come for a round
//! trip. A message of which nothing came at all is known by its number,
//! when a later one arrives. After a few requests a message is given up,
//! but not one that was only held up, and goes on arriving.
//! Too many messages at once, or too much held for them, gives up the
//! oldest first. What a peer can make this side hold stays bounded,
//! whatever it sends.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use bytes::Bytes;

use super::code::{self, Shape};
use super::fragment::{HEADER_LEN, Header, MOST_ASKED, Request};
use super::line::Violation;
use crate::ReceiveLimits;

pub(super) const OVERSIZED: Violation = "the peer sent a message over the size limit";
pub(super) const MALFORMED: Violation = "the peer sent a datagram that is no fragment of a message";
pub(super) const DISAGREEING: Violation = "the peer sent fragments of one message that disagree";

/// Messages that may be put together at once. Those of a healthy stream
/// complete one after another, as they were sent; the others wait for
/// what was asked for, a few round trips' worth.
pub(super) const MOST_PARTIAL: usize = 64;

/// How many times a message is asked for before it is given up.
pub(super) const MOST_REQUESTS: u8 = 5;

/// How many of the last messages are remembered as done, so that what
/// arrives of them later, as parity they no longer needed, is not taken
/// for a new message.
const REMEMBERED: usize = 1_024;

/// How long a receiver waits before it asks for a message.
#[derive(Debug, Clone, Copy)]
pub(super) struct Timing {
    /// Once it is known that what is missing was sent: what the path is
    /// given to deliver what it reordered.
    pub(super) reorder: Duration,
    /// Once nothing more of a message has come, and between two requests
    /// for it: a round trip, the time a peer may wait before it
    /// acknowledges, and the same for reordering.
    pub(super) retry: Duration,
}

/// Messages being put together, and what is remembered of those done.
#[derive(Debug)]
pub(super) struct Assembly {
    limits: ReceiveLimits,
    /// Oldest first.
    partial: VecDeque<Partial>,
    /// Bytes of the fragments they hold.
    held: usize,
    /// The most that may be held.
    budget: usize,
    /// The number of the newest message heard of.
    newest: Option<u32>,
    /// Messages completed or given up, the last first.
    done: VecDeque<u32>,
    done_set: HashSet<u32>,
}

/// A message of which some fragments have arrived, or none yet.
#[derive(Debug)]
struct Partial {
    number: u32,
    /// How it is cut, once a fragment of it has said so.
    shape: Option<Shape>,
    /// The payloads that arrived, with their places.
    fragments: Vec<(usize, Bytes)>,
    /// One bit for each place, set once its fragment has arrived.
    arrived: Vec<u64>,
    /// Whether what it lacks was sent already: a later message, or its own
    /// last fragment, has arrived.
    known_short: bool,
    /// When it is asked for next, or given up once it has been asked for
    /// [`MOST_REQUESTS`] times.
    due: Instant,
    /// How many times it was asked for, since something new of it came if
    /// what it lacks may not have been sent yet.
    requests: u8,
    /// When it was first known to lack fragments that were sent.
    short_since: Option<Instant>,
}

impl Assembly {
    /// Puts together messages within `limits`.
    pub(super) fn new(limits: ReceiveLimits) -> Self {
        Self {
            limits,
            partial: VecDeque::new(),
            held: 0,
            // An incomplete message holds less than its length: room for
            // two of the largest, one that completes and one that waits.
            budget: limits.unreliable.saturating_mul(2),
            newest: None,
            done: VecDeque::new(),
            done_set: HashSet::new(),
        }
    }

    /// The limits the messages are put together within.
    pub(super) fn limits(&self) -> ReceiveLimits {
        self.limits
    }

    /// Takes a datagram that arrived at `now`, and returns the message it
    /// completes, if it does.
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer that sent what no sender of this
    /// mapping sends, or a message over the limit.
    pub(super) fn take(
        &mut self,
        datagram: &Bytes,
        now: Instant,
        timing: Timing,
    ) -> Result<Option<Vec<u8>>, Violation> {
        // A side that accepts no unreliable message takes no fragment of
        // one either.
        if self.limits.unreliable == 0 {
            return Err(OVERSIZED);
        }
        let (header, payload) = Header::read(datagram).ok_or(MALFORMED)?;
        let shape = Shape::of(header, payload.len()).ok_or(MALFORMED)?;
        if shape.len > self.limits.unreliable {
            return Err(OVERSIZED);
        }

        let number = header.message;
        if self.is_done(number) {
            return Ok(None);
        }
        self.heard_of(number, now, timing);

        let place = self.place_of(number, now, timing);
        let partial = &mut self.partial[place];
        if *partial.shape.get_or_insert(shape) != shape {
            return Err(DISAGREEING);
        }
        if partial.arrived.is_empty() {
            partial.arrived = vec![0; shape.total().div_ceil(64)];
        }
        // A message of which something comes is still being sent, for all
        // that is known: it is asked for once nothing more of it comes.
        if !partial.known_short {
            partial.due = now + timing.retry;
        }
        let index = usize::from(header.index);
        let (word, bit) = (index / 64, 1 << (index % 64));
        if partial.arrived[word] & bit != 0 {
            return Ok(None);
        }
        partial.arrived[word] |= bit;
        partial
            .fragments
            .push((index, datagram.slice(HEADER_LEN..)));
        self.held += payload.len();

        if partial.fragments.len() == shape.data {
            let partial = self
                .partial
                .remove(place)
                .expect("the message being put together is in the list");
            self.forget(&partial);
            if partial.requests > 0 {
                let waited = partial
                    .short_since
                    .map(|since| now.saturating_duration_since(since).as_millis());
                tracing::debug!(
                    number,
                    requests = partial.requests,
                    waited_ms = waited,
                    "a message was put together from what was sent again"
                );
            }
            let message = code::rebuild(shape, &partial.fragments, self.limits.tailroom);
            return message.map(Some).ok_or(MALFORMED);
        }
        // One that was asked for in a pause and goes on arriving was held
        // up, not lost: its requests start again from none, so that it is
        // not given up for the pauses of a path it takes long to cross.
        if !partial.known_short {
            partial.requests = 0;
        }
        if index + 1 == shape.total() {
            partial.short(now, timing);
        }

        // Older messages make room for the newest one, which is the one
        // whose fragments are arriving now.
        while self.held > self.budget && self.partial.len() > 1 {
            self.give_up_oldest();
        }
        Ok(None)
    }

    /// Asks for the messages that are due to be asked for at `now`, and
    /// gives up those asked for often enough. Returns the requests.
    pub(super) fn tick(&mut self, now: Instant, timing: Timing) -> Vec<Request> {
        let mut requests = Vec::new();
        let mut index = 0;
        while let Some(partial) = self.partial.get_mut(index) {
            if partial.due > now {
                index += 1;
            } else if partial.requests < MOST_REQUESTS {
                requests.push(partial.request());
                partial.requests += 1;
                partial.due = now + timing.retry;
                index += 1;
            } else {
                let given_up = self
                    .partial
                    .remove(index)
                    .expect("the message being looked at is in the list");
                tracing::debug!(
                    number = given_up.number,
                    requests = given_up.requests,
                    "a message was given up after its requests"
                );
                self.forget(&given_up);
            }
        }
        requests
    }

    /// When the next message is to be asked for or given up, if any is
    /// being put together.
    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.partial.iter().map(|partial| partial.due).min()
    }

    /// Bytes held for messages that are not complete yet.
    #[cfg(test)]
    pub(super) fn held(&self) -> usize {
        self.held
    }

    /// Messages that are not complete yet.
    #[cfg(test)]
    pub(super) fn partial(&self) -> usize {
        self.partial.len()
    }

    /// Takes note that a fragment of message `number` came at `now`. Every
    /// message before it was sent whole: those that are still short of
    /// fragments are known to be, and those of which nothing came are
    /// waited for as such.
    fn heard_of(&mut self, number: u32, now: Instant, timing: Timing) {
        for partial in &mut self.partial {
            if is_before(partial.number, number) {
                partial.short(now, timing);
            }
        }
        // Numbers start from 0 on every connection.
        let previous = self.newest.unwrap_or(u32::MAX);
        if !is_before(previous, number) {
            return;
        }
        self.newest = Some(number);
        // The nearest ones, if a peer skipped far ahead.
        let skipped = number.wrapping_sub(previous) - 1;
        let first = number.wrapping_sub(skipped.min(u32::try_from(MOST_PARTIAL).unwrap_or(0)));
        let mut missing = first;
        while missing != number {
            if !self.is_done(missing) && !self.partial.iter().any(|p| p.number == missing) {
                if self.partial.len() >= MOST_PARTIAL {
                    self.give_up_oldest();
                }
                let mut partial = Partial::new(missing, now, timing);
                partial.short(now, timing);
                self.partial.push_back(partial);
            }
            missing = missing.wrapping_add(1);
        }
    }

    /// Where message `number` is in the list, put there if it was not.
    fn place_of(&mut self, number: u32, now: Instant, timing: Timing) -> usize {
        if let Some(place) = self.partial.iter().position(|p| p.number == number) {
            return place;
        }
        if self.partial.len() >= MOST_PARTIAL {
            self.give_up_oldest();
        }
        self.partial.push_back(Partial::new(number, now, timing));
        self.partial.len() - 1
    }

    fn give_up_oldest(&mut self) {
        if let Some(oldest) = self.partial.pop_front() {
            tracing::debug!(
                number = oldest.number,
                "a message was given up to make room"
            );
            self.forget(&oldest);
        }
    }

    /// Frees what `partial` held, and remembers it as done.
    fn forget(&mut self, partial: &Partial) {
        let held: usize = partial
            .fragments
            .iter()
            .map(|(_, payload)| payload.len())
            .sum();
        self.held -= held;
        if self.done.len() >= REMEMBERED
            && let Some(forgotten) = self.done.pop_back()
        {
            self.done_set.remove(&forgotten);
        }
        self.done.push_front(partial.number);
        self.done_set.insert(partial.number);
    }

    /// Whether the message `number` is done, or so much older than the
    /// newest that it would be.
    fn is_done(&self, number: u32) -> bool {
        let too_old = self.newest.is_some_and(|newest| {
            let behind = newest.wrapping_sub(number);
            is_before(number, newest) && behind > u32::try_from(REMEMBERED).unwrap_or(u32::MAX)
        });
        too_old || self.done_set.contains(&number)
    }
}

impl Partial {
    fn new(number: u32, now: Instant, timing: Timing) -> Self {
        Self {
            number,
            shape: None,
            fragments: Vec::new(),
            arrived: Vec::new(),
            known_short: false,
            due: now + timing.retry,
            requests: 0,
            short_since: None,
        }
    }

    /// Takes note at `now` that what the message lacks was sent: it is
    /// asked for once the path has had a moment to deliver it. One that was
    /// asked for already waits for what was asked for.
    fn short(&mut self, now: Instant, timing: Timing) {
        self.short_since.get_or_insert(now);
        if !self.known_short {
            self.known_short = true;
            if self.requests == 0 {
                self.due = self.due.min(now + timing.reorder);
            }
        }
    }

    /// What to ask for: as many of the fragments it lacks as it needs, as
    /// many again for each time it was asked for already, since what was
    /// sent again was lost too, the data first; or
    /// every fragment of data, if it is not known how it is cut.
    fn request(&self) -> Request {
        let Some(shape) = self.shape else {
            return Request {
                message: self.number,
                places: Vec::new(),
            };
        };
        let lacking = shape.data - self.fragments.len();
        let needed = lacking * (1 + usize::from(self.requests));
        let places = (0..shape.total())
            .filter(|&place| self.arrived[place / 64] & (1 << (place % 64)) == 0)
            .take(needed.min(MOST_ASKED))
            .map(|place| u16::try_from(place).expect("a shape numbers its fragments in 16 bits"))
            .collect();
        Request {
            message: self.number,
            places,
        }
    }
}

/// Whether the message numbered `earlier` was sent before `later`, with
/// numbers that start again from 0 after the largest.
fn is_before(earlier: u32, later: u32) -> bool {
    let ahead = later.wrapping_sub(earlier);
    ahead != 0 && ahead < 1 << 31
}

#[cfg(test)]
mod tests;
