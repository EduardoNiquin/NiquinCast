//! Frames that arrive before one they depend on, waiting for it.
//!
//! Frames may arrive out of order: one that lost more than its parity comes
//! after the frames sent after it, once the transport has asked for it
//! again. A frame that arrives early waits for those before it instead of
//! costing a keyframe. Once it has waited as long as the transport takes
//! to repair a frame twice, by the round trip frames see then, the host is
//! worth asking for a frame that does not depend on the one awaited, but
//! the frame waits on: whichever comes first, the frame before it or one
//! independent of it, lets the stream go on. A keyframe depends on nothing,
//! and waits for nothing.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use cast_proto::VideoPacket;

/// What the transport waits, besides its round trips, until the second
/// repair of a frame comes: 10 ms before it first asks for the frame, and
/// 25 ms, what a peer may wait before it acknowledges, and 10 ms more
/// before it asks again, as the QUIC mapping of `docs/protocol.md` says.
const TO_A_SECOND_REPAIR: Duration = Duration::from_millis(45);

/// What a frame waits beyond the second repair of the one before it: the
/// timers of both sides, and jitter.
const SLACK: Duration = Duration::from_millis(20);

/// The round trip a frame waits by while none is known.
const UNKNOWN_ROUND_TRIP: Duration = Duration::from_millis(100);

/// The longest a frame waits for the ones before it before one independent
/// of them is asked for. A host keeps the last 256 frames it sent to send
/// again, a second of the fastest streams there are: one that has not come by
/// then is not coming.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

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
    /// How long it took on its way beyond the fastest the way goes, once
    /// the clocks of host and client are related: the queue it found.
    pub(crate) queue: Option<Duration>,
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
    /// returned at once, for whoever follows the stream to discard. A frame
    /// that does not depend on the one awaited, as a keyframe depends on
    /// none, ends the wait of the frames before it, which are no longer of
    /// use: they are dropped. When more frames wait than may, the wait is
    /// given up.
    pub(crate) fn arrive(&mut self, frame: Delivered, now: Instant) -> Vec<Delivered> {
        let sequence = frame.packet.sequence;
        if sequence < self.next {
            return vec![frame];
        }
        let independent = frame.packet.frame.keyframe || frame.packet.independent_from <= self.next;
        if sequence > self.next && !independent {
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

    /// When the frame that has waited longest has waited its time, given
    /// the shortest `round_trip` to the host if it is known: a frame
    /// independent of the one awaited is then worth asking for.
    pub(crate) fn deadline(&self, round_trip: Option<Duration>) -> Option<Instant> {
        let (_, oldest) = self.waiting.first_key_value()?;
        Some(oldest.received + wait(self.round_trip_seen(round_trip)))
    }

    /// The number of the frame that the frames which wait are waiting for,
    /// if any wait.
    pub(crate) fn awaited(&self) -> Option<u64> {
        (!self.waiting.is_empty()).then_some(self.next)
    }

    /// Gives up the wait at `now` for every frame, and returns them all,
    /// oldest first. The frames before them are missing for good.
    pub(crate) fn give_up(&mut self, now: Instant) -> Vec<Delivered> {
        let mut released = Vec::new();
        while let Some((&oldest, _)) = self.waiting.first_key_value() {
            self.next = oldest;
            self.release_in_order(&mut released, now);
        }
        released
    }

    /// The round trip that a frame sent again sees now, when the shortest is
    /// `round_trip`, if that is known: that and the queue that the frames
    /// which wait found on their way. Of those, the least: a frame that was
    /// sent again itself, or one large enough to take long at the rate of
    /// the link, took longer than the queue.
    fn round_trip_seen(&self, round_trip: Option<Duration>) -> Duration {
        let queue = self.waiting.values().filter_map(|frame| frame.queue).min();
        round_trip.unwrap_or(UNKNOWN_ROUND_TRIP) + queue.unwrap_or_default()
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

/// How long a frame waits for the ones before it before one independent of
/// them is asked for, when a frame sent again takes `round_trip` to come.
///
/// The transport asks for a frame that parity cannot rebuild an eighth of a
/// round trip and 10 ms after it knows the frame is short, about when the
/// frame after it arrives, and the frame comes a round trip later. Where
/// that repair is lost too, it asks again a round trip, 25 ms and as much
/// as before later: the second repair comes two round trips and a quarter
/// and 45 ms after the first frame that waits. A frame waits for it: one
/// in 50 to 100 that the transport repairs takes two requests, and a
/// frame asked for in its place costs the link a frame or a keyframe for
/// nothing.
fn wait(round_trip: Duration) -> Duration {
    (round_trip.saturating_mul(9) / 4 + TO_A_SECOND_REPAIR + SLACK).min(LONGEST_WAIT)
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
                independent_from: if keyframe { 0 } else { sequence },
                sent: frame.pts,
                frame,
            },
            received,
            bytes: 10,
            queue: None,
        }
    }

    /// `frame`, which found `queue` on its way.
    fn queued(mut frame: Delivered, queue: Duration) -> Delivered {
        frame.queue = Some(queue);
        frame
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
    fn a_frame_independent_of_the_one_awaited_ends_the_wait_as_a_keyframe_does() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(
            &mut reorder,
            &[(0, KEY), (1, DELTA), (3, DELTA), (4, DELTA)],
            now,
        );
        assert_eq!(reorder.awaited(), Some(2));

        // Independent of frame 3 and those after it, but not of frame 2.
        let mut not_enough = frame(5, DELTA, now);
        not_enough.packet.independent_from = 3;
        assert_eq!(numbers(&reorder.arrive(not_enough, now)), Vec::<u64>::new());
        // Independent of frame 2: those that waited are dropped.
        let mut mending = frame(6, DELTA, now);
        mending.packet.independent_from = 2;
        assert_eq!(numbers(&reorder.arrive(mending, now)), [6]);
        assert_eq!(reorder.awaited(), None);
        assert_eq!(
            in_order(&mut reorder, &[(2, DELTA), (7, DELTA)], now),
            [2, 7]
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
    fn a_frame_waits_for_a_second_repair_of_the_one_before_it() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (2, DELTA)], now);

        // Two round trips and a quarter, 45 ms of the transport's own and
        // 20 ms of slack.
        assert_eq!(reorder.deadline(Some(100 * MS)), Some(now + 290 * MS));
        assert_eq!(reorder.deadline(None), Some(now + 290 * MS));
        assert_eq!(reorder.deadline(Some(20 * MS)), Some(now + 110 * MS));
        assert_eq!(reorder.deadline(Some(260 * MS)), Some(now + 650 * MS));
        // But no longer than the host keeps a frame to send again.
        assert_eq!(reorder.deadline(Some(2_000 * MS)), Some(now + LONGEST_WAIT));
    }

    #[test]
    fn a_frame_waits_by_the_round_trip_frames_see_and_not_the_shortest() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY)], now);

        // A path that queues 40 ms: a frame sent again takes 140 ms.
        reorder.arrive(queued(frame(2, DELTA, now), 40 * MS), now);

        assert_eq!(reorder.deadline(Some(100 * MS)), Some(now + 380 * MS));
    }

    #[test]
    fn the_queue_a_frame_sent_again_sees_is_the_least_the_frames_that_wait_found() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY)], now);
        // Sent again itself, or large: longer than the queue.
        reorder.arrive(queued(frame(2, DELTA, now), 200 * MS), now);
        reorder.arrive(queued(frame(3, DELTA, now), 20 * MS), now);
        // Before the clocks were related.
        reorder.arrive(frame(4, DELTA, now), now);

        assert_eq!(reorder.deadline(Some(100 * MS)), Some(now + 335 * MS));
    }

    #[test]
    fn a_frame_that_has_waited_its_time_waits_on_for_the_one_before_it() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (2, DELTA), (3, DELTA)], now);
        assert_eq!(reorder.awaited(), Some(1));

        // Long after a keyframe has been asked for, the frame they wait for
        // comes first, and the stream goes on from it without one.
        let late = now + 10 * LONGEST_WAIT;
        let released = reorder.arrive(frame(1, DELTA, late), late);

        assert_eq!(numbers(&released), [1, 2, 3]);
        assert!(released.iter().all(|frame| frame.received == late));
        assert_eq!(reorder.awaited(), None);
    }

    #[test]
    fn a_frame_that_fills_a_gap_after_the_wait_was_given_up_is_not_waited_for() {
        let now = Instant::now();
        let mut reorder = Reorder::new();
        in_order(&mut reorder, &[(0, KEY), (2, DELTA)], now);
        reorder.give_up(now);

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
        assert_eq!(reorder.awaited(), None);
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
