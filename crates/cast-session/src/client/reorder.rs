//! Frames that arrive before one they depend on, waiting for it a little.
//!
//! Frames may arrive out of order: one whose packet was lost comes after
//! the frames sent after it, once its packet has been sent again. A frame
//! that arrives early waits for those before it, for about as long as that
//! takes, instead of costing a keyframe. A keyframe depends on nothing, and
//! waits for nothing.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use cast_proto::VideoPacket;

/// What a frame waits beyond a round trip and a half for the ones before
/// it: the time a peer may take to acknowledge a packet, which is 25 ms in
/// QUIC, and some jitter.
const SLACK: Duration = Duration::from_millis(30);

/// The round trip a frame waits by while none is known.
const UNKNOWN_ROUND_TRIP: Duration = Duration::from_millis(100);

/// The longest a frame waits for the ones before it. A keyframe asked for
/// then comes about as soon as a frame sent again would.
const LONGEST_WAIT: Duration = Duration::from_millis(500);

/// Frames that may wait at once.
const MOST_FRAMES: usize = 128;

/// Bytes the frames that wait may take at once.
const MOST_BYTES: usize = 32 * 1024 * 1024;

/// A frame as the transport handed it over.
#[derive(Debug)]
pub(crate) struct Delivered {
    pub(crate) packet: VideoPacket,
    /// When it arrived; for a frame that waited for those before it, when
    /// the wait ended.
    pub(crate) received: Instant,
    /// What it took on the transport.
    pub(crate) bytes: usize,
}

/// The frames that wait for one before them, by their numbers.
#[derive(Debug)]
pub(crate) struct Reorder {
    /// The number of the next frame in order.
    next: u64,
    waiting: BTreeMap<u64, Delivered>,
    bytes: usize,
}

impl Reorder {
    pub(crate) const fn new() -> Self {
        Self {
            next: 0,
            waiting: BTreeMap::new(),
            bytes: 0,
        }
    }

    /// Takes in `frame`, at `now`, and returns the frames that are in
    /// order now, oldest first.
    ///
    /// A frame that arrives after a newer one is not waited for: it is
    /// returned at once, for whoever follows the stream to discard. A
    /// keyframe ends the wait of the frames before it, which are no longer
    /// of use: they are dropped. When more frames wait than may, the wait
    /// is given up.
    pub(crate) fn arrive(&mut self, frame: Delivered, now: Instant) -> Vec<Delivered> {
        let sequence = frame.packet.sequence;
        if sequence < self.next {
            return vec![frame];
        }
        if sequence > self.next && !frame.packet.frame.keyframe {
            // A host that keeps to the protocol numbers each frame once.
            if !self.waiting.contains_key(&sequence) {
                self.bytes = self.bytes.saturating_add(frame.bytes);
                self.waiting.insert(sequence, frame);
            }
            if self.waiting.len() > MOST_FRAMES || self.bytes > MOST_BYTES {
                return self.give_up(now);
            }
            return Vec::new();
        }

        // Those before it are left behind, and dropped.
        let after = self.waiting.split_off(&sequence.saturating_add(1));
        self.waiting = after;
        self.bytes = self.waiting.values().map(|frame| frame.bytes).sum();
        self.next = sequence.saturating_add(1);
        let mut in_order = vec![frame];
        self.release_in_order(&mut in_order, now);
        in_order
    }

    /// When the frame that has waited longest stops waiting, given the
    /// `round_trip` to the host if it is known.
    pub(crate) fn deadline(&self, round_trip: Option<Duration>) -> Option<Instant> {
        let (_, oldest) = self.waiting.first_key_value()?;
        Some(oldest.received + wait(round_trip))
    }

    /// Gives up the wait at `now` for the frames that have waited their
    /// time, and returns them with those that follow them in order. The
    /// frames before them are missing for good.
    pub(crate) fn expire(&mut self, now: Instant, round_trip: Option<Duration>) -> Vec<Delivered> {
        let mut released = Vec::new();
        while self
            .deadline(round_trip)
            .is_some_and(|deadline| deadline <= now)
        {
            let Some((&oldest, _)) = self.waiting.first_key_value() else {
                break;
            };
            self.next = oldest;
            self.release_in_order(&mut released, now);
        }
        released
    }

    /// Gives up the wait at `now` for every frame, and returns them all,
    /// oldest first.
    pub(crate) fn give_up(&mut self, now: Instant) -> Vec<Delivered> {
        let mut released = Vec::new();
        while let Some((&oldest, _)) = self.waiting.first_key_value() {
            self.next = oldest;
            self.release_in_order(&mut released, now);
        }
        released
    }

    /// Moves to `released` the frames that wait and follow each other from
    /// the next one in order. Their wait ended `now`.
    fn release_in_order(&mut self, released: &mut Vec<Delivered>, now: Instant) {
        while let Some(mut frame) = self.waiting.remove(&self.next) {
            self.bytes = self.bytes.saturating_sub(frame.bytes);
            frame.received = now;
            released.push(frame);
            self.next = self.next.saturating_add(1);
        }
    }
}

/// How long a frame waits for the ones before it, when a round trip to the
/// host takes `round_trip`, if that is known.
///
/// A packet that was lost is sent again once later ones are acknowledged,
/// and arrives a round trip after them; a frame that waits a round trip
/// and a half has room for the round trip to be longer than its shortest.
fn wait(round_trip: Option<Duration>) -> Duration {
    let round_trip = round_trip.unwrap_or(UNKNOWN_ROUND_TRIP);
    (round_trip.saturating_mul(3) / 2 + SLACK).min(LONGEST_WAIT)
}

#[cfg(test)]
mod tests {
    use cast_frame::{Codec, EncodedFrame};

    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const KEY: bool = true;
    const DELTA: bool = false;

    fn frame(sequence: u64, keyframe: bool, received: Instant) -> Delivered {
        let frame = EncodedFrame {
            codec: Codec::H264,
            keyframe,
            pts: MS * u32::try_from(sequence).unwrap_or(u32::MAX),
            data: vec![0; 10].into(),
        };
        Delivered {
            packet: VideoPacket {
                sequence,
                sent: frame.pts,
                frame,
            },
            received,
            bytes: 10,
        }
    }

    /// The numbers of `frames`.
    fn numbers(frames: &[Delivered]) -> Vec<u64> {
        frames.iter().map(|frame| frame.packet.sequence).collect()
    }

    /// The frames `reorder` returns for frames that arrive at `now` as
    /// `arrivals` say: the number of each and whether it is a keyframe.
    fn in_order(reorder: &mut Reorder, arrivals: &[(u64, bool)], now: Instant) -> Vec<u64> {
        arrivals
            .iter()
            .flat_map(|&(sequence, keyframe)| reorder.arrive(frame(sequence, keyframe, now), now))
            .map(|frame| frame.packet.sequence)
            .collect()
    }

    #[test]
    fn frames_that_arrive_in_order_go_on_at_once() {
        let now = Instant::now();
        let mut reorder = Reorder::new();

        let released = in_order(&mut reorder, &[(0, KEY), (1, DELTA), (2, DELTA)], now);

        assert_eq!(released, [0, 1, 2]);
        assert_eq!(reorder.deadline(None), None);
    }

    #[test]
    fn a_frame_that_arrives_early_waits_for_the_one_before_it() {
        let now = Instant::now();
        let mut reorder = Reorder::new();

        assert_eq!(
            in_order(&mut reorder, &[(0, KEY), (2, DELTA), (3, DELTA)], now),
            [0]
        );
        assert!(reorder.deadline(None).is_some());

        let later = now + 50 * MS;
        let released = reorder.arrive(frame(1, DELTA, later), later);

        assert_eq!(numbers(&released), [1, 2, 3]);
        // The frames that waited arrived, for whoever follows them, when
        // their wait ended.
        assert!(released.iter().all(|frame| frame.received == later));
        assert_eq!(reorder.deadline(None), None);
    }

    #[test]
    fn a_frame_that_did_not_wait_keeps_the_moment_it_arrived() {
        let arrived = Instant::now();
        let mut reorder = Reorder::new();

        let released = reorder.arrive(frame(0, KEY, arrived), arrived + 5 * MS);

        assert_eq!(released[0].received, arrived);
    }

    #[test]
    fn a_keyframe_waits_for_nothing_and_ends_the_wait_of_the_frames_before_it() {
        let now = Instant::now();
        let mut reorder = Reorder::new();

        let arrivals = [(0, KEY), (2, DELTA), (3, DELTA), (5, KEY), (6, DELTA)];
        let released = in_order(&mut reorder, &arrivals, now);

        assert_eq!(released, [0, 5, 6]);
        assert_eq!(reorder.deadline(None), None);
        // Those it ended the wait of are no use when they come.
        assert_eq!(
            in_order(&mut reorder, &[(1, DELTA), (4, DELTA)], now),
            [1, 4]
        );
    }

    #[test]
    fn a_keyframe_takes_the_frames_after_it_that_waited_along() {
        let now = Instant::now();
        let mut reorder = Reorder::new();

        let arrivals = [(0, KEY), (2, DELTA), (4, DELTA), (3, KEY), (6, DELTA)];

        assert_eq!(in_order(&mut reorder, &arrivals, now), [0, 3, 4]);
    }

    #[test]
    fn a_frame_that_arrives_after_a_newer_one_is_not_waited_for() {
        let now = Instant::now();
        let mut reorder = Reorder::new();

        let arrivals = [(0, KEY), (2, KEY), (1, DELTA)];

        assert_eq!(in_order(&mut reorder, &arrivals, now), [0, 2, 1]);
    }

    #[test]
    fn a_frame_waits_a_round_trip_and_a_half_and_some_slack() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (2, DELTA)], now);

        let round_trip = Some(100 * MS);
        assert_eq!(reorder.deadline(round_trip), Some(now + 180 * MS));
        assert_eq!(reorder.deadline(None), Some(now + 180 * MS));
        assert_eq!(reorder.deadline(Some(20 * MS)), Some(now + 60 * MS));
        // But no longer than a keyframe would take to come.
        assert_eq!(reorder.deadline(Some(2_000 * MS)), Some(now + LONGEST_WAIT));
    }

    #[test]
    fn frames_that_waited_their_time_go_on_without_the_ones_before_them() {
        let now = Instant::now();
        let round_trip = Some(100 * MS);
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (2, DELTA), (3, DELTA)], now);
        // Each frame waits from when it arrived.
        let later = now + 50 * MS;
        in_order(&mut reorder, &[(5, DELTA), (7, DELTA)], later);

        let released = reorder.expire(now + 179 * MS, round_trip);
        assert_eq!(numbers(&released), Vec::<u64>::new());

        let released = reorder.expire(now + 180 * MS, round_trip);
        assert_eq!(numbers(&released), [2, 3]);
        assert!(
            released
                .iter()
                .all(|frame| frame.received == now + 180 * MS)
        );
        let released = reorder.expire(later + 180 * MS, round_trip);
        assert_eq!(numbers(&released), [5, 7]);
    }

    #[test]
    fn a_frame_that_fills_a_gap_after_the_wait_was_given_up_is_not_waited_for() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (2, DELTA)], now);
        reorder.expire(now + LONGEST_WAIT, None);

        assert_eq!(
            in_order(&mut reorder, &[(1, DELTA), (3, DELTA)], now),
            [1, 3]
        );
    }

    #[test]
    fn giving_up_returns_every_frame_that_waits_in_order() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(
            &mut reorder,
            &[(0, KEY), (4, DELTA), (2, DELTA), (5, DELTA)],
            now,
        );

        let released = reorder.give_up(now);

        assert_eq!(numbers(&released), [2, 4, 5]);
        assert_eq!(reorder.deadline(None), None);
    }

    #[test]
    fn no_more_frames_wait_than_may() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY)], now);

        let most = u64::try_from(MOST_FRAMES).unwrap();
        let waiting: Vec<_> = (2..2 + most).map(|sequence| (sequence, DELTA)).collect();
        assert_eq!(in_order(&mut reorder, &waiting, now), Vec::<u64>::new());

        let released = reorder.arrive(frame(2 + most, DELTA, now), now);
        assert_eq!(released.len(), MOST_FRAMES + 1);
        assert_eq!(reorder.deadline(None), None);
    }

    #[test]
    fn no_more_bytes_wait_than_may() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY)], now);
        let mut large = frame(2, DELTA, now);
        large.bytes = MOST_BYTES;
        assert_eq!(numbers(&reorder.arrive(large, now)), Vec::<u64>::new());

        let released = reorder.arrive(frame(3, DELTA, now), now);

        assert_eq!(numbers(&released), [2, 3]);
    }

    #[test]
    fn a_host_that_numbers_a_frame_twice_has_it_wait_once() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (2, DELTA), (2, DELTA)], now);

        assert_eq!(numbers(&reorder.give_up(now)), [2]);
    }

    #[test]
    fn a_host_that_numbers_a_frame_with_the_last_number_there_is_breaks_no_count() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (u64::MAX, DELTA)], now);

        assert_eq!(numbers(&reorder.give_up(now)), [u64::MAX]);
        assert_eq!(in_order(&mut reorder, &[(u64::MAX, KEY)], now), [u64::MAX]);
    }
}
