//! What a link does to the datagrams it carries.

use std::num::{NonZeroU32, NonZeroU64};
use std::time::Duration;

/// What a link does to the datagrams it carries.
///
/// Rate, delay and queue are the same each way, and each way has its own.
/// A [`Link`] adds what the tests of the transport do without: losses on
/// the way to the host, and a delay that varies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conditions {
    /// What the link carries each second. A datagram holds the link for as
    /// long as its size takes at this rate.
    pub bytes_per_second: NonZeroU32,
    /// How long a datagram takes from one end to the other once the link
    /// has taken it.
    pub delay: Duration,
    /// How many bytes may wait while the link is busy. A datagram that
    /// does not fit behind those already waiting is dropped; one that
    /// finds nothing waiting always enters, however large.
    pub queue_bytes: usize,
    /// Which of the datagrams the host sends the link loses, if any.
    pub loss: Option<Loss>,
}

/// Losses at fixed places, so that a run can be repeated.
///
/// The link loses `in_bursts_of` datagrams in a row, once in every
/// `one_in` times as many: one datagram in `one_in`, whatever the size of
/// the bursts. A burst is how interference loses packets, and what
/// forward error correction has to be sized for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loss {
    /// The share of the datagrams that is lost: one in this many.
    pub one_in: NonZeroU64,
    /// How many of them are lost one after another.
    pub in_bursts_of: NonZeroU64,
    /// Where in each period of `one_in` bursts the burst falls: at its end,
    /// or at a place that differs from one period to the next.
    ///
    /// At the end, a stream that is itself regular, such as one that sends
    /// each message in the same number of datagrams, loses the same
    /// datagram of every message when that number divides the period.
    /// Scattered, the place is fixed by the number of the period alone,
    /// so that a run can still be repeated, and falls in step with nothing.
    pub scattered: bool,
}

impl Loss {
    /// Whether the link loses the datagram it takes after taking `taken`
    /// others. In regular places the last ones of each period are lost, so
    /// that a link that loses one in 200 loses the 200th.
    pub(crate) fn loses(self, taken: u64) -> bool {
        let burst = self.in_bursts_of.get();
        let period = self.one_in.get().saturating_mul(burst);
        let place = taken % period;
        if !self.scattered {
            return place >= period - burst;
        }
        // Where the burst of this period starts: anywhere it fits whole.
        let first = scatter(taken / period) % (period - burst + 1);
        (first..first + burst).contains(&place)
    }
}

/// A link in its [`Conditions`], and what else makes it worse.
///
/// Conditions alone make a link that loses nothing of what the client
/// sends and delays every datagram alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    /// Rate, delay and queue each way, and the losses of what the host
    /// sends.
    pub conditions: Conditions,
    /// Which of the datagrams the client sends the link loses, if any:
    /// its requests, acknowledgements and pings. They are counted apart
    /// from those of the host, so that the losses of one way fall where
    /// they would without the other.
    pub loss_to_host: Option<Loss>,
    /// How much the delay varies, each way, if it does.
    pub jitter: Option<Jitter>,
}

impl From<Conditions> for Link {
    fn from(conditions: Conditions) -> Self {
        Self {
            conditions,
            loss_to_host: None,
            jitter: None,
        }
    }
}

/// A delay that varies from one datagram to the next, by amounts fixed by
/// their places, so that a run can be repeated.
///
/// Each datagram takes the link's delay and less than `up_to` more. How
/// much more depends only on how many datagrams the link took before it
/// that way: the same datagrams of a run take the same delays every time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Jitter {
    /// What a datagram may take beyond the link's delay, and never reaches.
    pub up_to: Duration,
    /// Whether a datagram may overtake one the link took before it, as on
    /// a real path. If not, one waits for those before it, as behind a
    /// queue, and they arrive in the order they were taken.
    pub reorders: bool,
}

impl Jitter {
    /// What the datagram the link takes after taking `taken` others takes
    /// beyond the link's delay.
    pub(crate) fn extra(self, taken: u64) -> Duration {
        let most = u64::try_from(self.up_to.as_nanos()).unwrap_or(u64::MAX);
        // A share of `most` in proportion to where `scatter` falls among
        // all 64-bit numbers, which is always less than all of it.
        let share = (u128::from(most) * u128::from(scatter(taken))) >> 64;
        Duration::from_nanos(u64::try_from(share).unwrap_or(most))
    }
}

/// A number that looks unrelated to `place`, and is the same for the same
/// place: the mixing function of `SplitMix64` (Steele, Lea and Flood, "Fast
/// splittable pseudorandom number generators", 2014), which spreads
/// neighbouring places over all of `u64` as if at random.
fn scatter(place: u64) -> u64 {
    let mut x = place.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loss(one_in: u64, in_bursts_of: u64) -> Loss {
        Loss {
            one_in: NonZeroU64::new(one_in).unwrap(),
            in_bursts_of: NonZeroU64::new(in_bursts_of).unwrap(),
            scattered: false,
        }
    }

    fn scattered(one_in: u64, in_bursts_of: u64) -> Loss {
        Loss {
            scattered: true,
            ..loss(one_in, in_bursts_of)
        }
    }

    /// The places, counted from 1, of the datagrams lost among the first
    /// `taken`.
    fn lost_among(loss: Loss, taken: u64) -> Vec<u64> {
        (0..taken)
            .filter(|&taken| loss.loses(taken))
            .map(|taken| taken + 1)
            .collect()
    }

    #[test]
    fn a_link_that_loses_one_in_four_loses_every_fourth_datagram() {
        assert_eq!(lost_among(loss(4, 1), 12), [4, 8, 12]);
    }

    #[test]
    fn losses_in_bursts_come_in_a_row_and_keep_their_share() {
        // One in four, three at a time: three of every twelve.
        assert_eq!(lost_among(loss(4, 3), 24), [10, 11, 12, 22, 23, 24]);
    }

    #[test]
    fn a_link_that_loses_one_in_one_loses_everything() {
        assert_eq!(lost_among(loss(1, 1), 3), [1, 2, 3]);
        assert_eq!(lost_among(loss(1, 5), 3), [1, 2, 3]);
    }

    #[test]
    fn losses_too_rare_to_count_never_come() {
        let rare = loss(u64::MAX, 2);

        assert_eq!(lost_among(rare, 1_000), Vec::<u64>::new());
        assert!(rare.loses(u64::MAX - 1));
    }

    #[test]
    fn scattered_losses_fall_on_the_same_datagrams_every_run() {
        // The same every run, and of every link that loses as many.
        assert_eq!(lost_among(scattered(4, 1), 16), [4, 6, 11, 14]);
        assert_eq!(lost_among(scattered(4, 3), 24), [6, 7, 8, 18, 19, 20]);
    }

    #[test]
    fn scattered_losses_keep_their_share_and_come_in_a_row() {
        let bursts_of_five = scattered(50, 5);

        // One burst of five in each period of 250.
        for period in 0..1_000_u64 {
            let lost: Vec<u64> = (period * 250..(period + 1) * 250)
                .filter(|&taken| bursts_of_five.loses(taken))
                .collect();
            assert_eq!(lost.len(), 5, "period {period}: {lost:?}");
            assert_eq!(lost[4] - lost[0], 4, "period {period}: {lost:?}");
        }
    }

    #[test]
    fn scattered_losses_do_not_fall_in_step_with_a_regular_stream() {
        // A stream that sends every message in five datagrams, through a
        // link that loses one in 50: in regular places always the fifth.
        let fragment_of_each_loss = |loss: Loss| -> Vec<u64> {
            let mut hit = vec![0; 5];
            for taken in (0..100_000).filter(|&taken| loss.loses(taken)) {
                hit[usize::try_from(taken % 5).unwrap()] += 1;
            }
            hit
        };

        assert_eq!(fragment_of_each_loss(loss(50, 1)), [0, 0, 0, 0, 2_000]);
        let spread = fragment_of_each_loss(scattered(50, 1));
        assert!(
            spread.iter().all(|&count| (300..500).contains(&count)),
            "{spread:?}"
        );
    }

    #[test]
    fn scattered_losses_of_everything_lose_everything() {
        assert_eq!(lost_among(scattered(1, 1), 3), [1, 2, 3]);
        assert_eq!(lost_among(scattered(1, 5), 3), [1, 2, 3]);
        let rare = scattered(u64::MAX, 2);
        assert!(lost_among(rare, 1_000).len() <= 2);
    }

    fn jitter(up_to: Duration) -> Jitter {
        Jitter {
            up_to,
            reorders: false,
        }
    }

    #[test]
    fn a_delay_varies_by_the_place_of_a_datagram_alone() {
        let second = jitter(Duration::from_secs(1));

        let extras: Vec<Duration> = (0..4).map(|taken| second.extra(taken)).collect();

        // The same every run, and of every link that varies as much.
        assert_eq!(
            extras,
            [883_310_808, 566_561_575, 591_189_734, 113_450_342].map(Duration::from_nanos)
        );
        assert_eq!(jitter(Duration::from_secs(1)).extra(3), extras[3]);
    }

    #[test]
    fn a_delay_varies_by_less_than_its_bound_and_over_all_of_it() {
        let bound = Duration::from_millis(100);
        let extras: Vec<Duration> = (0..10_000)
            .map(|taken| jitter(bound).extra(taken))
            .collect();

        assert!(extras.iter().all(|&extra| extra < bound));
        // Every tenth of the bound is reached about as often as another.
        let mut tenths = [0_u32; 10];
        for extra in extras {
            tenths[usize::try_from(extra.as_millis() / 10).unwrap()] += 1;
        }
        assert!(
            tenths.iter().all(|&count| (900..1_100).contains(&count)),
            "{tenths:?}"
        );
    }

    #[test]
    fn a_delay_that_varies_by_nothing_does_not_vary() {
        let none = jitter(Duration::ZERO);

        assert!((0..1_000).all(|taken| none.extra(taken).is_zero()));
        assert!(jitter(Duration::MAX).extra(0) < Duration::MAX);
    }
}
