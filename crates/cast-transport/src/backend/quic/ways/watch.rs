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
//! After such a silence of both the path is given as long again. QUIC, which
//! has filled the path with what nobody acknowledged, sends nothing by it but
//! a probe now and then, and waits twice as long for each: the path is silent
//! for up to as long as it was cut after it works again.
//!
//! A path that loses much still brings something, and any packet counts.

use std::time::{Duration, Instant};

use super::beat::BEAT_INTERVAL;

/// How many beats the first connection has to bring that the path did not,
/// with nothing else heard over the path meanwhile, for the path to be dead:
/// a quarter of a second of them (ADR 0065).
pub(super) const MISSED: u32 = 5;

/// Beats that come closer together than this count as one: they were held up
/// together, on the way or on this machine, which may have yet to look at
/// what the path brought in that time.
const TOGETHER: Duration = Duration::from_millis(20);

/// A silence of the first connection longer than this is one of both ways:
/// more than its beats vary by.
const SILENCE: Duration = Duration::from_millis(150);

/// What has been heard by each way since a direct path was taken.
#[derive(Debug, Default)]
pub(super) struct Watch {
    /// The newest beat the first connection brought.
    by_first: Option<u32>,
    /// The newest beat that is known to have been sent before the last that
    /// was heard over the path.
    by_path: Option<u32>,
    /// The packets the path had brought when last looked at.
    packets: u64,
    /// The beats the first connection brought since the path last brought
    /// anything, and when the last that counts did.
    missed: u32,
    counted: Option<Instant>,
    /// The beats the path may miss beyond [`MISSED`], because both ways were
    /// silent, until it brings something.
    excused: u32,
}

impl Watch {
    /// Takes note that the path brought the beat numbered `beat`.
    pub(super) fn path_brought(&mut self, beat: u32) {
        self.by_path = self.by_path.max(Some(beat));
    }

    /// Takes note that the first connection brought the beat numbered `beat`
    /// at `now`, when the path had brought `packets` in all. Returns whether
    /// the path is dead.
    pub(super) fn first_brought(&mut self, beat: u32, packets: u64, now: Instant) -> bool {
        let since = self.counted.map_or(Duration::MAX, |counted| {
            now.saturating_duration_since(counted)
        });
        if packets == self.packets {
            if since >= TOGETHER {
                self.missed += 1;
                self.counted = Some(now);
            }
            if self.by_first.is_some() && since > SILENCE {
                let beats = since.as_millis() / BEAT_INTERVAL.as_millis();
                self.excused += u32::try_from(beats).unwrap_or(u32::MAX);
            }
        } else {
            self.packets = packets;
            self.missed = 0;
            self.excused = 0;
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
        self.missed >= MISSED.saturating_add(self.excused) && ahead >= MISSED
    }
}

#[cfg(test)]
mod tests {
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

    /// When a path is taken for dead that brings nothing after the 50th beat,
    /// counted from the moment the first connection, silent since then too,
    /// brings beats again a second later.
    fn dead_after_a_second_of_silence(path_brings_again: Option<Duration>) -> Option<Duration> {
        let mut watch = Watch::default();
        let start = Instant::now();
        for beat in 0..50 {
            assert!(!watch.first_brought(beat, u64::from(beat) + 1, start + beat * BEAT_INTERVAL));
        }
        let again = start + 50 * BEAT_INTERVAL + Duration::from_secs(1);
        (0..100).find_map(|beat| {
            let after = beat * BEAT_INTERVAL;
            let brings = path_brings_again.is_some_and(|from| after >= from);
            let packets = 50 + if brings { u64::from(beat) } else { 0 };
            watch
                .first_brought(70 + beat, packets, again + after)
                .then_some(after)
        })
    }

    #[test]
    fn a_path_that_is_silent_for_as_long_again_as_both_were_is_not_dead() {
        let brings_again = Duration::from_millis(950);

        assert_eq!(dead_after_a_second_of_silence(Some(brings_again)), None);
    }

    #[test]
    fn a_path_that_does_not_come_back_with_the_first_connection_is_dead_after_that() {
        let dead = dead_after_a_second_of_silence(None).expect("it was never taken for dead");

        let expected = Duration::from_secs(1) + MISSED * BEAT_INTERVAL;
        assert!(
            dead >= Duration::from_secs(1) && dead <= expected + BEAT_INTERVAL,
            "{dead:?}"
        );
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
