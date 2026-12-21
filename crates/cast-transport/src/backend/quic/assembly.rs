//! Puts unreliable messages together from the datagrams they arrive in.
//!
//! A message is handed on as soon as as many of its fragments have arrived
//! as it has data fragments, whichever they are. One that cannot complete
//! is given up: when nothing of it has arrived for a while, when too many
//! others are being put together, or when what is held for them all would
//! be too much. What a peer can make this side hold stays bounded, whatever
//! it sends.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use bytes::Bytes;

use super::code::{self, Shape};
use super::fragment::{HEADER_LEN, Header};
use super::link::Violation;
use crate::ReceiveLimits;

pub(super) const OVERSIZED: Violation = "the peer sent a message over the size limit";
pub(super) const MALFORMED: Violation = "the peer sent a datagram that is no fragment of a message";
pub(super) const DISAGREEING: Violation = "the peer sent fragments of one message that disagree";

/// Messages that may be put together at once. Those of a healthy stream
/// complete one after another, as they were sent; the others wait to be
/// given up, a few round trips' worth.
pub(super) const MOST_PARTIAL: usize = 64;

/// How many of the last messages are remembered as done, so that what
/// arrives of them later, as parity they no longer needed, is not taken
/// for a new message.
const REMEMBERED: usize = 1_024;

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

/// A message of which some fragments have arrived.
#[derive(Debug)]
struct Partial {
    number: u32,
    shape: Shape,
    /// The payloads that arrived, with their places.
    fragments: Vec<(usize, Bytes)>,
    /// One bit for each place, set once its fragment has arrived.
    arrived: Vec<u64>,
    /// When it is given up unless more of it arrives.
    deadline: Instant,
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

    /// Takes a datagram that arrived at `now`, and returns the message it
    /// completes, if it does. A message nothing more of which arrives for
    /// `patience` is given up.
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer that sent what no sender of this
    /// mapping sends, or a message over the limit.
    pub(super) fn take(
        &mut self,
        datagram: &Bytes,
        now: Instant,
        patience: Duration,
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
        if self.newest.is_none_or(|newest| is_before(newest, number)) {
            self.newest = Some(number);
        }

        let known = self
            .partial
            .iter()
            .position(|partial| partial.number == number);
        let place = if let Some(place) = known {
            place
        } else {
            if self.partial.len() >= MOST_PARTIAL {
                self.give_up_oldest();
            }
            self.partial.push_back(Partial {
                number,
                shape,
                fragments: Vec::new(),
                arrived: vec![0; shape.total().div_ceil(64)],
                deadline: now,
            });
            self.partial.len() - 1
        };
        let partial = &mut self.partial[place];
        if partial.shape != shape {
            return Err(DISAGREEING);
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
        partial.deadline = now + patience;
        self.held += payload.len();

        if partial.fragments.len() == shape.data {
            let partial = self
                .partial
                .remove(place)
                .expect("the message being put together is in the list");
            self.forget(&partial);
            let message = code::rebuild(shape, &partial.fragments, self.limits.tailroom);
            return message.map(Some).ok_or(MALFORMED);
        }

        // Older messages make room for the newest one, which is the one
        // whose fragments are arriving now.
        while self.held > self.budget && self.partial.len() > 1 {
            self.give_up_oldest();
        }
        Ok(None)
    }

    /// Gives up every message nothing of which has arrived for the
    /// patience it was given, by `now`.
    pub(super) fn give_up_stale(&mut self, now: Instant) {
        while let Some(stale) = self
            .partial
            .iter()
            .position(|partial| partial.deadline <= now)
        {
            let partial = self
                .partial
                .remove(stale)
                .expect("a stale message is in the list");
            self.forget(&partial);
        }
    }

    /// When the next message is to be given up, if any is being put
    /// together.
    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.partial.iter().map(|partial| partial.deadline).min()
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

    fn give_up_oldest(&mut self) {
        if let Some(oldest) = self.partial.pop_front() {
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

/// Whether the message numbered `earlier` was sent before `later`, with
/// numbers that start again from 0 after the largest.
fn is_before(earlier: u32, later: u32) -> bool {
    let ahead = later.wrapping_sub(earlier);
    ahead != 0 && ahead < 1 << 31
}

#[cfg(test)]
mod tests;
