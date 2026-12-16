//! The clock of a stream, and how a client relates its host's to its own.
//!
//! A host stamps what it sends with readings of its stream clock, which
//! means nothing on another machine. A client asks the host what that clock
//! reads ([`Message::Ping`]). The answer says when the question arrived and
//! when the answer left, so the time the host took is no part of the way;
//! the way there is taken to be as long as the way back. The shorter the
//! round trip, the less that can be off, so of the last few answers the one
//! that travelled fastest is the one believed.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use cast_proto::Message;

/// How long a client waits after an answer before it asks again.
const PING_INTERVAL: Duration = Duration::from_millis(500);

/// How many answers a client remembers. Older ones are forgotten, so that
/// two clocks that drift apart, or a route that changes, are followed.
const REMEMBERED: usize = 16;

/// A clock that counts from a moment fixed when it is made.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StreamClock {
    epoch: Instant,
}

impl StreamClock {
    pub(crate) const fn counting_from(epoch: Instant) -> Self {
        Self { epoch }
    }

    /// What the clock read at `moment`. Before its epoch it reads nothing.
    pub(crate) fn at(self, moment: Instant) -> Duration {
        moment.saturating_duration_since(self.epoch)
    }
}

/// A pong that answers no ping this side is waiting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unasked;

/// What a client has learned of its host's clock.
#[derive(Debug)]
pub(crate) struct ClockSync {
    /// The client's own clock, which its pings are stamped with.
    own: StreamClock,
    /// What the own clock read when the host was last asked, until it
    /// answers.
    asked: Option<Duration>,
    /// When to ask next, once nothing is being waited for.
    due: Instant,
    /// The last answers, oldest first.
    answers: VecDeque<Answer>,
}

/// What one answer of the host says about its clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Answer {
    /// From asking to hearing the answer.
    round_trip: Duration,
    /// How far the host's clock is ahead of the client's, in microseconds.
    /// Negative when it is behind.
    ahead: i128,
}

impl ClockSync {
    /// A client that has asked nothing yet, and whose first question is due
    /// at once. Its own clock counts from `now`.
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self {
            own: StreamClock::counting_from(now),
            asked: None,
            due: now,
            answers: VecDeque::with_capacity(REMEMBERED),
        }
    }

    /// When the host has to be asked next. Never while an answer is being
    /// waited for: the transport delivers every ping and every pong, so the
    /// answer comes for as long as the connection lasts.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.asked.is_none().then_some(self.due)
    }

    /// The ping to send at `now`.
    pub(crate) fn ask(&mut self, now: Instant) -> Message {
        // No finer than a time travels: the answer is known by bringing
        // the same time back.
        let asked = self.own.at(now).as_micros();
        let asked = Duration::from_micros(u64::try_from(asked).unwrap_or(u64::MAX));
        self.asked = Some(asked);
        Message::Ping { asked }
    }

    /// Takes note of a pong that arrived at `now`: the ping stamped `asked`
    /// reached the host when its clock read `heard`, and the host answered
    /// when it read `answered`.
    ///
    /// # Errors
    ///
    /// Returns [`Unasked`] when that ping is not the one this side is
    /// waiting on: a host that keeps to the protocol sends no such pong.
    pub(crate) fn answered(
        &mut self,
        asked: Duration,
        (heard, answered): (Duration, Duration),
        now: Instant,
    ) -> Result<(), Unasked> {
        if self.asked != Some(asked) {
            return Err(Unasked);
        }
        self.asked = None;
        self.due = now + PING_INTERVAL;

        let now = self.own.at(now);
        // What the host took to answer is its own time, not the way's.
        let held = answered.saturating_sub(heard);
        let round_trip = now.saturating_sub(asked).saturating_sub(held);
        // With a way there as long as the way back, the middle of the
        // host's time is the middle of the client's.
        let ahead = (micros(heard) + micros(answered) - micros(asked) - micros(now)) / 2;
        if self.answers.len() == REMEMBERED {
            self.answers.pop_front();
        }
        self.answers.push_back(Answer { round_trip, ahead });
        Ok(())
    }

    /// How long the way to the host and back takes, by the answer that
    /// travelled fastest, once there is one.
    pub(crate) fn round_trip(&self) -> Option<Duration> {
        self.best().map(|answer| answer.round_trip)
    }

    /// How long before `moment` the host's clock read `reading`, once the
    /// two clocks are related.
    ///
    /// What is known of the host's clock is an estimate, so a moment that
    /// by it lies ahead counts as no time ago.
    pub(crate) fn age_at(&self, reading: Duration, moment: Instant) -> Option<Duration> {
        let ahead = self.best()?.ahead;
        let age = micros(self.own.at(moment)) + ahead - micros(reading);
        Some(Duration::from_micros(u64::try_from(age).unwrap_or(0)))
    }

    /// The remembered answer that can be off the least.
    fn best(&self) -> Option<&Answer> {
        self.answers.iter().min_by_key(|answer| answer.round_trip)
    }
}

/// `time` in microseconds, in a type with room for differences.
fn micros(time: Duration) -> i128 {
    i128::try_from(time.as_micros()).unwrap_or(i128::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// One exchange of ping and pong, as the way and the host make it.
    #[derive(Clone, Copy)]
    struct Exchange {
        /// How long the ping takes to reach the host.
        there: Duration,
        /// How long the host takes to answer.
        held: Duration,
        /// How long the pong takes to return.
        back: Duration,
    }

    /// An exchange that takes `each_way` there and as long back, with a
    /// host that answers at once.
    fn even(each_way: Duration) -> Exchange {
        Exchange {
            there: each_way,
            held: Duration::ZERO,
            back: each_way,
        }
    }

    /// A client whose host's clock is `ahead` of its own.
    struct Pair {
        start: Instant,
        sync: ClockSync,
        ahead: Duration,
    }

    impl Pair {
        fn with_the_host_ahead_by(ahead: Duration) -> Self {
            let start = Instant::now();
            Self {
                start,
                sync: ClockSync::starting_at(start),
                ahead,
            }
        }

        /// Asks at `at` on the client's clock, and hears the answer.
        fn exchange(&mut self, at: Duration, exchange: Exchange) {
            let Message::Ping { asked } = self.sync.ask(self.start + at) else {
                panic!("a client asks with a ping");
            };
            let heard = self.ahead + at + exchange.there;
            let answered = heard + exchange.held;
            let now = self.start + at + exchange.there + exchange.held + exchange.back;
            self.sync.answered(asked, (heard, answered), now).unwrap();
        }

        /// How old the host's reading `reading` is at `at` on the client's
        /// clock.
        fn age(&self, reading: Duration, at: Duration) -> Option<Duration> {
            self.sync.age_at(reading, self.start + at)
        }
    }

    #[test]
    fn a_clock_reads_the_time_since_its_epoch_and_nothing_before_it() {
        let epoch = Instant::now();
        let clock = StreamClock::counting_from(epoch + 5 * MS);

        assert_eq!(clock.at(epoch + 8 * MS), 3 * MS);
        assert_eq!(clock.at(epoch), Duration::ZERO);
    }

    #[test]
    fn nothing_is_known_of_the_hosts_clock_before_it_answers() {
        let pair = Pair::with_the_host_ahead_by(Duration::from_secs(7));

        assert_eq!(pair.sync.round_trip(), None);
        assert_eq!(pair.age(Duration::from_secs(7), MS), None);
    }

    #[test]
    fn an_answer_that_took_as_long_each_way_relates_the_clocks_exactly() {
        let mut pair = Pair::with_the_host_ahead_by(Duration::from_secs(7));

        pair.exchange(10 * MS, even(20 * MS));

        assert_eq!(pair.sync.round_trip(), Some(40 * MS));
        // What the host stamped at its 7.100 s happened at 100 ms here.
        let stamped = Duration::from_secs(7) + 100 * MS;
        assert_eq!(pair.age(stamped, 130 * MS), Some(30 * MS));
    }

    #[test]
    fn the_time_a_host_takes_to_answer_is_no_part_of_the_way() {
        let mut pair = Pair::with_the_host_ahead_by(Duration::from_secs(7));
        let slow_to_answer = Exchange {
            there: 20 * MS,
            held: 300 * MS,
            back: 20 * MS,
        };

        pair.exchange(10 * MS, slow_to_answer);

        assert_eq!(pair.sync.round_trip(), Some(40 * MS));
        let stamped = Duration::from_secs(7) + 100 * MS;
        assert_eq!(pair.age(stamped, 130 * MS), Some(30 * MS));
    }

    #[test]
    fn a_host_whose_clock_is_behind_is_related_just_the_same() {
        let start = Instant::now();
        // The client asks an hour into its own time, of a host whose clock
        // has only just started.
        let mut sync = ClockSync::starting_at(start);
        let hour = Duration::from_secs(3600);
        let Message::Ping { asked } = sync.ask(start + hour) else {
            panic!("a client asks with a ping");
        };

        let heard = 10 * MS;
        sync.answered(asked, (heard, heard), start + hour + 20 * MS)
            .unwrap();

        // The host read 10 ms halfway through, so 4 ms is 6 ms before.
        assert_eq!(sync.age_at(4 * MS, start + hour + 10 * MS), Some(6 * MS));
    }

    #[test]
    fn a_host_that_says_it_answered_before_it_heard_took_no_time() {
        let start = Instant::now();
        let mut sync = ClockSync::starting_at(start);
        let Message::Ping { asked } = sync.ask(start) else {
            panic!("a client asks with a ping");
        };

        sync.answered(asked, (50 * MS, 10 * MS), start + 40 * MS)
            .unwrap();

        assert_eq!(sync.round_trip(), Some(40 * MS));
    }

    #[test]
    fn the_answer_that_travelled_fastest_is_the_one_believed() {
        let mut pair = Pair::with_the_host_ahead_by(Duration::ZERO);
        // The way there was far longer than the way back: by this answer
        // alone the host's clock would seem 40 ms ahead, and its readings
        // that much older.
        let uneven = Exchange {
            there: 90 * MS,
            held: Duration::ZERO,
            back: 10 * MS,
        };
        pair.exchange(Duration::ZERO, uneven);
        assert_eq!(pair.age(200 * MS, 200 * MS), Some(40 * MS));

        pair.exchange(300 * MS, even(10 * MS));

        assert_eq!(pair.sync.round_trip(), Some(20 * MS));
        assert_eq!(pair.age(400 * MS, 400 * MS), Some(Duration::ZERO));
        // A later answer that is worse changes nothing.
        let worse = Exchange {
            there: 10 * MS,
            held: Duration::ZERO,
            back: 70 * MS,
        };
        pair.exchange(900 * MS, worse);
        assert_eq!(pair.age(400 * MS, 400 * MS), Some(Duration::ZERO));
    }

    #[test]
    fn old_answers_are_forgotten_so_that_a_change_is_followed() {
        let mut pair = Pair::with_the_host_ahead_by(Duration::ZERO);
        pair.exchange(Duration::ZERO, even(5 * MS));

        // The way to the host gets longer and stays so.
        for turn in 1..=u32::try_from(REMEMBERED).unwrap() {
            pair.exchange(turn * 600 * MS, even(30 * MS));
        }

        assert_eq!(pair.sync.round_trip(), Some(60 * MS));
    }

    #[test]
    fn a_moment_that_seems_to_lie_ahead_is_no_time_ago() {
        let mut pair = Pair::with_the_host_ahead_by(Duration::ZERO);
        pair.exchange(Duration::ZERO, even(10 * MS));

        assert_eq!(pair.age(500 * MS, 100 * MS), Some(Duration::ZERO));
    }

    #[test]
    fn the_host_is_asked_at_once_and_then_a_while_after_each_answer() {
        let start = Instant::now();
        let mut sync = ClockSync::starting_at(start);
        assert_eq!(sync.due(), Some(start));

        let Message::Ping { asked } = sync.ask(start) else {
            panic!("a client asks with a ping");
        };
        assert_eq!(sync.due(), None, "it asked again before the answer");

        let heard = start + 30 * MS;
        sync.answered(asked, (Duration::ZERO, Duration::ZERO), heard)
            .unwrap();
        assert_eq!(sync.due(), Some(heard + PING_INTERVAL));
    }

    #[test]
    fn a_ping_is_stamped_no_finer_than_it_travels() {
        let start = Instant::now();
        let mut sync = ClockSync::starting_at(start);

        let ping = sync.ask(start + Duration::from_nanos(1_234_567));

        let asked = Duration::from_micros(1_234);
        assert_eq!(ping, Message::Ping { asked });
        // What comes back through the wire is what was sent.
        assert_eq!(Message::decode(&ping.encode()), Ok(ping));
        let none = (Duration::ZERO, Duration::ZERO);
        sync.answered(asked, none, start + 2 * MS).unwrap();
    }

    #[test]
    fn a_pong_that_answers_nothing_is_not_taken() {
        let start = Instant::now();
        let none = (Duration::ZERO, Duration::ZERO);
        let mut sync = ClockSync::starting_at(start);
        assert_eq!(sync.answered(Duration::ZERO, none, start), Err(Unasked));

        let Message::Ping { asked } = sync.ask(start + MS) else {
            panic!("a client asks with a ping");
        };
        let another = sync.answered(asked + MS, none, start + 2 * MS);
        assert_eq!(another, Err(Unasked));
        // The ping it did send is still waited for.
        assert_eq!(sync.due(), None);
        assert_eq!(sync.round_trip(), None);

        sync.answered(asked, none, start + 3 * MS).unwrap();
        assert_eq!(sync.answered(asked, none, start + 4 * MS), Err(Unasked));
    }

    #[test]
    fn the_time_between_pings_is_the_one_the_protocol_document_gives() {
        assert_eq!(PING_INTERVAL, Duration::from_millis(500));
    }
}
