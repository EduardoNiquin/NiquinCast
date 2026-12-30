//! The way of a frame to this client, stage by stage.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use cast_render::Shown;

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
    pub(crate) way: Option<Way>,
    /// When it arrived.
    pub(crate) received: Instant,
}

/// The time a frame spent on the way from its host, in two parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Way {
    /// What the way takes at its fastest: half the shortest round trip to
    /// the host.
    pub(crate) path: Duration,
    /// What it took beyond that: waiting behind other data, at either end
    /// or on the way, being sent at the rate of the link, and being sent
    /// again where it was lost.
    pub(crate) queue: Duration,
}

impl Way {
    /// The `network` time of a frame, split by the shortest `round_trip`
    /// to its host.
    ///
    /// The clocks are related by that round trip, so a frame that went as
    /// fast as its quickest answer took half of it. One that seems to have
    /// gone faster took its whole time on the path.
    pub(crate) fn split(network: Duration, round_trip: Duration) -> Self {
        let path = (round_trip / 2).min(network);
        Self {
            path,
            queue: network.saturating_sub(path),
        }
    }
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
    /// On the way from the host, at the fastest the way goes.
    pub(crate) path: Duration,
    /// On the way from the host, beyond that.
    pub(crate) queue: Duration,
    /// Waiting for the decoder and inside it.
    pub(crate) decode: Duration,
    /// Waiting for the renderer and inside it, until it had taken the
    /// frame.
    pub(crate) present: Duration,
    /// From there until the display refreshed next, or until it was shown if
    /// the system does not say how often that is. None where it does not say
    /// when a frame reached the screen.
    pub(crate) screen: Option<Duration>,
    /// The whole refreshes that went by after that one before the frame was
    /// shown: the desktop was still putting it together with what else is on
    /// the screen, or had other frames before it. None where the system does
    /// not say how often the display refreshes.
    pub(crate) desktop: Option<Duration>,
}

impl Journey {
    /// The stages of a frame that the renderer had taken at `presented`,
    /// and that reached the screen as `shown` says if that is known, if the
    /// time it spent on the way from its host is known.
    pub(crate) fn shown_at(&self, presented: Instant, shown: Option<Shown>) -> Option<Stages> {
        let arrival = self.arrival;
        let way = arrival.way?;
        let waited = shown.map(|shown| shown.at.saturating_duration_since(presented));
        let every = shown.and_then(|shown| shown.every);
        let desktop = waited
            .zip(every)
            .map(|(waited, every)| whole_refreshes(waited, every));
        Some(Stages {
            host: arrival.host,
            path: way.path,
            queue: way.queue,
            decode: self.decoded.saturating_duration_since(arrival.received),
            present: presented.saturating_duration_since(self.decoded),
            screen: waited.map(|waited| waited.saturating_sub(desktop.unwrap_or_default())),
            desktop,
        })
    }
}

/// How much of `waited` was whole refreshes of a display on which one lasts
/// `every`.
fn whole_refreshes(waited: Duration, every: Duration) -> Duration {
    let since_the_first = waited.as_nanos().checked_rem(every.as_nanos());
    let since_the_first = since_the_first.and_then(|nanos| u64::try_from(nanos).ok());
    since_the_first.map_or(Duration::ZERO, |nanos| {
        waited.saturating_sub(Duration::from_nanos(nanos))
    })
}

impl Stages {
    /// From the capture of the frame until it was shown: on the screen
    /// where that is known, and in the renderer otherwise.
    pub(crate) fn total(&self) -> Duration {
        self.host
            + self.path
            + self.queue
            + self.decode
            + self.present
            + self.screen.unwrap_or_default()
            + self.desktop.unwrap_or_default()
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

    fn arrival(host: Duration, way: Option<Way>, received: Instant) -> Arrival {
        Arrival {
            host,
            way,
            received,
        }
    }

    /// The first frame, on the screen `at` a refresh, of which one lasts
    /// `every`.
    fn shown(at: Instant, every: Option<Duration>) -> Shown {
        Shown {
            frame: 1,
            at,
            every,
        }
    }

    #[test]
    fn the_stages_of_a_frame_add_up_to_its_way() {
        let received = Instant::now();
        let way = Way::split(30 * MS, 40 * MS);
        let journey = Journey {
            arrival: arrival(4 * MS, Some(way), received),
            decoded: received + 6 * MS,
        };

        let shown = shown(received + 23 * MS, None);
        let stages = journey.shown_at(received + 15 * MS, Some(shown)).unwrap();

        let expected = Stages {
            host: 4 * MS,
            path: 20 * MS,
            queue: 10 * MS,
            decode: 6 * MS,
            present: 9 * MS,
            screen: Some(8 * MS),
            desktop: None,
        };
        assert_eq!(stages, expected);
        assert_eq!(stages.total(), 57 * MS);
    }

    #[test]
    fn whole_refreshes_that_a_frame_waited_are_the_desktops() {
        let taken = Instant::now();
        let journey = Journey {
            arrival: arrival(MS, Some(Way::split(MS, 2 * MS)), taken),
            decoded: taken,
        };
        for (waited, screen, desktop) in [(9, 9, 0), (12, 2, 10), (35, 5, 30)] {
            let shown = shown(taken + waited * MS, Some(10 * MS));

            let stages = journey.shown_at(taken, Some(shown)).unwrap();

            assert_eq!(stages.screen, Some(screen * MS), "of {waited} ms");
            assert_eq!(stages.desktop, Some(desktop * MS), "of {waited} ms");
            assert_eq!(stages.total(), (2 + waited) * MS);
        }
    }

    #[test]
    fn the_way_of_a_frame_ends_in_the_renderer_where_the_screen_is_not_known() {
        let received = Instant::now();
        let journey = Journey {
            arrival: arrival(4 * MS, Some(Way::split(30 * MS, 40 * MS)), received),
            decoded: received + 6 * MS,
        };

        let stages = journey.shown_at(received + 15 * MS, None).unwrap();

        assert_eq!(stages.screen, None);
        assert_eq!(stages.total(), 49 * MS);
    }

    #[test]
    fn a_way_is_half_the_fastest_round_trip_and_the_rest_is_queue() {
        let way = Way::split(160 * MS, 260 * MS);

        assert_eq!(way.path, 130 * MS);
        assert_eq!(way.queue, 30 * MS);
    }

    #[test]
    fn a_frame_that_seems_faster_than_the_path_spent_its_time_on_it() {
        // The round trip it is split by is an estimate. What the frame
        // took is not lost to it.
        let way = Way::split(100 * MS, 260 * MS);

        assert_eq!(way.path, 100 * MS);
        assert_eq!(way.queue, Duration::ZERO);
    }

    #[test]
    fn a_way_is_not_known_while_the_clocks_are_not_related() {
        let received = Instant::now();
        let journey = Journey {
            arrival: arrival(4 * MS, None, received),
            decoded: received,
        };

        assert_eq!(
            journey.shown_at(received + MS, Some(shown(received + 2 * MS, None))),
            None
        );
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
