//! What a connection is seen to lose, which decides how much parity its
//! messages get: the share of its packets, and how many of them it loses
//! in a row.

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
    /// Bytes of the packets found lost.
    pub(super) lost_bytes: u64,
    /// The bytes of each run of packets lost in a row, squared and added
    /// up, as [`Runs`] counts them.
    pub(super) runs: u128,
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
        // The bytes of the run each lost byte was in, on average, over the
        // bytes of the average packet lost.
        let lost_bytes = real(
            counts
                .lost_bytes
                .saturating_sub(self.since.lost_bytes)
                .into(),
        );
        let runs = real(counts.runs.saturating_sub(self.since.runs));
        let run = if lost_bytes > 0.0 {
            (runs * real(lost.into()) / (lost_bytes * lost_bytes)).max(1.0)
        } else {
            1.0
        };
        Losses { share, run }
    }
}

/// The runs of packets a connection lost in a row, as its congestion
/// controller is told of them.
///
/// QUIC finds the packets of one run lost a few at a time, as the
/// acknowledgements of the packets after them come. A lost packet belongs
/// to the run before it unless a packet sent between them was
/// acknowledged: what is told of the order is the time each packet was
/// sent.
#[derive(Debug, Clone, Default)]
pub(super) struct Runs {
    /// The squares of the bytes of the runs that ended, added up.
    ended: u128,
    /// The run that may go on.
    current: Option<Run>,
}

#[derive(Debug, Clone, Copy)]
struct Run {
    /// Bytes lost in it.
    bytes: u64,
    /// When the packet sent last of those lost in it was sent.
    newest: Instant,
    /// When the packet sent first of those acknowledged after it was sent.
    acknowledged_after: Option<Instant>,
}

impl Runs {
    /// Takes note that a packet sent at `sent` was acknowledged.
    pub(super) fn acknowledged(&mut self, sent: Instant) {
        if let Some(run) = &mut self.current
            && sent > run.newest
        {
            run.acknowledged_after =
                Some(run.acknowledged_after.map_or(sent, |after| after.min(sent)));
        }
    }

    /// Takes note that packets of `bytes`, the last of them sent at `sent`,
    /// were found lost.
    pub(super) fn lost(&mut self, sent: Instant, bytes: u64) {
        match &mut self.current {
            Some(run) if run.acknowledged_after.is_none_or(|after| sent <= after) => {
                run.bytes = run.bytes.saturating_add(bytes);
                run.newest = run.newest.max(sent);
            }
            current => {
                let started = Run {
                    bytes,
                    newest: sent,
                    acknowledged_after: None,
                };
                if let Some(ended) = current.replace(started) {
                    self.ended = self.ended.saturating_add(square(ended.bytes));
                }
            }
        }
    }

    /// The bytes of each run so far, the one that may go on included,
    /// squared and added up. It only grows: a run that goes on adds to its
    /// square.
    pub(super) fn squares(&self) -> u128 {
        let current = self.current.map_or(0, |run| square(run.bytes));
        self.ended.saturating_add(current)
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

    /// The counts of a connection that lost `runs`, each a number of
    /// packets of 1,000 bytes in a row, among `sent`.
    fn lost_in_runs(sent: u64, runs: &[u64]) -> Counts {
        let mut counted = Runs::default();
        let start = Instant::now();
        let mut place = 0;
        for &run in runs {
            // A packet after each run is acknowledged; each lost packet is
            // found lost on its own.
            for _ in 0..run {
                counted.lost(start + Duration::from_millis(place), 1_000);
                place += 1;
            }
            counted.acknowledged(start + Duration::from_millis(place));
            place += 1;
        }
        let lost: u64 = runs.iter().sum();
        Counts {
            sent,
            lost,
            lost_bytes: lost * 1_000,
            runs: counted.squares(),
        }
    }

    #[test]
    fn a_run_is_how_many_packets_in_a_row_a_lost_one_is_lost_with() {
        let run = |runs: &[u64]| {
            LossEstimate::default()
                .observe(lost_in_runs(1_000, runs), Instant::now())
                .run
        };

        assert!((run(&[1; 20]) - 1.0).abs() < 1e-9);
        assert!((run(&[5; 4]) - 5.0).abs() < 1e-9);
        // Over the packets lost: one of five, four of a run of four.
        assert!((run(&[1, 4]) - 3.4).abs() < 1e-9);
        // Nothing lost is losses that fall apart.
        assert!((run(&[]) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn runs_that_the_path_no_longer_has_are_forgotten() {
        let start = Instant::now();
        let at = |tenths: u32| start + PERIOD * tenths / 10;
        let mut estimate = LossEstimate::default();
        let in_fives = lost_in_runs(1_000, &[5; 4]);

        estimate.observe(Counts::default(), at(0));
        let in_runs = estimate.observe(in_fives, at(10)).run;
        assert!((in_runs - 5.0).abs() < 1e-9, "{in_runs}");

        // Then losses that fall apart: two periods on, only they are left.
        let mut apart = Runs::default();
        apart.ended = in_fives.runs;
        let place = |n: u64| at(10) + Duration::from_millis(n);
        for n in 0..20 {
            apart.lost(place(2 * n), 1_000);
            apart.acknowledged(place(2 * n + 1));
        }
        let later = Counts {
            sent: 2_000,
            lost: in_fives.lost + 20,
            lost_bytes: in_fives.lost_bytes + 20_000,
            runs: apart.squares(),
        };
        estimate.observe(later, at(15));
        let forgotten = estimate.observe(later, at(20)).run;
        assert!((forgotten - 1.0).abs() < 1e-9, "{forgotten}");
    }

    #[test]
    fn packets_lost_with_none_acknowledged_between_them_are_one_run() {
        let start = Instant::now();
        let sent = |n: u64| start + Duration::from_millis(n);
        let mut runs = Runs::default();

        // Five in a row, found lost three and two at a time, after the
        // packets after them were acknowledged.
        runs.acknowledged(sent(5));
        runs.lost(sent(2), 3_000);
        runs.acknowledged(sent(6));
        runs.lost(sent(4), 2_000);
        assert_eq!(runs.squares(), 5_000 * 5_000);

        // Then one alone, and another after an acknowledged packet.
        runs.lost(sent(10), 1_000);
        runs.acknowledged(sent(11));
        runs.lost(sent(12), 1_000);
        assert_eq!(runs.squares(), 5_000 * 5_000 + 2 * 1_000 * 1_000);
    }
}
