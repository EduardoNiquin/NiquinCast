//! The way of a frame to this client, stage by stage.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many frames a decoder is taken to hold at most. One that is later
/// than this is of no use to a stream that is watched as it happens.
const HELD_AT_MOST: usize = 16;

/// What is known of the way of a frame when it arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Arrival {
    /// From its capture until its host handed it to the transport.
    pub(crate) host: Duration,
    /// From there until it arrived, once the clock of the host is related
    /// to the one of this client.
    pub(crate) network: Option<Duration>,
    /// When it arrived.
    pub(crate) received: Instant,
}

/// The way of a frame that is ready to be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Journey {
    pub(crate) arrival: Arrival,
    /// When its picture came out of the decoder.
    pub(crate) decoded: Instant,
}

/// How long a frame spent in each stage, from its capture until it was
/// shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stages {
    /// In its host: captured, encoded and waiting to be sent.
    pub(crate) host: Duration,
    /// On the way from the host.
    pub(crate) network: Duration,
    /// Waiting for the decoder and inside it.
    pub(crate) decode: Duration,
    /// Waiting to be shown and being shown.
    pub(crate) present: Duration,
}

impl Journey {
    /// The stages of a frame whose presentation ended at `presented`, if
    /// the time it spent on the way from its host is known.
    pub(crate) fn shown_at(&self, presented: Instant) -> Option<Stages> {
        let arrival = self.arrival;
        Some(Stages {
            host: arrival.host,
            network: arrival.network?,
            decode: self.decoded.saturating_duration_since(arrival.received),
            present: presented.saturating_duration_since(self.decoded),
        })
    }
}

impl Stages {
    /// From the capture of the frame until it was shown.
    pub(crate) fn total(&self) -> Duration {
        self.host + self.network + self.decode + self.present
    }
}

/// The arrivals of the frames a decoder holds.
///
/// A decoder may give the picture of an earlier frame than the one it was
/// just given. The picture says which by its timestamp, and here is when
/// that frame arrived.
#[derive(Debug, Default)]
pub(crate) struct InDecoder {
    /// Timestamp and arrival of each frame, oldest first.
    held: VecDeque<(Duration, Arrival)>,
}

impl InDecoder {
    /// Takes note that the decoder was given the frame stamped
    /// `timestamp`.
    pub(crate) fn took(&mut self, timestamp: Duration, arrival: Arrival) {
        if self.held.len() == HELD_AT_MOST {
            self.held.pop_front();
        }
        self.held.push_back((timestamp, arrival));
    }

    /// The arrival of the frame stamped `timestamp`, whose picture the
    /// decoder gave. Earlier frames it gave no picture of are forgotten.
    pub(crate) fn gave(&mut self, timestamp: Duration) -> Option<Arrival> {
        while let Some(&(held, arrival)) = self.held.front() {
            if held > timestamp {
                break;
            }
            self.held.pop_front();
            if held == timestamp {
                return Some(arrival);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn arrival(host: Duration, network: Option<Duration>, received: Instant) -> Arrival {
        Arrival {
            host,
            network,
            received,
        }
    }

    #[test]
    fn the_stages_of_a_frame_add_up_to_its_way() {
        let received = Instant::now();
        let journey = Journey {
            arrival: arrival(4 * MS, Some(30 * MS), received),
            decoded: received + 6 * MS,
        };

        let stages = journey.shown_at(received + 15 * MS).unwrap();

        let expected = Stages {
            host: 4 * MS,
            network: 30 * MS,
            decode: 6 * MS,
            present: 9 * MS,
        };
        assert_eq!(stages, expected);
        assert_eq!(stages.total(), 49 * MS);
    }

    #[test]
    fn a_way_is_not_known_while_the_clocks_are_not_related() {
        let received = Instant::now();
        let journey = Journey {
            arrival: arrival(4 * MS, None, received),
            decoded: received,
        };

        assert_eq!(journey.shown_at(received + MS), None);
    }

    #[test]
    fn a_picture_that_comes_at_once_is_of_the_frame_just_given() {
        let now = Instant::now();
        let mut decoder = InDecoder::default();

        for frame in 0..3 {
            let arrived = arrival(frame * MS, None, now);
            decoder.took(frame * 16 * MS, arrived);
            assert_eq!(decoder.gave(frame * 16 * MS), Some(arrived));
        }
    }

    #[test]
    fn a_picture_that_comes_late_is_of_the_frame_it_names() {
        let now = Instant::now();
        let arrived = |frame: u32| arrival(frame * MS, None, now + frame * MS);
        let mut decoder = InDecoder::default();

        // A decoder that is a frame late: given the second frame, it
        // gives the picture of the first.
        decoder.took(Duration::ZERO, arrived(0));
        decoder.took(16 * MS, arrived(1));
        assert_eq!(decoder.gave(Duration::ZERO), Some(arrived(0)));
        decoder.took(32 * MS, arrived(2));
        assert_eq!(decoder.gave(16 * MS), Some(arrived(1)));
    }

    #[test]
    fn frames_that_gave_no_picture_are_forgotten() {
        let now = Instant::now();
        let mut decoder = InDecoder::default();
        for frame in 0..4 {
            decoder.took(frame * 16 * MS, arrival(frame * MS, None, now));
        }

        assert_eq!(decoder.gave(32 * MS), Some(arrival(2 * MS, None, now)));
        // The two before it are gone, and what came out does not come
        // out twice.
        assert_eq!(decoder.gave(16 * MS), None);
        assert_eq!(decoder.gave(32 * MS), None);
        assert_eq!(decoder.gave(48 * MS), Some(arrival(3 * MS, None, now)));
    }

    #[test]
    fn a_picture_of_no_frame_that_is_held_has_no_arrival() {
        let now = Instant::now();
        let mut decoder = InDecoder::default();
        decoder.took(16 * MS, arrival(MS, None, now));

        assert_eq!(decoder.gave(8 * MS), None);
        // The frame that is held is still there for its own picture.
        assert_eq!(decoder.gave(16 * MS), Some(arrival(MS, None, now)));
    }

    #[test]
    fn a_decoder_that_gives_nothing_is_not_remembered_without_end() {
        let now = Instant::now();
        let mut decoder = InDecoder::default();
        let frames = u32::try_from(HELD_AT_MOST).unwrap() + 4;

        for frame in 0..frames {
            decoder.took(frame * MS, arrival(Duration::ZERO, None, now));
        }

        assert_eq!(decoder.held.len(), HELD_AT_MOST);
        assert_eq!(decoder.gave(3 * MS), None);
        assert!(decoder.gave(4 * MS).is_some());
    }
}
