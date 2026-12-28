//! When packets came, against when their sound was captured: what says how
//! long sound has to be held for the next ones to come in time.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::micros;

/// How many packets are remembered: those of 10 seconds.
const REMEMBERED: usize = 1_000;

/// How many of those may come later than sound is held for. Each is a guess
/// of 10 ms, and holding all sound longer for the sake of three in ten
/// seconds would be the worse bargain.
const LEFT_BEHIND: usize = 3;

/// Until this many packets have come, sound is held for [`UNTIL_KNOWN`]
/// at least: the first few say little of those to come.
const ENOUGH: usize = 100;
const UNTIL_KNOWN: i64 = 20_000;

/// Once this many have come, the first [`ENOUGH`] are forgotten: a stream
/// begins with a decoder that opens and a connection that finds out what it
/// carries, and its first second is late as none after it.
const BEGUN: usize = 2 * ENOUGH;

/// Held beyond what the packets call for: a packet that came just in time
/// has to be taken off the network too.
const MARGIN: i64 = 2_000;

/// The most that sound is held for. A network worse than this is left to
/// break the sound: heard later still, it would no longer belong to the
/// picture.
const HELD_AT_MOST: i64 = 100_000;

/// A packet this much off from the others was not delayed: a clock was set
/// or a machine slept, and what is remembered means nothing any more.
const OTHER_CLOCK: i64 = 1_000_000;

/// After a pause this long the clocks of the two machines may have come
/// apart by more than packets are delayed.
const LONG_PAUSE: Duration = Duration::from_secs(60);

/// How the packets of late have come.
///
/// The clocks of the two machines have nothing to do with each other. What
/// a packet took is known up to a constant, the same for all, so the
/// quickest one stands for a way without delay and the others are measured
/// against it. All times are in microseconds.
#[derive(Debug)]
pub(super) struct Arrivals {
    /// What moments are counted from: the first arrival.
    began: Option<Instant>,
    latest: Option<Instant>,
    /// Arrival less capture of the newest packets, each on its own clock.
    transits: VecDeque<i64>,
    /// Whether the first of them are the first of all.
    beginning: bool,
    /// The least of them.
    quickest: i64,
    /// What sound is held for.
    hold: i64,
}

impl Arrivals {
    pub(super) fn new() -> Self {
        Self {
            began: None,
            latest: None,
            transits: VecDeque::with_capacity(REMEMBERED),
            beginning: true,
            quickest: 0,
            hold: UNTIL_KNOWN,
        }
    }

    /// Takes note of a packet whose sound was captured at `pts`.
    pub(super) fn record(&mut self, pts: Duration, arrived: Instant) {
        let transit = self.transit(pts, arrived);
        let paused = self
            .latest
            .is_some_and(|latest| arrived.saturating_duration_since(latest) > LONG_PAUSE);
        if paused || transit.saturating_sub(self.quickest).saturating_abs() > OTHER_CLOCK {
            self.transits.clear();
        }
        self.latest = Some(arrived);

        if self.beginning && self.transits.len() == BEGUN {
            self.transits.drain(..ENOUGH);
            self.beginning = false;
        }
        if self.transits.len() == REMEMBERED {
            self.transits.pop_front();
        }
        self.transits.push_back(transit);

        let mut sorted: Vec<i64> = self.transits.iter().copied().collect();
        self.quickest = sorted.iter().copied().min().unwrap_or(transit);
        // Until there are packets enough to leave some behind, none is.
        let left_behind = if sorted.len() < ENOUGH {
            0
        } else {
            LEFT_BEHIND
        };
        let rank = sorted.len() - 1 - left_behind;
        let (_, slowest, _) = sorted.select_nth_unstable(rank);
        let called_for = slowest
            .saturating_sub(self.quickest)
            .saturating_add(MARGIN)
            .min(HELD_AT_MOST);
        self.hold = if self.transits.len() < ENOUGH {
            called_for.max(UNTIL_KNOWN)
        } else {
            called_for
        };
    }

    /// How long sound is to be held, from when the quickest packet would
    /// have brought it until it is played.
    pub(super) fn hold(&self) -> i64 {
        self.hold
    }

    /// How long ago the quickest packet would have brought, at `now`, the
    /// sound captured at `pts`.
    pub(super) fn held(&self, pts: Duration, now: Instant) -> i64 {
        let Some(began) = self.began else {
            return 0;
        };
        micros(now.saturating_duration_since(began))
            .saturating_sub(micros(pts))
            .saturating_sub(self.quickest)
    }

    fn transit(&mut self, pts: Duration, arrived: Instant) -> i64 {
        let began = *self.began.get_or_insert(arrived);
        micros(arrived.saturating_duration_since(began)).saturating_sub(micros(pts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(10);

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// Records packets `numbers`, each `delay` after its capture.
    fn record(
        arrivals: &mut Arrivals,
        start: Instant,
        numbers: std::ops::Range<u32>,
        delay: impl Fn(u32) -> Duration,
    ) {
        for number in numbers {
            let pts = FRAME * number;
            arrivals.record(pts, start + pts + delay(number));
        }
    }

    #[test]
    fn packets_that_all_take_as_long_are_held_for_the_margin_alone() {
        let mut arrivals = Arrivals::new();
        let start = Instant::now();

        record(&mut arrivals, start, 0..200, |_| ms(70));

        assert_eq!(arrivals.hold(), MARGIN);
        // The last one was held for nothing when it came.
        let last = FRAME * 199;
        assert_eq!(arrivals.held(last, start + last + ms(70)), 0);
        assert_eq!(arrivals.held(last, start + last + ms(75)), 5_000);
    }

    #[test]
    fn what_came_late_in_the_first_second_is_soon_forgotten() {
        let mut arrivals = Arrivals::new();
        let start = Instant::now();
        let late_at_first = |number| ms(if number < 20 { 60 } else { 5 });

        record(&mut arrivals, start, 0..200, late_at_first);
        assert_eq!(arrivals.hold(), 55_000 + MARGIN);
        record(&mut arrivals, start, 200..201, late_at_first);
        assert_eq!(arrivals.hold(), MARGIN);

        // What comes late from then on is remembered as long as ever.
        let late_again = |number| ms(if number < 220 { 60 } else { 5 });
        record(&mut arrivals, start, 201..1_100, late_again);
        assert_eq!(arrivals.hold(), 55_000 + MARGIN);
    }

    #[test]
    fn sound_is_held_with_care_until_enough_packets_have_come() {
        let mut arrivals = Arrivals::new();
        let start = Instant::now();

        record(&mut arrivals, start, 0..99, |_| ms(0));
        assert_eq!(arrivals.hold(), UNTIL_KNOWN);

        record(&mut arrivals, start, 99..100, |_| ms(0));
        assert_eq!(arrivals.hold(), MARGIN);
    }

    #[test]
    fn sound_is_held_for_what_all_but_three_packets_took() {
        let mut arrivals = Arrivals::new();
        let start = Instant::now();

        record(&mut arrivals, start, 0..500, |number| match number {
            100 | 200 | 300 => ms(90),
            _ if number % 7 == 0 => ms(12),
            _ => ms(0),
        });
        assert_eq!(arrivals.hold(), 12_000 + MARGIN);

        record(&mut arrivals, start, 500..501, |_| ms(80));
        assert_eq!(arrivals.hold(), 80_000 + MARGIN);
    }

    #[test]
    fn a_delay_is_forgotten_after_ten_seconds() {
        let mut arrivals = Arrivals::new();
        let start = Instant::now();

        record(&mut arrivals, start, 0..200, |number| {
            ms(if number % 2 == 0 { 30 } else { 0 })
        });
        assert_eq!(arrivals.hold(), 30_000 + MARGIN);

        record(&mut arrivals, start, 200..1_200, |_| ms(0));
        assert_eq!(arrivals.hold(), MARGIN);
    }

    #[test]
    fn sound_is_never_held_longer_than_the_most() {
        let mut arrivals = Arrivals::new();

        record(&mut arrivals, Instant::now(), 0..200, |number| {
            ms(if number % 2 == 0 { 900 } else { 0 })
        });

        assert_eq!(arrivals.hold(), HELD_AT_MOST);
    }

    #[test]
    fn a_clock_that_was_set_leaves_nothing_of_what_was_known() {
        let mut arrivals = Arrivals::new();
        let start = Instant::now();
        record(&mut arrivals, start, 0..200, |_| ms(0));

        let pts = FRAME * 200;
        arrivals.record(pts, start + pts + ms(5_000));

        assert_eq!(arrivals.held(pts, start + pts + ms(5_000)), 0);
        assert_eq!(arrivals.hold(), UNTIL_KNOWN);
    }

    #[test]
    fn clocks_may_have_come_apart_in_a_long_pause() {
        let mut arrivals = Arrivals::new();
        let start = Instant::now();
        record(&mut arrivals, start, 0..200, |_| ms(0));

        // Two minutes later the clock of the host is 6 ms behind.
        let pts = ms(120_000);
        arrivals.record(pts, start + pts + ms(6));

        assert_eq!(arrivals.held(pts, start + pts + ms(6)), 0);
    }

    #[test]
    fn a_timestamp_from_nowhere_does_no_harm() {
        let mut arrivals = Arrivals::new();
        let now = Instant::now();

        arrivals.record(Duration::MAX, now);
        arrivals.record(Duration::ZERO, now);
        arrivals.record(Duration::MAX, now);

        assert!(arrivals.hold() <= HELD_AT_MOST);
        let _ = arrivals.held(Duration::MAX, now);
        let _ = arrivals.held(Duration::ZERO, now);
    }
}
