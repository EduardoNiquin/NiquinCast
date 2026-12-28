//! The packets that wait to be decoded.

use std::collections::BTreeMap;

use cast_frame::EncodedSound;

/// The most that wait: a second of sound. They come from a peer, so there
/// has to be a bound to how many it can make us keep.
const MOST: usize = 100;

/// The most bytes in one: a frame that is not compressed. Opus never makes
/// more than 1,275 of a frame.
const LARGEST: usize = 3_840;

/// Packets in the order of their numbers, whatever order they came in, and
/// none of them twice.
#[derive(Debug, Default)]
pub(super) struct Packets {
    waiting: BTreeMap<u64, EncodedSound>,
    /// The highest number that came.
    newest: Option<u64>,
    /// Which came of the 128 up to the newest, that one in the lowest bit.
    came: u128,
}

impl Packets {
    /// Whether the packet is one to take: of a size that sound has, and not
    /// come before. One so old that nobody remembers whether it came is not.
    pub(super) fn is_new(&mut self, packet: &EncodedSound) -> bool {
        if packet.data.len() > LARGEST {
            return false;
        }
        let newest = *self.newest.get_or_insert(packet.number);
        if let Some(ahead) = packet.number.checked_sub(newest) {
            let ahead = u32::try_from(ahead).unwrap_or(u32::MAX);
            self.came = self.came.checked_shl(ahead).unwrap_or(0);
            self.newest = Some(packet.number);
        }
        let behind = newest.saturating_sub(packet.number);
        let bit = u32::try_from(behind)
            .ok()
            .and_then(|behind| 1_u128.checked_shl(behind));
        let is_new = bit.is_some_and(|bit| self.came & bit == 0);
        self.came |= bit.unwrap_or(0);
        is_new
    }

    /// Keeps `packet` until it is taken. When there are too many, the
    /// oldest one goes.
    pub(super) fn keep(&mut self, packet: EncodedSound) {
        self.waiting.insert(packet.number, packet);
        if self.waiting.len() > MOST {
            self.waiting.pop_first();
        }
    }

    pub(super) fn get(&self, number: u64) -> Option<&EncodedSound> {
        self.waiting.get(&number)
    }

    pub(super) fn take(&mut self, number: u64) -> Option<EncodedSound> {
        self.waiting.remove(&number)
    }

    /// The two that come first.
    pub(super) fn first_two(&self) -> (Option<&EncodedSound>, Option<&EncodedSound>) {
        let mut waiting = self.waiting.values();
        (waiting.next(), waiting.next())
    }

    /// Leaves out every packet before `number`, and says how many it were.
    pub(super) fn drop_before(&mut self, number: u64) -> u64 {
        let mut dropped = 0;
        while let Some(first) = self.waiting.first_entry() {
            if *first.key() >= number {
                break;
            }
            first.remove();
            dropped += 1;
        }
        dropped
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn packet(number: u64) -> EncodedSound {
        EncodedSound {
            number,
            pts: Duration::ZERO,
            data: vec![0; 100].into(),
        }
    }

    /// Whether each of `numbers` was new when it came, in that order.
    fn new_ones(numbers: &[u64]) -> Vec<bool> {
        let mut packets = Packets::default();
        numbers
            .iter()
            .map(|number| packets.is_new(&packet(*number)))
            .collect()
    }

    #[test]
    fn a_packet_is_new_once_whatever_the_order() {
        assert_eq!(
            new_ones(&[5, 7, 6, 7, 5, 6, 8, 4, 4]),
            [true, true, true, false, false, false, true, true, false]
        );
    }

    #[test]
    fn a_packet_too_old_to_be_remembered_is_not_new() {
        assert_eq!(new_ones(&[0, 127, 0]), [true, true, false]);
        assert_eq!(
            new_ones(&[1, 200, 1, 73, 72]),
            [true, true, false, true, false]
        );
    }

    #[test]
    fn numbers_from_nowhere_do_no_harm() {
        assert_eq!(
            new_ones(&[u64::MAX, 0, u64::MAX, u64::MAX - 1]),
            [true, false, false, true]
        );
        assert_eq!(new_ones(&[0, u64::MAX, 0]), [true, true, false]);
    }

    #[test]
    fn a_packet_larger_than_sound_is_not_taken() {
        let mut packets = Packets::default();
        let mut large = packet(0);
        large.data = vec![0; LARGEST + 1].into();

        assert!(!packets.is_new(&large));
    }

    #[test]
    fn the_oldest_go_when_there_are_too_many() {
        let mut packets = Packets::default();

        for number in 0..=100 {
            packets.keep(packet(number));
        }

        assert_eq!(packets.waiting.len(), MOST);
        assert!(packets.get(0).is_none());
        assert!(packets.get(100).is_some());
    }

    #[test]
    fn packets_before_a_number_are_left_out_and_counted() {
        let mut packets = Packets::default();
        for number in [3, 1, 2, 7] {
            packets.keep(packet(number));
        }

        assert_eq!(packets.drop_before(3), 2);

        let (first, second) = packets.first_two();
        assert_eq!(first.map(|packet| packet.number), Some(3));
        assert_eq!(second.map(|packet| packet.number), Some(7));
    }
}
