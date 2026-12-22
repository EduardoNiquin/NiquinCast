//! The frames that wait for the decoder, and how late a client lets them
//! get.
//!
//! A client takes every frame that has arrived before it decodes the next
//! one, so that frames wait here, where how long they wait is known, and
//! not in the transport, where it is not. When the frame it is about to
//! decode has waited too long, and a newer one waits behind it, the client
//! leaves frames out to catch up.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use cast_proto::VideoPacket;

use super::journey::Arrival;

/// How late a client may fall before it leaves frames out: about what a
/// person notices between doing something and seeing it done.
pub(crate) const LATE_AFTER: Duration = Duration::from_millis(100);

/// Frames that may wait at once. Beyond them, frames wait in the
/// transport, which slows the host down.
const MOST_FRAMES: usize = 64;

/// Bytes the frames that wait may take at once, beyond the first one.
const MOST_BYTES: usize = 64 * 1024 * 1024;

/// Stream time that has to pass between two catch-ups that cost a
/// keyframe, at first.
const FIRST_SPACING: Duration = Duration::from_secs(1);

/// The most stream time that has to pass between two catch-ups that cost a
/// keyframe, for a client that falls behind again each time before it may.
const LONGEST_SPACING: Duration = Duration::from_secs(8);

/// A frame that arrived and waits for the decoder.
#[derive(Debug)]
pub(crate) struct Waiting {
    pub(crate) packet: VideoPacket,
    /// What is known of its way here.
    pub(crate) arrival: Arrival,
    /// What it took on the transport.
    pub(crate) bytes: usize,
}

/// A frame the client left out to catch up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LeftOut {
    pub(crate) sequence: u64,
    pub(crate) keyframe: bool,
}

/// What the client does next with the frames that wait.
#[derive(Debug, Default)]
pub(crate) struct Next {
    /// Frames it leaves out, oldest first.
    pub(crate) left_out: Vec<LeftOut>,
    /// Whether it left out every frame that waited and needs a keyframe to
    /// go on.
    pub(crate) needs_keyframe: bool,
    /// The frame to decode now, if one waits.
    pub(crate) frame: Option<Waiting>,
}

/// The frames that wait for the decoder, oldest first.
#[derive(Debug)]
pub(crate) struct Backlog {
    frames: VecDeque<Waiting>,
    bytes: usize,
    catch_ups: CatchUps,
}

impl Backlog {
    pub(crate) fn new() -> Self {
        Self {
            frames: VecDeque::new(),
            bytes: 0,
            catch_ups: CatchUps::new(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Whether no more frames may wait here. One always may.
    pub(crate) fn is_full(&self) -> bool {
        self.frames.len() >= MOST_FRAMES || self.bytes >= MOST_BYTES
    }

    /// Whether the client is later than [`LATE_AFTER`] at `now`, by the
    /// measure [`Self::next`] goes by.
    pub(crate) fn is_behind(&self, now: Instant) -> bool {
        self.lateness(now) > LATE_AFTER
    }

    /// Lets the client catch up the next time it is late enough, however
    /// soon after the last time, and starts the spacing of catch-ups over.
    ///
    /// For a client that has just told its host to send it no more frames
    /// than it decodes: what waits from before is no more use than it ever
    /// was, and the spacing is for a client that nothing else helps.
    pub(crate) fn catch_up_anew(&mut self) {
        self.catch_ups = CatchUps::new();
    }

    /// Lets `frame` wait behind the others.
    pub(crate) fn push(&mut self, frame: Waiting) {
        self.bytes = self.bytes.saturating_add(frame.bytes);
        self.frames.push_back(frame);
    }

    /// What the client does at `now`, when a keyframe it asks for takes
    /// `round_trip` to come, if that is known.
    ///
    /// A client that is later than [`LATE_AFTER`] goes on from the newest
    /// keyframe that waits, which costs nothing but the frames before it.
    /// If none waits behind the frame it is about to decode, it leaves out
    /// every frame and asks for a keyframe, but only once it is later than
    /// that by the time the keyframe takes to come, and not again before
    /// the stream has moved on by a second; by twice as long each time it
    /// falls behind again before it may. Meanwhile it decodes the frames in
    /// order.
    pub(crate) fn next(&mut self, now: Instant, round_trip: Option<Duration>) -> Next {
        let mut next = Next::default();
        let lateness = self.lateness(now);
        if self.is_behind(now) {
            if let Some(place) = self.newest_keyframe() {
                next.left_out = self.leave_out(place);
            } else if lateness > LATE_AFTER + round_trip.unwrap_or_default()
                && let Some(newest) = self.frames.back()
                && self.catch_ups.may_catch_up(newest.packet.frame.pts)
            {
                next.left_out = self.leave_out(self.frames.len());
                next.needs_keyframe = true;
            }
        }
        next.frame = self.frames.pop_front();
        if let Some(frame) = &next.frame {
            self.bytes = self.bytes.saturating_sub(frame.bytes);
        }
        next
    }

    /// How late the client is: how long the frame it is about to decode
    /// has waited, but no more than the newest frame that waits is ahead
    /// of it in the stream. Leaving frames out to show one that is not
    /// much newer would gain nothing.
    ///
    /// Once no more may wait here, frames wait in the transport too, and
    /// the newest one here is not the newest there is.
    fn lateness(&self, now: Instant) -> Duration {
        let (Some(oldest), Some(newest)) = (self.frames.front(), self.frames.back()) else {
            return Duration::ZERO;
        };
        let waited = now.saturating_duration_since(oldest.arrival.received);
        if self.is_full() {
            return waited;
        }
        let ahead = newest
            .packet
            .frame
            .pts
            .saturating_sub(oldest.packet.frame.pts);
        waited.min(ahead)
    }

    /// The place of the newest keyframe that waits behind the oldest frame,
    /// if one does.
    fn newest_keyframe(&self) -> Option<usize> {
        let oldest = self.frames.front()?.packet.sequence;
        let (place, _) = self
            .frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.packet.frame.keyframe && frame.packet.sequence > oldest)
            .max_by_key(|(_, frame)| frame.packet.sequence)?;
        Some(place)
    }

    /// Leaves out the `count` oldest frames.
    fn leave_out(&mut self, count: usize) -> Vec<LeftOut> {
        self.frames
            .drain(..count)
            .map(|frame| {
                self.bytes = self.bytes.saturating_sub(frame.bytes);
                LeftOut {
                    sequence: frame.packet.sequence,
                    keyframe: frame.packet.frame.keyframe,
                }
            })
            .collect()
    }
}

/// When a client may next leave every frame out and ask for a keyframe.
///
/// It is measured in the time of the stream, the timestamps of its frames,
/// which a client that falls behind sees go by as fast as its host
/// captures.
#[derive(Debug)]
struct CatchUps {
    /// Where the stream stood at the last one: the timestamp of the newest
    /// frame that was left out.
    last: Option<Duration>,
    /// How far the stream has to move on from there before the next one.
    spacing: Duration,
    /// Whether the client fell behind again before it could catch up.
    held: bool,
}

impl CatchUps {
    const fn new() -> Self {
        Self {
            last: None,
            spacing: FIRST_SPACING,
            held: false,
        }
    }

    /// Whether the client may catch up now that the newest frame is stamped
    /// `stream`. If it may, it is taken to do so.
    fn may_catch_up(&mut self, stream: Duration) -> bool {
        let soon = |last: Duration| stream.saturating_sub(last) < self.spacing;
        if self.last.is_some_and(soon) {
            self.held = true;
            return false;
        }
        // One that could not keep up even for so long is slower than its
        // stream: each keyframe would only buy it the same again.
        self.spacing = if self.held {
            self.spacing.saturating_mul(2).min(LONGEST_SPACING)
        } else {
            FIRST_SPACING
        };
        self.held = false;
        self.last = Some(stream);
        true
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Codec, EncodedFrame};

    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const KEY: bool = true;
    const DELTA: bool = false;

    /// The frame numbered `sequence`, captured at `pts` and arrived at
    /// `received`.
    fn frame(sequence: u64, keyframe: bool, pts: Duration, received: Instant) -> Waiting {
        let frame = EncodedFrame {
            codec: Codec::H264,
            keyframe,
            pts,
            data: vec![0; 10].into(),
        };
        Waiting {
            packet: VideoPacket {
                sequence,
                independent_from: if keyframe { 0 } else { sequence },
                sent: pts,
                frame,
            },
            arrival: Arrival {
                host: Duration::ZERO,
                way: None,
                received,
            },
            bytes: 10,
        }
    }

    /// A backlog of frames 20 ms apart in the stream, numbered from
    /// `first`, that all arrived at `received`; keyframes where `kinds`
    /// says.
    fn backlog_of(first: u64, kinds: &[bool], received: Instant) -> Backlog {
        let mut backlog = Backlog::new();
        for (sequence, &keyframe) in (first..).zip(kinds) {
            let pts = 20 * MS * u32::try_from(sequence).unwrap();
            backlog.push(frame(sequence, keyframe, pts, received));
        }
        backlog
    }

    /// The numbers of the frames `backlog` gives to decode at `now`, until
    /// none waits, and what it left out.
    fn decoded(backlog: &mut Backlog, now: Instant) -> (Vec<u64>, Vec<u64>, bool) {
        let (mut decoded, mut left_out, mut needs_keyframe) = (Vec::new(), Vec::new(), false);
        loop {
            let next = backlog.next(now, None);
            left_out.extend(next.left_out.iter().map(|frame| frame.sequence));
            needs_keyframe |= next.needs_keyframe;
            let Some(frame) = next.frame else { break };
            decoded.push(frame.packet.sequence);
        }
        (decoded, left_out, needs_keyframe)
    }

    #[test]
    fn frames_that_have_not_waited_long_are_decoded_in_order() {
        let arrived = Instant::now();
        let mut backlog = backlog_of(0, &[KEY, DELTA, DELTA, KEY, DELTA], arrived);

        let (decoded, left_out, needs_keyframe) = decoded(&mut backlog, arrived + 90 * MS);

        assert_eq!(decoded, [0, 1, 2, 3, 4]);
        assert_eq!((left_out, needs_keyframe), (vec![], false));
    }

    #[test]
    fn a_frame_that_waited_long_with_nothing_much_newer_behind_it_is_decoded() {
        let arrived = Instant::now();
        // 80 ms of the stream, which arrived a second ago.
        let mut backlog = backlog_of(0, &[KEY, DELTA, DELTA, DELTA, DELTA], arrived);

        let (decoded, left_out, _) = decoded(&mut backlog, arrived + 1_000 * MS);

        assert_eq!(decoded, [0, 1, 2, 3, 4]);
        assert_eq!(left_out, Vec::<u64>::new());
    }

    #[test]
    fn a_client_that_falls_behind_goes_on_from_the_newest_keyframe_that_waits() {
        let arrived = Instant::now();
        let kinds = [KEY, DELTA, KEY, DELTA, DELTA, KEY, DELTA, DELTA];
        let mut backlog = backlog_of(0, &kinds, arrived);

        let next = backlog.next(arrived + 200 * MS, None);

        let left_out: Vec<_> = next.left_out.iter().map(|frame| frame.sequence).collect();
        assert_eq!(left_out, [0, 1, 2, 3, 4]);
        assert!(!next.needs_keyframe);
        assert_eq!(next.frame.unwrap().packet.sequence, 5);
        // The rest is no later than the bound.
        let (decoded, left_out, _) = decoded(&mut backlog, arrived + 200 * MS);
        assert_eq!((decoded, left_out), (vec![6, 7], vec![]));
    }

    #[test]
    fn a_client_that_falls_behind_without_a_keyframe_waiting_leaves_all_out_and_needs_one() {
        let arrived = Instant::now();
        let mut backlog = backlog_of(10, &[DELTA; 8], arrived);

        let next = backlog.next(arrived + 200 * MS, None);

        assert_eq!(next.left_out.len(), 8);
        assert!(next.needs_keyframe);
        assert!(next.frame.is_none());
        assert!(backlog.is_empty());
    }

    #[test]
    fn a_keyframe_that_takes_a_round_trip_to_come_is_asked_for_only_when_that_late() {
        let arrived = Instant::now();
        let round_trip = Some(260 * MS);
        // A burst of frames that waited for one that was sent again.
        let mut backlog = backlog_of(0, &[DELTA; 30], arrived);

        let next = backlog.next(arrived + 300 * MS, round_trip);
        assert_eq!((next.left_out.len(), next.needs_keyframe), (0, false));

        let next = backlog.next(arrived + 361 * MS, round_trip);
        assert_eq!((next.left_out.len(), next.needs_keyframe), (29, true));
    }

    #[test]
    fn a_client_that_falls_behind_again_soon_waits_longer_each_time_before_it_asks_again() {
        let arrived = Instant::now();
        let late = arrived + 1_000 * MS;
        let mut backlog = Backlog::new();
        // Whether the client asks for a keyframe for eight frames that
        // follow the stream from `first`.
        let mut asks = |first: u64| {
            let mut asked = false;
            for sequence in first..first + 8 {
                let pts = 20 * MS * u32::try_from(sequence).unwrap();
                backlog.push(frame(sequence, DELTA, pts, arrived));
            }
            while !backlog.is_empty() {
                asked |= backlog.next(late, None).needs_keyframe;
            }
            asked
        };

        // From where it caught up, at the frame stamped 140 ms: not before
        // a second of the stream, then two, then four.
        assert!(asks(0));
        assert!(!asks(50 - 8));
        assert!(asks(50));
        assert!(!asks(150 - 8));
        assert!(asks(150));
        assert!(!asks(350 - 8));
        assert!(asks(350));
    }

    #[test]
    fn a_client_that_catches_up_anew_asks_again_at_once() {
        let arrived = Instant::now();
        let late = arrived + 1_000 * MS;
        let mut backlog = backlog_of(0, &[DELTA; 8], arrived);
        assert!(backlog.is_behind(late));
        assert!(backlog.next(late, None).needs_keyframe);

        // Behind again at once: it would decode in order for a second of
        // the stream, unless it catches up anew.
        let mut backlog_again = |anew: bool| {
            for sequence in 8..16 {
                let pts = 20 * MS * u32::try_from(sequence).unwrap();
                backlog.push(frame(sequence, DELTA, pts, arrived));
            }
            if anew {
                backlog.catch_up_anew();
            }
            let asked = backlog.next(late, None).needs_keyframe;
            while !backlog.is_empty() {
                backlog.next(late, None);
            }
            asked
        };
        assert!(!backlog_again(false));
        assert!(backlog_again(true));
    }

    #[test]
    fn a_client_is_behind_by_the_measure_it_catches_up_by() {
        let arrived = Instant::now();
        let backlog = backlog_of(0, &[KEY, DELTA, DELTA, DELTA, DELTA, DELTA, DELTA], arrived);

        assert!(!backlog.is_behind(arrived + LATE_AFTER));
        assert!(backlog.is_behind(arrived + LATE_AFTER + MS));
        // A second late, but with nothing much newer behind it.
        let short = backlog_of(0, &[KEY, DELTA, DELTA], arrived);
        assert!(!short.is_behind(arrived + 1_000 * MS));
    }

    #[test]
    fn the_wait_before_asking_again_has_a_limit_and_starts_over_for_a_client_that_kept_up() {
        let mut catch_ups = CatchUps::new();
        let second = |seconds: u32| 1_000 * MS * seconds;
        let mut stream = Duration::ZERO;
        assert!(catch_ups.may_catch_up(stream));
        for _ in 0..10 {
            assert!(!catch_ups.may_catch_up(stream));
            stream += catch_ups.spacing;
            assert!(catch_ups.may_catch_up(stream));
        }
        assert_eq!(catch_ups.spacing, LONGEST_SPACING);

        // Caught up, then never behind until long after.
        stream += second(60);
        assert!(catch_ups.may_catch_up(stream));
        assert_eq!(catch_ups.spacing, FIRST_SPACING);
    }

    #[test]
    fn once_no_more_frames_may_wait_the_wait_alone_says_how_late_a_client_is() {
        let arrived = Instant::now();
        let mut backlog = Backlog::new();
        // Frames a millisecond apart in the stream, more than may wait.
        for sequence in 0..u64::try_from(MOST_FRAMES).unwrap() {
            let pts = MS * u32::try_from(sequence).unwrap();
            backlog.push(frame(sequence, KEY, pts, arrived));
        }
        assert!(backlog.is_full());

        let next = backlog.next(arrived + 200 * MS, None);

        assert_eq!(next.left_out.len(), MOST_FRAMES - 1);
        assert!(!backlog.is_full());
    }

    #[test]
    fn the_frames_that_wait_are_bounded_by_their_number_and_their_size() {
        let arrived = Instant::now();
        let mut backlog = Backlog::new();
        let mut large = frame(0, KEY, Duration::ZERO, arrived);
        large.bytes = MOST_BYTES - 1;
        backlog.push(large);
        assert!(!backlog.is_full());

        backlog.push(frame(1, DELTA, MS, arrived));
        assert!(backlog.is_full());

        backlog.next(arrived, None);
        assert!(!backlog.is_full());
    }
}
