//! What a connection is seen to lose, which decides how much parity its
//! messages get: the share of its packets, and how many of them it loses
//! in a row.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long a period of measuring lasts. The share is taken over the
/// period in progress and the one before it, one to two seconds: hundreds
/// of packets of a stream, and recent enough that losses which have
/// stopped, as those of a stream that overshot its link, stop costing
/// parity within two seconds. So do runs of losses that the path no longer
/// has.
const PERIOD: Duration = Duration::from_secs(1);

/// The share of its packets a connection is taken to lose until it has sent
/// [`WARM_UP`] of them: one in a hundred. Its first frames go before a
/// loss can have been seen, and the first of them is a keyframe, which
/// costs most to lose.
const PRIOR: f64 = 0.01;

/// Packets a connection sends before what it measured alone counts: a
/// couple of seconds of a stream of a few megabits a second.
const WARM_UP: u64 = 500;

/// What a connection has counted of its packets since it began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// Packets sent.
    pub(super) sent: u64,
    /// Packets found lost.
    pub(super) lost: u64,
    /// What its congestion controller was told of them.
    pub(super) told: Told,
}

/// What a congestion controller was told of the packets of its connection,
/// as [`Runs`] adds it up. It is told of bytes and not of packets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Told {
    /// Bytes lost.
    lost: u64,
    /// The bytes of each run of packets lost in a row, squared and added
    /// up.
    runs: u128,
    /// Bytes acknowledged.
    acknowledged: u64,
    /// The bytes of each packet acknowledged, squared and added up.
    packets: u128,
}

/// What a connection is seen to lose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Losses {
    /// The share of its packets that are lost.
    pub(super) share: f64,
    /// How many packets in a row a lost packet is lost with, itself
    /// included, on average over the packets lost: 1 where losses fall
    /// apart, 5 where they come five in a row.
    pub(super) run: f64,
}

/// What a connection lost recently.
#[derive(Debug, Default)]
pub(super) struct LossEstimate {
    /// The counts at the start of the period before the one in progress,
    /// from which the share is taken.
    since: Counts,
    /// When the period in progress started, and the counts then.
    current: Option<(Instant, Counts)>,
}

impl LossEstimate {
    /// Takes the counts of the connection at `now`, and returns what it
    /// lost over the last one to two periods.
    pub(super) fn observe(&mut self, counts: Counts, now: Instant) -> Losses {
        match self.current {
            Some((started, at_start)) if now.saturating_duration_since(started) >= PERIOD => {
                self.since = at_start;
                self.current = Some((now, counts));
            }
            Some(_) => {}
            None => self.current = Some((now, counts)),
        }
        let sent = counts.sent.saturating_sub(self.since.sent);
        let lost = counts.lost.saturating_sub(self.since.lost);
        let measured = if sent == 0 {
            0.0
        } else {
            (real(lost.into()) / real(sent.into())).min(1.0)
        };
        let share = if counts.sent < WARM_UP {
            measured.max(PRIOR)
        } else {
            measured
        };
        let run = counts.told.run_since(&self.since.told);
        Losses { share, run }
    }
}

impl Told {
    /// How many packets in a row a packet lost since `before` was lost
    /// with, on average: the bytes of the run that a lost byte was in, over
    /// those of the packet that an acknowledged byte was in.
    ///
    /// Both averages are over bytes, and what is lost is lost whatever its
    /// size: losses that fall apart make it one for a stream of small and
    /// large packets too, where the bytes of the average packet would not.
    fn run_since(&self, before: &Self) -> f64 {
        let lost = real(self.lost.saturating_sub(before.lost).into());
        let runs = real(self.runs.saturating_sub(before.runs));
        let acknowledged = real(self.acknowledged.saturating_sub(before.acknowledged).into());
        let packets = real(self.packets.saturating_sub(before.packets));
        if lost > 0.0 && packets > 0.0 {
            (runs / lost * acknowledged / packets).max(1.0)
        } else {
            1.0
        }
    }
}

/// The runs of packets a connection lost in a row, as its congestion
/// controller is told of them.
///
/// QUIC finds the packets of one run lost a few at a time, as the
/// acknowledgements of the packets after them come: those sent three
/// packets or more before the newest acknowledged, and the rest with the
/// next acknowledgements that reach further. So a lost packet belongs to
/// the run before it if it was found lost no later than that, and no packet
/// sent between them was acknowledged. What is told of the order is the
/// time each packet was sent, which packets that left together share: among
/// those only the first of the two conditions tells runs apart.
#[derive(Debug, Clone, Default)]
pub(super) struct Runs {
    /// What was added up, but for the run that may go on.
    ended: Told,
    /// The run that may go on.
    current: Option<Run>,
    /// When the packets acknowledged lately were sent, each time once: they
    /// are acknowledged before the packets lost before them are found so.
    sent: VecDeque<Instant>,
    /// The number of the newest packet acknowledged.
    largest: Option<u64>,
}

/// How many times of sending of acknowledged packets are remembered: a few
/// times those that the acknowledgements which come together are of.
const REMEMBERED: usize = 64;

#[derive(Debug, Clone, Copy)]
struct Run {
    /// Bytes lost in it.
    bytes: u64,
    /// When the packet sent last of those lost in it was sent.
    newest: Instant,
    /// When the packet sent first of those acknowledged after it was sent.
    acknowledged_after: Option<Instant>,
    /// How many times acknowledgements have reached further since its last
    /// packets were found lost.
    advances: u32,
}

impl Run {
    /// Whether a packet sent at `sent`, found lost now, is one more of it.
    fn goes_on_with(&self, sent: Instant) -> bool {
        self.advances <= 1 && self.acknowledged_after.is_none_or(|after| sent <= after)
    }
}

impl Runs {
    /// Takes note that a packet of `bytes`, sent at `sent`, was
    /// acknowledged.
    pub(super) fn acknowledged(&mut self, sent: Instant, bytes: u64) {
        let Told {
            acknowledged,
            packets,
            ..
        } = &mut self.ended;
        *acknowledged = acknowledged.saturating_add(bytes);
        *packets = packets.saturating_add(square(bytes));
        if self.sent.back() != Some(&sent) {
            if self.sent.len() >= REMEMBERED {
                self.sent.pop_front();
            }
            self.sent.push_back(sent);
        }
        if let Some(run) = &mut self.current
            && sent > run.newest
        {
            run.acknowledged_after =
                Some(run.acknowledged_after.map_or(sent, |after| after.min(sent)));
        }
    }

    /// Takes note that the acknowledgements that came together are all
    /// there, and that `largest` is the number of the newest packet
    /// acknowledged so far.
    pub(super) fn batch_ended(&mut self, largest: Option<u64>) {
        if largest > self.largest {
            self.largest = largest;
            if let Some(run) = &mut self.current {
                run.advances = run.advances.saturating_add(1);
            }
        }
    }

    /// Takes note that packets of `bytes`, the last of them sent at `sent`,
    /// were found lost.
    pub(super) fn lost(&mut self, sent: Instant, bytes: u64) {
        // The mark of a queue, not a loss.
        if bytes == 0 {
            return;
        }
        let going_on = self.current.filter(|run| run.goes_on_with(sent));
        if going_on.is_none() {
            self.ended = self.told();
        }
        let newest = going_on.map_or(sent, |run| run.newest.max(sent));
        self.current = Some(Run {
            bytes: going_on.map_or(0, |run| run.bytes).saturating_add(bytes),
            newest,
            acknowledged_after: self.sent.iter().copied().filter(|at| *at > newest).min(),
            advances: 0,
        });
    }

    /// What was added up so far, the run that may go on included. It only
    /// grows: a run that goes on adds to its square.
    pub(super) fn told(&self) -> Told {
        let mut told = self.ended;
        if let Some(run) = self.current {
            told.lost = told.lost.saturating_add(run.bytes);
            told.runs = told.runs.saturating_add(square(run.bytes));
        }
        told
    }
}

fn square(bytes: u64) -> u128 {
    u128::from(bytes) * u128::from(bytes)
}

/// `count` as a real number, as near as one holds it.
#[allow(
    clippy::cast_precision_loss,
    reason = "counts of packets and bytes need no more than a real number's precision"
)]
fn real(count: u128) -> f64 {
    count as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(sent: u64, lost: u64) -> Counts {
        Counts {
            sent,
            lost,
            ..Counts::default()
        }
    }

    #[test]
    fn a_connection_that_loses_nothing_loses_no_share_once_it_has_warmed_up() {
        let mut estimate = LossEstimate::default();

        let nothing_lost = estimate.observe(counts(WARM_UP, 0), Instant::now());

        assert!(nothing_lost.share.abs() < 1e-12, "{nothing_lost:?}");
    }

    #[test]
    fn a_connection_that_has_just_begun_is_taken_to_lose_a_little() {
        let mut estimate = LossEstimate::default();

        let at_first = estimate.observe(Counts::default(), Instant::now()).share;
        let clean_start = estimate
            .observe(counts(WARM_UP - 1, 0), Instant::now())
            .share;
        let bad_start = estimate.observe(counts(100, 10), Instant::now()).share;

        assert!((at_first - PRIOR).abs() < 1e-12, "{at_first}");
        assert!((clean_start - PRIOR).abs() < 1e-12, "{clean_start}");
        assert!((bad_start - 0.1).abs() < 1e-9, "{bad_start}");
    }

    #[test]
    fn the_share_is_that_of_the_packets_lost_among_those_sent() {
        let mut estimate = LossEstimate::default();

        let share = estimate.observe(counts(1_000, 20), Instant::now()).share;

        assert!((share - 0.02).abs() < 1e-9, "{share}");
    }

    #[test]
    fn losses_of_long_ago_are_forgotten() {
        let start = Instant::now();
        let at = |tenths: u32| start + PERIOD * tenths / 10;
        let mut estimate = LossEstimate::default();

        // A bad start, then a clean path.
        estimate.observe(counts(0, 0), at(0));
        estimate.observe(counts(1_000, 100), at(2));
        let after_a_period = estimate.observe(counts(1_000, 100), at(10)).share;
        assert!((after_a_period - 0.1).abs() < 1e-9, "{after_a_period}");
        let later = estimate.observe(counts(2_000, 100), at(18)).share;
        assert!((later - 0.05).abs() < 1e-9, "{later}");

        // Two periods on, only the clean path is left.
        let clean = estimate.observe(counts(3_000, 100), at(20)).share;
        assert!(clean.abs() < 1e-12, "{clean}");
    }

    /// The bytes of a packet of a full fragment.
    const FULL: u64 = 1_200;

    /// Acknowledgements and losses as QUIC tells a controller of them: for
    /// packets that are acknowledged one at a time and in order, each found
    /// lost once a packet sent three or more after it is acknowledged.
    #[derive(Default)]
    struct Path {
        runs: Runs,
        sent: u64,
        lost: u64,
        /// The packets not yet acknowledged or found lost: their numbers,
        /// when they were sent and their bytes.
        missing: Vec<(u64, Instant, u64)>,
    }

    impl Path {
        /// Sends packets of `sizes` at `at`, all together, and loses those
        /// at `lost`; `acknowledged_by` at a time are acknowledged.
        fn send(&mut self, at: Instant, sizes: &[u64], lost: &[usize], acknowledged_by: usize) {
            let mut batch = 0;
            for (place, &bytes) in sizes.iter().enumerate() {
                let number = self.sent;
                self.sent += 1;
                if lost.contains(&place) {
                    self.missing.push((number, at, bytes));
                    continue;
                }
                self.runs.acknowledged(at, bytes);
                batch += 1;
                if batch == acknowledged_by {
                    batch = 0;
                    self.batch_ended(number);
                }
            }
            if batch > 0 {
                self.batch_ended(self.sent - 1);
            }
        }

        fn batch_ended(&mut self, largest: u64) {
            self.runs.batch_ended(Some(largest));
            let is_lost = |&(number, ..): &(u64, Instant, u64)| number + 3 <= largest;
            let found: Vec<_> = self.missing.iter().copied().filter(is_lost).collect();
            self.missing.retain(|packet| !is_lost(packet));
            if let Some(&(_, newest, _)) = found.last() {
                self.lost += u64::try_from(found.len()).unwrap();
                self.runs
                    .lost(newest, found.iter().map(|packet| packet.2).sum());
            }
        }

        fn counts(&self) -> Counts {
            Counts {
                sent: self.sent,
                lost: self.lost,
                told: self.runs.told(),
            }
        }

        fn run(&self) -> f64 {
            LossEstimate::default()
                .observe(self.counts(), Instant::now())
                .run
        }
    }

    fn close(actual: f64, expected: f64) -> bool {
        (actual - expected).abs() < 1e-9
    }

    #[test]
    fn a_run_is_how_many_packets_in_a_row_a_lost_one_is_lost_with() {
        let start = Instant::now();
        // Frames of 20 packets that leave together, or each on its own.
        for apart in [Duration::ZERO, Duration::from_micros(100)] {
            for acknowledged_by in [1, 2, 5] {
                let run = |lost: &[&[usize]]| {
                    let mut path = Path::default();
                    for (frame, lost) in (0..).zip(lost) {
                        let at = start + Duration::from_millis(16) * frame;
                        if apart.is_zero() {
                            path.send(at, &[FULL; 20], lost, acknowledged_by);
                        } else {
                            for place in 0..20_usize {
                                let at = at + apart * u32::try_from(place).unwrap();
                                let lost: &[usize] = if lost.contains(&place) { &[0] } else { &[] };
                                path.send(at, &[FULL], lost, 1);
                            }
                        }
                    }
                    path.run()
                };

                assert!(close(run(&[&[3], &[12], &[0], &[]]), 1.0));
                assert!(close(
                    run(&[&[3, 4, 5, 6, 7], &[10, 11, 12, 13, 14], &[]]),
                    5.0
                ));
                // The end of one frame and the start of the next.
                assert!(close(run(&[&[17, 18, 19], &[0, 1], &[]]), 5.0));
                // Over the packets lost: one of five, four of a run of four.
                assert!(close(run(&[&[8], &[3, 4, 5, 6], &[]]), 3.4));
                // Nothing lost is losses that fall apart.
                assert!(close(run(&[&[], &[]]), 1.0));
            }
        }
    }

    #[test]
    fn losses_of_one_frame_that_fall_apart_are_not_one_run() {
        // Packets that left together, so that only when each was found lost
        // tells them apart.
        let mut path = Path::default();
        path.send(Instant::now(), &[FULL; 20], &[3, 9, 15], 2);
        assert!(close(path.run(), 1.0), "{}", path.run());
    }

    #[test]
    fn a_packet_acknowledged_between_two_losses_before_either_was_found_ends_a_run() {
        // Lost, acknowledged, lost: the first is found lost after the one
        // between them was acknowledged, and the second right after it.
        let mut path = Path::default();
        let start = Instant::now();
        for place in 0..10 {
            let lost: &[usize] = if [2, 4].contains(&place) { &[0] } else { &[] };
            path.send(start + Duration::from_millis(place), &[FULL], lost, 1);
        }
        assert!(close(path.run(), 1.0), "{}", path.run());
    }

    #[test]
    fn small_packets_among_large_ones_do_not_make_a_run_of_losses_apart() {
        // One large packet and three small ones a frame, each kind lost as
        // often as it is sent.
        let mut path = Path::default();
        let start = Instant::now();
        for frame in 0..400_u32 {
            let lost = usize::try_from(frame / 10 % 4).unwrap();
            let lost: &[usize] = if frame % 10 == 0 { &[lost] } else { &[] };
            let at = start + Duration::from_millis(16) * frame;
            path.send(at, &[FULL, 100, 100, 100], lost, 1);
        }
        assert!((path.run() - 1.0).abs() < 0.05, "{}", path.run());
    }

    #[test]
    fn a_mark_of_a_queue_is_no_loss() {
        let start = Instant::now();
        let mut runs = Runs::default();
        runs.acknowledged(start, FULL);
        runs.lost(start, FULL);
        let before = runs.told();

        // A mark comes with the newest packet acknowledged.
        let marked = start + Duration::from_millis(1);
        runs.acknowledged(marked, FULL);
        runs.lost(marked, 0);
        assert_eq!(runs.told().runs, before.runs);

        // The next packet lost is one alone, not one more of a run that the
        // mark carried on.
        runs.lost(marked + Duration::from_millis(1), FULL);
        assert_eq!(runs.told().runs, 2 * square(FULL));
    }

    #[test]
    fn runs_that_the_path_no_longer_has_are_forgotten() {
        let start = Instant::now();
        let at = |tenths: u32| start + PERIOD * tenths / 10;
        let mut estimate = LossEstimate::default();
        let mut path = Path::default();
        let frames = |path: &mut Path, from: Instant, lost: &[usize]| {
            for frame in 0..10 {
                let at = from + Duration::from_millis(16) * frame;
                path.send(at, &[FULL; 20], lost, 2);
            }
        };

        estimate.observe(Counts::default(), at(0));
        frames(&mut path, at(0), &[3, 4, 5, 6, 7]);
        let in_runs = estimate.observe(path.counts(), at(10)).run;
        assert!(close(in_runs, 5.0), "{in_runs}");

        // Then losses that fall apart: two periods on, only they are left.
        frames(&mut path, at(10), &[3]);
        estimate.observe(path.counts(), at(15));
        let forgotten = estimate.observe(path.counts(), at(20)).run;
        assert!(close(forgotten, 1.0), "{forgotten}");
    }
}
