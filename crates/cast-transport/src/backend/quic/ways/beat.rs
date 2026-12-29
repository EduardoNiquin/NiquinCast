//! What each side says over every way it has, many times a second: that the
//! way works, which reliable messages it has taken, and which direct paths
//! it has given up.
//!
//! All of it holds until the next beat says more, so one that is lost costs
//! nothing but the time until that.

use std::time::Duration;

use super::super::fragment::BEAT;

/// Between two beats. What tells how soon a path that died is noticed, and
/// what a connection costs that nobody uses: twenty small packets a second
/// each way.
pub(in super::super) const BEAT_INTERVAL: Duration = Duration::from_millis(50);

/// Bytes of a [`Beat`] after the kind of its datagram.
const BEAT_LEN: usize = 4 + 8 + 4;

/// One beat. The same leaves by every way at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Beat {
    /// Counts the beats of this side, from 0.
    pub(in super::super) number: u32,
    /// How many reliable messages this side has taken: all those numbered
    /// below this.
    pub(in super::super) taken: u64,
    /// The last direct path that this side has given up, and every one
    /// before it with it, or 0.
    pub(in super::super) over: u32,
}

impl Beat {
    /// The beat as a whole datagram.
    pub(in super::super) fn datagram(&self) -> Vec<u8> {
        let mut datagram = Vec::with_capacity(1 + BEAT_LEN);
        datagram.push(BEAT);
        datagram.extend(self.number.to_le_bytes());
        datagram.extend(self.taken.to_le_bytes());
        datagram.extend(self.over.to_le_bytes());
        datagram
    }

    /// The beat in `bytes`, which followed the kind of the datagram.
    pub(in super::super) fn read(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; BEAT_LEN] = bytes.try_into().ok()?;
        let (number, rest) = bytes.split_first_chunk()?;
        let (taken, rest) = rest.split_first_chunk()?;
        let (over, _) = rest.split_first_chunk()?;
        Some(Self {
            number: u32::from_le_bytes(*number),
            taken: u64::from_le_bytes(*taken),
            over: u32::from_le_bytes(*over),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beat_is_laid_out_as_the_protocol_document_says() {
        let beat = Beat {
            number: 0x0403_0201,
            taken: 0x0C0B_0A09_0807_0605,
            over: 0x100F_0E0D,
        };

        let datagram = beat.datagram();

        let expected: Vec<u8> = std::iter::once(0x03).chain(1..=16).collect();
        assert_eq!(datagram, expected);
        assert_eq!(Beat::read(&datagram[1..]), Some(beat));
        assert_eq!(Beat::read(&datagram[1..16]), None);
        assert_eq!(Beat::read(&datagram), None);
    }

    #[test]
    fn the_time_between_beats_is_the_one_the_protocol_document_gives() {
        assert_eq!(BEAT_INTERVAL, Duration::from_millis(50));
    }
}
