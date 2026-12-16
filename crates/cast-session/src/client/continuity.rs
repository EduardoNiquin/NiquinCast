//! Which frames of a stream can be decoded, by the numbers they arrive with.

/// Follows the frames of a stream by their numbers, and knows whether the
/// one that arrives can be decoded.
#[derive(Debug)]
pub(crate) struct Continuity {
    /// Number of the oldest frame still worth decoding.
    next: u64,
    /// Whether a frame that later ones depend on is missing: nothing can
    /// be decoded until a keyframe comes.
    broken: bool,
    /// Frames that never arrived, arrived too late or could not be decoded.
    pub(crate) lost: u64,
}

/// Where a frame that arrives stands in its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    /// A newer frame arrived before it.
    Late,
    /// Every frame it depends on was decoded.
    Decodable,
    /// A frame it depends on is missing.
    Undecodable,
}

impl Continuity {
    /// A stream of which no frame has arrived. It has nothing to go on
    /// from, so it starts where a broken one stands: at a keyframe.
    pub(crate) const fn starting() -> Self {
        Self {
            next: 0,
            broken: true,
            lost: 0,
        }
    }

    /// Takes note of the frame numbered `sequence`, and says where it
    /// stands.
    pub(crate) fn arrival(&mut self, sequence: u64, keyframe: bool) -> Standing {
        if sequence < self.next {
            return Standing::Late;
        }
        let missing = sequence - self.next;
        // A host can number a frame as it likes: the count stops where
        // its type does.
        self.lost = self.lost.saturating_add(missing);
        self.next = sequence.saturating_add(1);
        // A keyframe depends on nothing: the stream goes on from it,
        // whatever is missing before it.
        self.broken = !keyframe && (self.broken || missing > 0);
        if self.broken {
            self.lost = self.lost.saturating_add(1);
            Standing::Undecodable
        } else {
            Standing::Decodable
        }
    }

    /// Takes note that the frame that just arrived could not be decoded
    /// after all.
    pub(crate) fn broke(&mut self) {
        self.broken = true;
        self.lost = self.lost.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a stream makes of frames that arrive as `arrivals` say: the
    /// number of each and whether it is a keyframe.
    fn standings(arrivals: &[(u64, bool)]) -> (Vec<Standing>, u64) {
        let mut stream = Continuity::starting();
        let standings = arrivals
            .iter()
            .map(|&(sequence, keyframe)| stream.arrival(sequence, keyframe))
            .collect();
        (standings, stream.lost)
    }

    const KEY: bool = true;
    const DELTA: bool = false;

    #[test]
    fn frames_that_follow_each_other_can_all_be_decoded() {
        let (standings, lost) = standings(&[(0, KEY), (1, DELTA), (2, DELTA)]);

        assert_eq!(standings, [Standing::Decodable; 3]);
        assert_eq!(lost, 0);
    }

    #[test]
    fn after_a_missing_frame_nothing_can_be_decoded_until_a_keyframe() {
        let arrivals = [(0, KEY), (2, DELTA), (3, DELTA), (4, KEY), (5, DELTA)];

        let (standings, lost) = standings(&arrivals);

        assert_eq!(
            standings,
            [
                Standing::Decodable,
                Standing::Undecodable,
                Standing::Undecodable,
                Standing::Decodable,
                Standing::Decodable,
            ]
        );
        // The one that never came, and the two that were of no use.
        assert_eq!(lost, 3);
    }

    #[test]
    fn a_keyframe_can_be_decoded_whatever_is_missing_before_it() {
        let (standings, lost) = standings(&[(3, KEY), (4, DELTA)]);

        assert_eq!(standings, [Standing::Decodable; 2]);
        assert_eq!(lost, 3);
    }

    #[test]
    fn a_stream_that_does_not_start_with_a_keyframe_waits_for_one() {
        let (standings, _) = standings(&[(0, DELTA), (1, KEY)]);

        assert_eq!(standings, [Standing::Undecodable, Standing::Decodable]);
    }

    #[test]
    fn a_frame_that_arrives_after_a_newer_one_is_late_and_counted_once() {
        let (standings, lost) = standings(&[(0, KEY), (2, KEY), (1, DELTA)]);

        assert_eq!(
            standings,
            [Standing::Decodable, Standing::Decodable, Standing::Late]
        );
        assert_eq!(lost, 1);
    }

    #[test]
    fn a_host_that_numbers_a_frame_with_the_last_number_there_is_breaks_no_count() {
        let mut stream = Continuity::starting();
        stream.arrival(0, KEY);

        // Every number in between counts as lost, and this frame with
        // them: it depends on one that is missing.
        assert_eq!(stream.arrival(u64::MAX, DELTA), Standing::Undecodable);
        assert_eq!(stream.lost, u64::MAX);

        stream.broke();
        assert_eq!(stream.arrival(u64::MAX, DELTA), Standing::Undecodable);
        assert_eq!(stream.lost, u64::MAX);
    }

    #[test]
    fn a_frame_that_fails_to_decode_breaks_the_stream_like_a_missing_one() {
        let mut stream = Continuity::starting();
        stream.arrival(0, KEY);
        stream.arrival(1, DELTA);

        stream.broke();

        assert_eq!(stream.arrival(2, DELTA), Standing::Undecodable);
        assert_eq!(stream.arrival(3, KEY), Standing::Decodable);
        assert_eq!(stream.lost, 2);
    }
}
