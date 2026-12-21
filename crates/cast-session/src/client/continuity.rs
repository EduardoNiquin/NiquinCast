//! Which frames of a stream can be decoded, by the numbers they arrive with.

/// Follows the frames of a stream by their numbers, and knows whether the
/// one that arrives can be decoded.
#[derive(Debug)]
pub(crate) struct Continuity {
    /// Number of the oldest frame still worth decoding.
    next: u64,
    /// Why a frame that later ones depend on is missing, if one is:
    /// nothing can be decoded until a frame that does not depend on it.
    broken: Option<Break>,
    /// Frames that never arrived, arrived too late or could not be decoded.
    pub(crate) lost: u64,
    /// Frames the client left out to catch up, and those it could not
    /// decode for want of one it left out.
    pub(crate) skipped: u64,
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

/// What a client asks its host for, to go on with a stream that broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// A frame that depends on no frame from this number on, which the
    /// client lacks, or a keyframe.
    IndependentFrom(u64),
    /// A keyframe: nothing else will do.
    Keyframe,
}

/// Why a frame that later ones depend on is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    /// The frames from `since` on are missing: one never arrived, or the
    /// client left it out to catch up. Every frame before them was
    /// decoded, so a frame independent of them can be.
    Missing { since: u64, left_out: bool },
    /// A frame could not be decoded, or none has been yet: only a keyframe
    /// is sure to be.
    Undecoded,
}

impl Continuity {
    /// A stream of which no frame has arrived. It has nothing to go on
    /// from, so it starts where a broken one stands: at a keyframe.
    pub(crate) const fn starting() -> Self {
        Self {
            next: 0,
            broken: Some(Break::Undecoded),
            lost: 0,
            skipped: 0,
        }
    }

    /// Takes note of the frame numbered `sequence`, which depends on no
    /// frame from `independent_from` on (zero for a keyframe), and says
    /// where it stands.
    pub(crate) fn arrival(&mut self, sequence: u64, independent_from: u64) -> Standing {
        if sequence < self.next {
            return Standing::Late;
        }
        let missing = sequence - self.next;
        // A host can number a frame as it likes: the count stops where
        // its type does.
        self.lost = self.lost.saturating_add(missing);
        if missing > 0 {
            // Whatever was missing before, the frames after these depend
            // on one that was lost, not left out.
            self.broken = match self.broken {
                None => Some(Break::Missing {
                    since: self.next,
                    left_out: false,
                }),
                Some(Break::Missing { since, .. }) => Some(Break::Missing {
                    since,
                    left_out: false,
                }),
                undecoded => undecoded,
            };
        }
        self.next = sequence.saturating_add(1);
        // A frame that depends on none of the frames the stream lacks goes
        // on from them: a keyframe depends on none at all.
        let mends = match self.broken {
            None => true,
            Some(Break::Missing { since, .. }) => independent_from <= since,
            Some(Break::Undecoded) => independent_from == 0,
        };
        if mends {
            self.broken = None;
            return Standing::Decodable;
        }
        match self.broken {
            Some(Break::Missing { left_out: true, .. }) => {
                self.skipped = self.skipped.saturating_add(1);
            }
            _ => self.lost = self.lost.saturating_add(1),
        }
        Standing::Undecodable
    }

    /// Takes note that the client left out the frame numbered `sequence`
    /// instead of decoding it. The frames after it cannot be decoded
    /// either, until one that does not depend on it.
    pub(crate) fn left_out(&mut self, sequence: u64, independent_from: u64) {
        // One that was late or could not be decoded anyway is counted as
        // such already.
        if self.arrival(sequence, independent_from) == Standing::Decodable {
            self.skipped = self.skipped.saturating_add(1);
            self.broken = Some(Break::Missing {
                since: sequence,
                left_out: true,
            });
        }
    }

    /// Takes note that the frame that just arrived could not be decoded
    /// after all.
    pub(crate) fn broke(&mut self) {
        self.broken = Some(Break::Undecoded);
        self.lost = self.lost.saturating_add(1);
    }

    /// What the client asks for to go on, if the stream is broken.
    pub(crate) const fn wanted(&self) -> Option<Wanted> {
        match self.broken {
            None => None,
            // Independent of every frame there is: a keyframe.
            Some(Break::Missing { since: 0, .. } | Break::Undecoded) => Some(Wanted::Keyframe),
            Some(Break::Missing { since, .. }) => Some(Wanted::IndependentFrom(since)),
        }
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
            .map(|&(sequence, keyframe)| stream.arrival(sequence, independence(sequence, keyframe)))
            .collect();
        (standings, stream.lost)
    }

    /// What a frame is independent from, as a host says it of a keyframe
    /// and of a frame that may depend on every one before it.
    fn independence(sequence: u64, keyframe: bool) -> u64 {
        if keyframe { 0 } else { sequence }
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
    fn a_frame_independent_of_the_missing_ones_goes_on_from_them() {
        let mut stream = Continuity::starting();
        stream.arrival(0, 0);
        stream.arrival(1, 1);

        // Frames 2 and 3 never come; 4 depends on them.
        assert_eq!(stream.arrival(4, 4), Standing::Undecodable);
        assert_eq!(stream.wanted(), Some(Wanted::IndependentFrom(2)));
        // One that depends on frame 3 or later does not mend the stream.
        assert_eq!(stream.arrival(5, 3), Standing::Undecodable);
        // One that depends on nothing from 2 on does.
        assert_eq!(stream.arrival(6, 2), Standing::Decodable);
        assert_eq!(stream.wanted(), None);
        assert_eq!(stream.arrival(7, 7), Standing::Decodable);
        assert_eq!(stream.lost, 4);
    }

    #[test]
    fn a_frame_independent_of_the_missing_ones_may_fill_their_gap_itself() {
        let mut stream = Continuity::starting();
        stream.arrival(0, 0);

        // Frames 1 and 2 never come, and 3 does not depend on them.
        assert_eq!(stream.arrival(3, 1), Standing::Decodable);
        assert_eq!(stream.lost, 2);
    }

    #[test]
    fn a_keyframe_can_be_decoded_whatever_is_missing_before_it() {
        let (standings, lost) = standings(&[(3, KEY), (4, DELTA)]);

        assert_eq!(standings, [Standing::Decodable; 2]);
        assert_eq!(lost, 3);
    }

    #[test]
    fn a_stream_that_does_not_start_with_a_keyframe_waits_for_one() {
        let mut stream = Continuity::starting();

        // Nothing was decoded before, so no frame but a keyframe is
        // independent of enough.
        assert_eq!(stream.arrival(0, 1), Standing::Undecodable);
        assert_eq!(stream.wanted(), Some(Wanted::Keyframe));
        assert_eq!(stream.arrival(1, 0), Standing::Decodable);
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
        stream.arrival(0, 0);

        // Every number in between counts as lost, and this frame with
        // them: it depends on one that is missing.
        assert_eq!(stream.arrival(u64::MAX, u64::MAX), Standing::Undecodable);
        assert_eq!(stream.lost, u64::MAX);

        stream.broke();
        assert_eq!(stream.arrival(u64::MAX, u64::MAX), Standing::Undecodable);
        assert_eq!(stream.lost, u64::MAX);
    }

    #[test]
    fn a_frame_that_fails_to_decode_breaks_the_stream_until_a_keyframe() {
        let mut stream = Continuity::starting();
        stream.arrival(0, 0);
        stream.arrival(1, 1);

        stream.broke();

        // A decoder that failed is in no state to be trusted with less.
        assert_eq!(stream.wanted(), Some(Wanted::Keyframe));
        assert_eq!(stream.arrival(2, 1), Standing::Undecodable);
        assert_eq!(stream.arrival(3, 0), Standing::Decodable);
        assert_eq!(stream.lost, 2);
    }

    #[test]
    fn a_frame_left_out_and_those_that_depend_on_it_count_as_skipped_and_not_as_lost() {
        let mut stream = Continuity::starting();
        stream.arrival(0, 0);

        stream.left_out(1, 1);
        stream.left_out(2, 2);

        assert_eq!(stream.wanted(), Some(Wanted::IndependentFrom(1)));
        assert_eq!(stream.arrival(3, 3), Standing::Undecodable);
        assert_eq!(stream.arrival(4, 0), Standing::Decodable);
        assert_eq!(stream.arrival(5, 5), Standing::Decodable);
        assert_eq!((stream.skipped, stream.lost), (3, 0));
    }

    #[test]
    fn a_frame_independent_of_those_left_out_goes_on_from_them() {
        let mut stream = Continuity::starting();
        stream.arrival(0, 0);
        stream.left_out(1, 1);
        stream.left_out(2, 2);

        assert_eq!(stream.arrival(3, 1), Standing::Decodable);
        assert_eq!((stream.skipped, stream.lost), (2, 0));
    }

    #[test]
    fn a_keyframe_left_out_breaks_the_stream_like_any_frame() {
        let mut stream = Continuity::starting();

        stream.left_out(0, 0);

        // A frame independent of every frame there is: a keyframe.
        assert_eq!(stream.wanted(), Some(Wanted::Keyframe));
        assert_eq!(stream.arrival(1, 1), Standing::Undecodable);
        assert_eq!((stream.skipped, stream.lost), (2, 0));
    }

    #[test]
    fn a_frame_missing_after_one_left_out_is_lost_and_so_are_those_after_it() {
        let mut stream = Continuity::starting();
        stream.arrival(0, 0);
        stream.left_out(1, 1);

        // Frame 2 never arrives.
        assert_eq!(stream.arrival(3, 3), Standing::Undecodable);

        assert_eq!((stream.skipped, stream.lost), (1, 2));
    }

    #[test]
    fn a_frame_left_out_that_was_late_or_of_no_use_is_counted_once() {
        let mut stream = Continuity::starting();
        stream.arrival(0, 0);
        stream.arrival(2, 0);

        // Late, and counted as lost when it was found missing.
        stream.left_out(1, 1);
        assert_eq!((stream.skipped, stream.lost), (0, 1));

        // Frame 3 never arrives, and frame 4 could not have been decoded.
        stream.left_out(4, 4);
        assert_eq!((stream.skipped, stream.lost), (0, 3));
    }
}
