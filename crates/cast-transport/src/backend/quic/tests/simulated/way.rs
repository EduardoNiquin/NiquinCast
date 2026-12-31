//! One way of a simulated path.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

use super::chance::{below, spell_at};

/// How long the delay of a path stays the same before it varies: packets of
/// one burst take about as long as each other, as they do over a radio.
const STEADY_FOR: Duration = Duration::from_millis(20);

/// The headers of IP and UDP, which hold a link as well.
const HEADERS: u64 = 28;

/// Carries packets one after another, each for as long as its size takes, and
/// gives them out in the order they came.
#[derive(Debug)]
pub(super) struct Way {
    /// Bytes a second.
    pub(super) rate: u64,
    /// When it carries fewer, and how many then.
    pub(super) slow: (Vec<Range<Instant>>, u64),
    /// When it carries nothing at all.
    pub(super) still: Vec<Range<Instant>>,
    pub(super) delay: Duration,
    /// What a packet may take beyond the delay. Most take little of it.
    pub(super) jitter: Duration,
    /// Bytes that may wait for the link. What finds no room is dropped.
    pub(super) queue: u64,
    pub(super) started: Instant,
    /// When the link has carried all it was given.
    pub(super) free_at: Instant,
    /// The packets on their way, and when each arrives.
    pub(super) arriving: VecDeque<(Instant, Vec<u8>)>,
}

impl Way {
    /// Takes `packet` at `now`.
    pub(super) fn take(&mut self, now: Instant, packet: &[u8]) {
        // What comes to a path that stands still waits for it to go on, in
        // the same queue.
        let goes_on = |at| spell_at(&self.still, at).map_or(at, |spell| spell.end);
        let now = goes_on(now);
        let start = goes_on(self.free_at.max(now));
        let rate = match spell_at(&self.slow.0, start) {
            Some(_) => self.slow.1.min(self.rate),
            None => self.rate,
        };
        let len = u64::try_from(packet.len()).unwrap() + HEADERS;
        let airtime = |bytes: u64| Duration::from_nanos(bytes * 1_000_000_000 / rate);
        if start > now && start + airtime(len) > now + airtime(self.queue) {
            return;
        }
        self.free_at = start + airtime(len);
        let place = (self.free_at - self.started).as_nanos() / STEADY_FOR.as_nanos();
        let share = below(1_000, u64::try_from(place).unwrap());
        let extra = self.jitter * u32::try_from(share.pow(3) / 1_000_000).unwrap() / 1_000;
        let due = self.free_at + self.delay + extra;
        let last = self.arriving.back().map_or(due, |(at, _)| *at);
        self.arriving.push_back((due.max(last), packet.to_vec()));
    }

    /// The next packet, if it has arrived by `now`.
    pub(super) fn arrived(&mut self, now: Instant) -> Option<Vec<u8>> {
        self.arriving
            .pop_front_if(|(at, _)| *at <= now)
            .map(|(_, packet)| packet)
    }
}
