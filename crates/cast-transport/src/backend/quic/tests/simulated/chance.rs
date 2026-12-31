//! What looks like chance in a simulated run, and is the same every time.

use std::ops::Range;
use std::time::{Duration, Instant};

/// A number below `limit` that looks unrelated to `place`, and is the same
/// for the same place: the mixing function of `SplitMix64`.
pub(super) fn below(limit: u64, place: u64) -> u64 {
    let mut x = place.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    let share = (u128::from(x ^ (x >> 31)) * u128::from(limit)) >> 64;
    u64::try_from(share).unwrap()
}

/// Spells in which something stands still or goes slowly: each about `long`,
/// and about `apart` from the one before.
#[derive(Debug, Clone, Copy)]
pub(super) struct Spells {
    pub(super) long: Duration,
    pub(super) apart: Duration,
}

impl Spells {
    /// The spells from `start` on, for `time`: each three to seven fifths of
    /// [`long`](Self::long), and half to one and a half times
    /// [`apart`](Self::apart).
    pub(super) fn over(self, start: Instant, time: Duration) -> Vec<Range<Instant>> {
        let part = |of: Duration, percent: u64| of * u32::try_from(percent).unwrap() / 100;
        let mut spells = Vec::new();
        let mut at = start;
        for place in (0..).step_by(2) {
            let from = at + part(self.apart, 50 + below(100, place));
            if from >= start + time {
                break;
            }
            at = from + part(self.long, 60 + below(80, place + 1));
            spells.push(from..at);
        }
        spells
    }
}

/// The spell of `spells` that `at` falls into, if any.
pub(super) fn spell_at(spells: &[Range<Instant>], at: Instant) -> Option<&Range<Instant>> {
    let next = spells.partition_point(|spell| spell.end <= at);
    spells.get(next).filter(|spell| spell.contains(&at))
}
