//! Streams over paths of many kinds, on a clock of their own.
//!
//! Both ends run QUIC as this transport sets it up, with its congestion
//! controller, and the host holds frames back by the same judgement as on a
//! real connection. Only time, the path and the machines are simulated, so a
//! minute of a stream takes a second, comes out the same however busy the
//! machine of the test is, and can have pauses and radios that a relay on
//! that machine cannot be given on purpose (ADR 0086).
//!
//! What it leaves out: parity, repairs and sound, and what a frame costs to
//! encode beyond a fixed time.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_identity::Identity;
use quinn_proto::{Endpoint, EndpointConfig};

mod chance;
mod end;
mod host;
mod way;

use self::chance::Spells;
use self::end::End;
use self::host::{Host, MOST, Source};
use self::way::Way;
use super::ROOMY;
use crate::backend::quic::tls;

const MS: Duration = Duration::from_millis(1);

/// How long a run lasts, and how much of it a stream is given to find what
/// its path carries.
const RUN: Duration = Duration::from_secs(60);
const SETTLED: Duration = Duration::from_secs(10);

/// What a path carries while it is slow, in bytes a second: 8 Mbit/s.
const SLOW: u64 = 1_000_000;

/// How long a path that stood still is slow after that.
const SLOW_AFTER: Duration = Duration::from_millis(50);

/// When each path is slow once, whatever else it does, so that a stream has
/// found a limit and is past its start, as one is after some minutes.
const FIRST_SLOW: (Duration, Duration) = (Duration::from_millis(1_200), Duration::from_millis(400));

/// A path, the machine of the host and what its screen shows.
#[derive(Debug, Clone, Copy)]
struct Setting {
    source: Source,
    /// What the path carries, in bytes a second.
    rate: u64,
    round_trip: Duration,
    /// What a packet may take beyond half the round trip, each way.
    jitter: Duration,
    /// Bytes that may wait for the path.
    queue: u64,
    /// When the path carries only [`SLOW`].
    slow: Option<Spells>,
    /// When it carries nothing, and is slow for [`SLOW_AFTER`] from then on.
    still: Option<Spells>,
    /// When the threads that send wait for a processor.
    pauses: Option<Spells>,
}

/// A radio and a direct path, as between two homes near each other: 150
/// Mbit/s, 2 ms there and back at the best and some 8 as a rule.
const NEAR: Setting = Setting {
    source: Source::Film,
    rate: 18_750_000,
    round_trip: Duration::from_millis(2),
    jitter: Duration::from_millis(12),
    queue: 256 * 1024,
    slow: None,
    still: None,
    pauses: None,
};

/// What became of the frames of a run once it had [`SETTLED`].
#[derive(Debug)]
struct Outcome {
    offered: usize,
    skipped: usize,
    /// The seconds in which the encoder was asked for less than the most.
    seconds_below: usize,
    /// The least it was asked for, in bits a second.
    least_asked: u64,
    /// How old 19 frames in 20 were at the most when they had arrived.
    age: Duration,
}

/// Streams over the path of `setting` for [`RUN`].
fn stream(setting: Setting) -> Outcome {
    let start = Instant::now();
    let (mut end, mut peer) = ends(start);
    if let Some(pauses) = setting.pauses {
        end.pauses = pauses.over(start, RUN);
    }
    let way = |slow, still| Way {
        rate: setting.rate,
        slow: (slow, SLOW),
        still,
        delay: setting.round_trip / 2,
        jitter: setting.jitter,
        queue: setting.queue,
        started: start,
        free_at: start,
        arriving: std::collections::VecDeque::new(),
    };
    let first_slow = start + FIRST_SLOW.0;
    let mut slow = vec![first_slow..first_slow + FIRST_SLOW.1];
    if let Some(spells) = setting.slow {
        slow.extend(spells.over(start + SETTLED, RUN));
    }
    let still = setting
        .still
        .map_or_else(Vec::new, |spells| spells.over(start + SETTLED, RUN));
    slow.extend(still.iter().map(|spell| spell.end..spell.end + SLOW_AFTER));
    slow.sort_by_key(|spell| spell.start);
    let (mut down, mut up) = (way(slow, still), way(Vec::new(), Vec::new()));
    let mut host = Host::new(setting.source, start + 500 * MS);

    peer.transmit(start, &mut up);
    let mut now = start;
    while now < start + RUN {
        let ends = [end.wakes(&up), peer.wakes(&down)];
        let next = ends.into_iter().flatten().fold(host.wakes(), Instant::min);
        now = now.max(host.resumes(now, &end).map_or(next, |at| at.min(next)));
        if peer.wakes(&down).is_some_and(|at| at <= now) {
            for datagram in peer.act(now, &mut down, &mut up) {
                host.arrived(&datagram, now);
            }
        }
        if end.wakes(&up).is_some_and(|at| at <= now) {
            end.act(now, &mut up, &mut down);
        }
        if host.wakes() <= now {
            host.act(now, &mut end);
        }
        host.feed(now, &mut end, &mut down);
    }
    outcome(&host, start + SETTLED)
}

/// A host that waits for a client, and a client that is about to connect to
/// it at `start`.
fn ends(start: Instant) -> (End, End) {
    let identity = Identity::generate().unwrap();
    let server = tls::server(&identity, ROOMY, false).unwrap();
    let (client, _) = tls::client(Some(identity.fingerprint()), &identity, ROOMY, false).unwrap();
    let address = |port| SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let end = |server, peer| End {
        endpoint: Endpoint::new(
            Arc::new(EndpointConfig::default()),
            server,
            false,
            Some([7; 32]),
        ),
        connection: None,
        peer,
        pauses: Vec::new(),
    };
    let host = end(Some(Arc::new(server)), address(2));
    let mut peer = end(None, address(1));
    let connecting = peer
        .endpoint
        .connect(start, client, address(1), "niquincast");
    peer.connection = connecting.ok();
    (host, peer)
}

/// What became of the frames that `host` captured from `since` on.
fn outcome(host: &Host, since: Instant) -> Outcome {
    let skipped = host.skipped.iter().filter(|at| **at >= since).count();
    let sent = || host.frames.iter().filter(|frame| frame.captured >= since);
    let mut ages: Vec<Duration> = sent()
        .filter_map(|frame| Some(frame.arrived? - frame.captured))
        .collect();
    ages.sort();
    let lowered = || host.lowered.iter().filter(|(at, _)| *at >= since);
    let mut seconds: Vec<u64> = lowered().map(|(at, _)| (*at - since).as_secs()).collect();
    seconds.dedup();
    Outcome {
        offered: sent().count() + skipped,
        skipped,
        seconds_below: seconds.len(),
        least_asked: lowered().map(|(_, asked)| *asked).min().unwrap_or(MOST),
        age: ages[ages.len() * 19 / 20],
    }
}

#[test]
fn a_large_frame_on_a_fast_path_holds_none_back() {
    // The window held twice what the shortest round trip does, 4 ms here,
    // while what left counted as in flight for 27: a change of the picture
    // held back the frames after it.
    let run = stream(Setting {
        source: Source::Desktop,
        ..NEAR
    });

    assert_eq!((run.skipped, run.seconds_below), (0, 0), "{run:?}");
}

#[test]
fn a_host_whose_processors_are_taken_sends_every_frame() {
    // Acknowledgements are read late, so more is unacknowledged at once.
    let run = stream(Setting {
        source: Source::Desktop,
        pauses: Some(Spells {
            long: 15 * MS,
            apart: 25 * MS,
        }),
        ..NEAR
    });

    assert_eq!((run.skipped, run.seconds_below), (0, 0), "{run:?}");
}

#[test]
fn a_path_that_is_slow_for_a_moment_keeps_its_rate() {
    // The rate fell to the little that came through in that moment, a tenth
    // of what the path carries, and took seconds to come back.
    let run = stream(Setting {
        slow: Some(Spells {
            long: 80 * MS,
            apart: 4_000 * MS,
        }),
        round_trip: 5 * MS,
        ..NEAR
    });

    assert_eq!(run.seconds_below, 0, "{run:?}");
}

#[test]
fn a_path_that_stands_still_for_a_moment_keeps_its_rate() {
    // What came after it, late and one after another, was taken for a queue
    // that left at a tenth of what the path carries. A stream that uses
    // little does not make the rate grow, so it stayed there.
    let run = stream(Setting {
        source: Source::Window,
        still: Some(Spells {
            long: 120 * MS,
            apart: 10_000 * MS,
        }),
        round_trip: 5 * MS,
        ..NEAR
    });

    assert_eq!((run.skipped, run.seconds_below), (0, 0), "{run:?}");
}

#[test]
fn a_desktop_keeps_its_rate_while_its_path_is_slow_now_and_then() {
    // One large frame in 40 meets each slow spell with little ahead of it.
    let run = stream(Setting {
        source: Source::Desktop,
        slow: Some(Spells {
            long: 200 * MS,
            apart: 5_000 * MS,
        }),
        round_trip: 5 * MS,
        ..NEAR
    });

    assert_eq!((run.skipped, run.seconds_below), (0, 0), "{run:?}");
}

#[test]
fn a_short_path_that_carries_less_makes_frames_smaller_and_not_fewer() {
    // Half of what the stream is asked for.
    let run = stream(Setting {
        source: Source::Steady,
        rate: 1_250_000,
        round_trip: 5 * MS,
        jitter: Duration::ZERO,
        ..NEAR
    });

    assert!(run.skipped * 50 <= run.offered, "{run:?}");
    assert!(run.least_asked >= 5_000_000, "{run:?}");
}

#[test]
fn a_path_with_little_room_for_a_burst_is_not_sent_all_at_once() {
    // A window for all that may be unacknowledged, instead of what the
    // round trip there is needs, lets a large frame leave at once: this
    // queue overflows, and the stream is asked for less for most of the run.
    let run = stream(Setting {
        rate: 6_250_000,
        round_trip: 4 * MS,
        jitter: 3 * MS,
        queue: 32 * 1024,
        ..NEAR
    });

    assert!(run.seconds_below <= 15, "{run:?}");
}

#[test]
fn a_narrow_link_far_away_keeps_its_queue_short() {
    // The link to the laptop: 2.5 Mbit/s, 260 ms there and back.
    let run = stream(Setting {
        source: Source::Steady,
        rate: 312_500,
        round_trip: 260 * MS,
        jitter: Duration::ZERO,
        ..NEAR
    });

    assert!(run.age < 260 * MS, "{run:?}");
    assert!(run.skipped * 25 <= run.offered, "{run:?}");
}

#[test]
fn a_screen_that_stands_still_keeps_the_rate_its_path_was_found_to_carry() {
    // Each time a machine paused, the few packets of a still picture came
    // back late, and that was taken for a queue: the rate came down and,
    // hardly used, never went up. After 40 minutes a path of 150 Mbit/s was
    // taken to carry 0.4.
    let run = stream(Setting {
        source: Source::Stopped,
        pauses: Some(Spells {
            long: 400 * MS,
            apart: 1_000 * MS,
        }),
        ..NEAR
    });

    assert_eq!(run.seconds_below, 0, "{run:?}");
}
