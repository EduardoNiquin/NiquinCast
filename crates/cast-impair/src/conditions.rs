//! What a link does to the datagrams it carries.

use std::num::{NonZeroU32, NonZeroU64};
use std::time::Duration;

/// What a link does to the datagrams it carries.
///
/// Rate, delay and queue are the same each way, and each way has its own.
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
    /// Which of the datagrams the host sends the link loses, if any. What a
    /// client sends is never lost.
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
}

impl Loss {
    /// Whether the link loses the datagram it takes after taking `taken`
    /// others. The last ones of each period are lost, so that a link that
    /// loses one in 200 loses the 200th.
    pub(crate) fn loses(self, taken: u64) -> bool {
        let burst = self.in_bursts_of.get();
        let period = self.one_in.get().saturating_mul(burst);
        taken % period >= period - burst
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loss(one_in: u64, in_bursts_of: u64) -> Loss {
        Loss {
            one_in: NonZeroU64::new(one_in).unwrap(),
            in_bursts_of: NonZeroU64::new(in_bursts_of).unwrap(),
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
}
