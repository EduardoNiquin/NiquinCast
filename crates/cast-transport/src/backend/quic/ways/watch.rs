//! Tells a direct path that died from one that is slow, loses much, or has a
//! peer at its end that is held up.
//!
//! Silence alone does not. A peer that stops for half a second is silent, and
//! so is a network at home that does, whichever way the packets take from
//! there. But every beat leaves by both ways at once, so what the first
//! connection still brings says what the direct path should have brought:
//! while it brings beat after beat, and the path nothing at all, it is the
//! path. Where neither brings anything there is nothing to go on by either.
//!
//! After such a silence of both the path may stay silent for longer than the
//! network was. QUIC has filled it with what nobody acknowledged, and sends
//! nothing by it but a probe now and then, twice as long after each. It is
//! given up then as any other: the first connection, which was all but idle,
//! goes on at once, and another path is found as soon.
//!
//! A path that loses much still brings something, and any packet of the peer
//! counts. Those that others send in its name do not.

use std::time::{Duration, Instant};

/// How many beats the first connection has to bring that the path did not,
/// with nothing else heard over the path meanwhile, for the path to be dead:
/// a quarter of a second of them (ADR 0065).
pub(super) const MISSED: u32 = 5;

/// Beats that come closer together than this count as one: they were held up
/// together, on the way or on this machine, which may have yet to look at
/// what the path brought in that time.
const TOGETHER: Duration = Duration::from_millis(20);

/// What has been heard by each way since a direct path was taken.
#[derive(Debug, Default)]
pub(super) struct Watch {
    /// The newest beat the first connection brought.
    by_first: Option<u32>,
    /// The newest beat that is known to have been sent before the last that
    /// was heard over the path.
    by_path: Option<u32>,
    /// How much the peer had said over the path when last looked at.
    heard: u64,
    /// The beats the first connection brought since the path last brought
    /// anything, and when the last that counts did.
    missed: u32,
    counted: Option<Instant>,
}

impl Watch {
    /// Takes note that the path brought the beat numbered `beat`.
    pub(super) fn path_brought(&mut self, beat: u32) {
        self.by_path = self.by_path.max(Some(beat));
    }

    /// Takes note that the first connection brought the beat numbered `beat`
    /// at `now`, when the peer had said as much over the path as `heard` counts.
    /// Returns whether the path is dead.
    pub(super) fn first_brought(&mut self, beat: u32, heard: u64, now: Instant) -> bool {
        if heard == self.heard {
            let apart = |counted: Instant| now.saturating_duration_since(counted) >= TOGETHER;
            if self.counted.is_none_or(apart) {
                self.missed += 1;
                self.counted = Some(now);
            }
        } else {
            self.heard = heard;
            self.missed = 0;
            self.counted = Some(now);
            // The path is the shorter way: what it brought since the beat
            // before this one came was sent after that one was.
            self.by_path = self.by_path.max(self.by_first);
        }
        self.by_first = self.by_first.max(Some(beat));
        // Beats that were on the longer way when the peer fell silent come
        // after the last word over the path, and say nothing of it.
        let ahead = match (self.by_first, self.by_path) {
            (Some(first), Some(path)) => first.saturating_sub(path),
            _ => self.missed,
        };
        self.missed >= MISSED && ahead >= MISSED
    }
}

#[cfg(test)]
mod tests {
    use super::super::beat::BEAT_INTERVAL;
    use super::*;

    /// A direct path and a first connection that takes `longer`, watched
    /// from one end.
    struct Paths {
        watch: Watch,
        start: Instant,
        packets: u64,
        longer: Duration,
    }

    impl Paths {
        fn with_a_first_connection_longer_by(longer: Duration) -> Self {
            Self {
                watch: Watch::default(),
                start: Instant::now(),
                packets: 0,
                longer,
            }
        }

        /// Plays 100 beats of a peer that sends each when `leaves` says,
        /// counted from the start, of which those the path loses are the
        /// ones `path_loses` says. Returns when the path was taken for dead.
        fn dead_at(
            &mut self,
            leaves: impl Fn(u32) -> Duration,
            path_loses: impl Fn(u32) -> bool,
        ) -> Option<Duration> {
            let mut arrivals: Vec<(Duration, bool, u32)> = (0..100)
                .flat_map(|beat| {
                    let sent = leaves(beat);
                    [(sent, true, beat), (sent + self.longer, false, beat)]
                })
                .filter(|&(_, by_path, beat)| !(by_path && path_loses(beat)))
                .collect();
            arrivals.sort_unstable();
            for (at, by_path, beat) in arrivals {
                if by_path {
                    self.packets += 1;
                    self.watch.path_brought(beat);
                } else if self
                    .watch
                    .first_brought(beat, self.packets, self.start + at)
                {
                    return Some(at);
                }
            }
            None
        }
    }

    const LONGER: [Duration; 3] = [
        Duration::from_millis(1),
        Duration::from_millis(30),
        Duration::from_millis(400),
    ];

    #[test]
    fn a_path_that_works_is_never_dead() {
        for longer in LONGER {
            let mut paths = Paths::with_a_first_connection_longer_by(longer);

            assert_eq!(paths.dead_at(|beat| beat * BEAT_INTERVAL, |_| false), None);
        }
    }

    #[test]
    fn a_path_that_stops_is_dead_once_the_first_connection_brought_what_it_did_not() {
        for longer in LONGER {
            let mut paths = Paths::with_a_first_connection_longer_by(longer);

            let dead = paths.dead_at(|beat| beat * BEAT_INTERVAL, |beat| beat >= 50);

            // Beats 50 to 54, or one more for a beat that came by the first
            // connection right after the last that came by the path.
            let fifth = 54 * BEAT_INTERVAL + longer;
            let dead = dead.expect("the path was never taken for dead");
            assert!(
                (fifth..=fifth + BEAT_INTERVAL).contains(&dead),
                "{dead:?} of {fifth:?}, {longer:?} longer"
            );
        }
    }

    #[test]
    fn a_peer_that_is_held_up_is_not_a_path_that_died() {
        let held_up = |beat: u32| {
            let pause = if beat >= 50 { 2_000 } else { 0 };
            beat * BEAT_INTERVAL + Duration::from_millis(pause)
        };

        for longer in LONGER {
            let mut paths = Paths::with_a_first_connection_longer_by(longer);

            assert_eq!(paths.dead_at(held_up, |_| false), None, "{longer:?}");
        }
    }

    #[test]
    fn a_path_that_loses_nearly_everything_is_not_dead_while_it_brings_something() {
        for longer in LONGER {
            let mut paths = Paths::with_a_first_connection_longer_by(longer);

            let dead = paths.dead_at(|beat| beat * BEAT_INTERVAL, |beat| beat % 4 != 0);

            assert_eq!(dead, None, "{longer:?}");
        }
    }

    #[test]
    fn packets_other_than_beats_show_that_the_path_works() {
        let mut watch = Watch::default();
        let start = Instant::now();

        for beat in 0..100 {
            let now = start + beat * BEAT_INTERVAL;
            assert!(!watch.first_brought(beat, u64::from(beat / 3), now));
        }
    }

    #[test]
    fn beats_that_come_all_at_once_do_not_make_a_path_dead() {
        // This machine was held up, and looks at the first connection first.
        let mut watch = Watch::default();
        let start = Instant::now();
        assert!(!watch.first_brought(0, 1, start));

        let later = start + Duration::from_secs(1);
        for beat in 1..20 {
            assert!(!watch.first_brought(beat, 1, later));
        }

        watch.path_brought(19);
        assert!(!watch.first_brought(20, 20, later + BEAT_INTERVAL));
    }
}
