//! How many frames a second a client's decoder decodes, and what the
//! client tells its host of it.
//!
//! A client whose decoder takes longer over a frame than its host takes to
//! send the next falls behind, and catches up by leaving frames out
//! (ADR 0025). Its host sends it fewer instead once it says how many it
//! decodes. The client measures how long its decoder takes over each frame,
//! and says so when it has fallen behind and its decoder is why: frames that
//! waited for one before them, or a machine that paused, are no reason. It
//! says more again once its decoder has room for a fifth more than it said,
//! and that it takes every frame once it has room for twice as many
//! (ADR 0035).

use std::collections::VecDeque;
use std::num::NonZeroU16;
use std::time::{Duration, Instant};

use cast_proto::Message;

/// How many of the last frames the decoder's speed, and the stream's, are
/// measured over: about half a second of a stream of 60 frames a second.
/// A decoder's speed changes with the picture.
const MEASURED: usize = 32;

/// The fewest frames by which a speed is judged.
const FEWEST_MEASURED: usize = 8;

/// The share of what its decoder decodes, as a fraction, that a client asks
/// to be sent: a decoder busy all the time falls behind at every frame
/// that takes it longer than most.
const SHARE: (u64, u64) = (9, 10);

/// How much more than it said, as a fraction, a client has to be able to
/// take before it says more.
const MORE_ABOVE: (u64, u64) = (6, 5);

/// How many times what it said a client has to be able to take before it
/// says that it takes every frame: its decoder no longer holds the stream
/// back.
const ALL_AT: u64 = 2;

/// The least time between two things a client says of its decoder. Each
/// may cost a keyframe, where the host's encoder changes its frames a second
/// with one.
const SPACING: Duration = Duration::from_secs(1);

/// What a client tells its host of its decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Word {
    /// To send it no more than this many frames a second, fewer than it
    /// said before.
    Fewer(NonZeroU16),
    /// To send it more than it said before: this many frames a second at
    /// the most, or every frame there is.
    More(Option<NonZeroU16>),
}

impl Word {
    /// The message that says it.
    pub(crate) const fn message(self) -> Message {
        let most = match self {
            Self::Fewer(most) => Some(most),
            Self::More(most) => most,
        };
        Message::DecodeRate { most }
    }
}

/// What a client's decoder takes over its frames, what its stream brings,
/// and what the client said of them.
#[derive(Debug)]
pub(crate) struct Speed {
    /// How long the decoder took over each of the last frames it was given,
    /// keyframes aside.
    decodes: VecDeque<Duration>,
    /// The timestamps of the last frames that arrived, in the order they
    /// go to the decoder.
    arrivals: VecDeque<Duration>,
    /// The most frames a second the client said it is to be sent, if it
    /// said so.
    said: Option<NonZeroU16>,
    /// When it last said anything.
    said_at: Option<Instant>,
}

impl Speed {
    pub(crate) const fn new() -> Self {
        Self {
            decodes: VecDeque::new(),
            arrivals: VecDeque::new(),
            said: None,
            said_at: None,
        }
    }

    /// Takes note that a frame stamped `timestamp` arrived, whether it is
    /// decoded or not.
    pub(crate) fn arrived(&mut self, timestamp: Duration) {
        if self.arrivals.len() == MEASURED {
            self.arrivals.pop_front();
        }
        self.arrivals.push_back(timestamp);
    }

    /// Takes note that the decoder took `took` over a frame that is no
    /// keyframe.
    pub(crate) fn decoded(&mut self, took: Duration) {
        if self.decodes.len() == MEASURED {
            self.decodes.pop_front();
        }
        self.decodes.push_back(took);
    }

    /// What the client should tell its host at `now`, when it is `behind`
    /// by more than it lets itself fall: nothing, most of the time.
    ///
    /// Behind, it asks for fewer frames if its decoder is slower than the
    /// stream, and decodes fewer than it said before. Otherwise it asks for
    /// more once its decoder has room for a fifth more than it said, and
    /// for every frame once it has room for twice as many. It says nothing
    /// within [`SPACING`] of the last thing it said.
    pub(crate) fn word(&mut self, now: Instant, behind: bool) -> Option<Word> {
        let spaced = |at: Instant| now.saturating_duration_since(at) >= SPACING;
        // A client that keeps up and was never behind has nothing to say.
        if !self.said_at.is_none_or(spaced) || (!behind && self.said.is_none()) {
            return None;
        }
        let decodes = self.decodes_a_second()?;
        let asked = scale(decodes, SHARE).clamp(1, u64::from(u16::MAX));
        let asked = u16::try_from(asked).ok().and_then(NonZeroU16::new)?;

        let word = if behind {
            let fewer = self.said.is_none_or(|said| asked < said);
            (fewer && self.slower_than_the_stream()).then_some(Word::Fewer(asked))
        } else {
            let said = u64::from(self.said?.get());
            let room = u64::from(asked.get());
            if room >= said.saturating_mul(ALL_AT) {
                Some(Word::More(None))
            } else if room >= scale(said, MORE_ABOVE) {
                Some(Word::More(Some(asked)))
            } else {
                None
            }
        }?;
        self.said = match word {
            Word::Fewer(most) => Some(most),
            Word::More(most) => most,
        };
        self.said_at = Some(now);
        Some(word)
    }

    /// The frames a second the decoder decodes, by the last it was given,
    /// if it was given enough to tell.
    fn decodes_a_second(&self) -> Option<u64> {
        if self.decodes.len() < FEWEST_MEASURED {
            return None;
        }
        let took: Duration = self.decodes.iter().sum();
        let frames = u128::try_from(self.decodes.len()).unwrap_or(u128::MAX);
        let per_second =
            frames.saturating_mul(Duration::from_secs(1).as_nanos()) / took.as_nanos().max(1);
        Some(u64::try_from(per_second).unwrap_or(u64::MAX))
    }

    /// Whether the decoder takes longer over a frame, on average, than
    /// there is between the frames of the stream: what arrives faster than
    /// it is decoded waits. Not known before enough frames arrived.
    fn slower_than_the_stream(&self) -> bool {
        let (Some(first), Some(last)) = (self.arrivals.iter().min(), self.arrivals.iter().max())
        else {
            return false;
        };
        if self.arrivals.len() < FEWEST_MEASURED {
            return false;
        }
        let between = u128::try_from(self.arrivals.len() - 1).unwrap_or(u128::MAX);
        let decoded = u128::try_from(self.decodes.len()).unwrap_or(u128::MAX);
        let took: Duration = self.decodes.iter().sum();
        let span = last.saturating_sub(*first);
        // A frame takes `took / decoded`, and one arrives every
        // `span / between`.
        took.as_nanos().saturating_mul(between) > span.as_nanos().saturating_mul(decoded)
    }
}

/// `value` multiplied by the fraction `by`.
fn scale(value: u64, (numerator, denominator): (u64, u64)) -> u64 {
    value.saturating_mul(numerator) / denominator
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// A client whose decoder took `took` over each of `frames` frames,
    /// which arrived from a stream of `stream` frames a second.
    fn measured(took: Duration, frames: usize, stream: u32) -> Speed {
        let mut speed = Speed::new();
        feed(&mut speed, took, frames, stream);
        speed
    }

    /// `frames` more frames, as [`measured`] says.
    fn feed(speed: &mut Speed, took: Duration, frames: usize, stream: u32) {
        let between = Duration::from_secs(1) / stream;
        let from = speed
            .arrivals
            .back()
            .map_or(Duration::ZERO, |last| *last + between);
        for frame in 0..u32::try_from(frames).unwrap() {
            speed.arrived(from + between * frame);
            speed.decoded(took);
        }
    }

    fn most(frames: u16) -> NonZeroU16 {
        NonZeroU16::new(frames).unwrap()
    }

    #[test]
    fn a_decoder_slower_than_its_stream_asks_for_nine_tenths_of_what_it_decodes_once_behind() {
        let now = Instant::now();
        // 25 ms a frame: 40 frames a second, of a stream of 60.
        let mut speed = measured(25 * MS, MEASURED, 60);

        assert_eq!(
            speed.word(now, false),
            None,
            "it spoke before it fell behind"
        );
        assert_eq!(speed.word(now, true), Some(Word::Fewer(most(36))));
    }

    #[test]
    fn a_client_behind_with_a_decoder_that_keeps_up_with_its_stream_says_nothing() {
        let now = Instant::now();
        // Frames that waited for one before them, or a machine that
        // paused: the decoder is not why.
        let mut speed = measured(5 * MS, MEASURED, 60);

        assert_eq!(speed.word(now, true), None);
    }

    #[test]
    fn a_speed_is_not_judged_by_a_few_frames() {
        let now = Instant::now();
        // Many frames arrived, a few were decoded.
        let mut speed = measured(25 * MS, FEWEST_MEASURED - 1, 60);
        for frame in 0..MEASURED {
            speed.arrived(Duration::from_secs(1) + 16 * MS * u32::try_from(frame).unwrap());
        }
        assert_eq!(speed.word(now, true), None);

        speed.decoded(25 * MS);
        assert_eq!(speed.word(now, true), Some(Word::Fewer(most(36))));
    }

    #[test]
    fn a_client_says_nothing_again_within_a_second_and_never_the_same_thing() {
        let now = Instant::now();
        let mut speed = measured(25 * MS, MEASURED, 60);
        assert!(speed.word(now, true).is_some());

        // Behind for a while yet, at the same speed: what it said holds.
        for millis in 1..3_000 {
            assert_eq!(speed.word(now + millis * MS, true), None, "at {millis} ms");
        }
    }

    #[test]
    fn a_decoder_that_gets_slower_still_asks_for_fewer_again() {
        let now = Instant::now();
        let mut speed = measured(25 * MS, MEASURED, 60);
        speed.word(now, true);

        // Sent 36 a second now, it takes 40 ms over each: 25 a second.
        feed(&mut speed, 40 * MS, MEASURED, 36);

        assert_eq!(speed.word(now + SPACING / 2, true), None);
        assert_eq!(speed.word(now + SPACING, true), Some(Word::Fewer(most(22))));
    }

    #[test]
    fn a_decoder_that_gets_faster_asks_for_more_and_then_for_every_frame() {
        let now = Instant::now();
        let mut speed = measured(25 * MS, MEASURED, 60);
        speed.word(now, true);
        let later = now + SPACING;

        // A little faster: 21 ms is 47 a second, of which 42 is not a fifth
        // above 36.
        feed(&mut speed, 21 * MS, MEASURED, 36);
        assert_eq!(speed.word(later, false), None);

        // 18 ms is 55 a second, of which 49 is.
        feed(&mut speed, 18 * MS, MEASURED, 36);
        assert_eq!(speed.word(later, false), Some(Word::More(Some(most(49)))));

        // 8 ms is 125 a second, of which 112 is more than twice 49.
        feed(&mut speed, 8 * MS, MEASURED, 49);
        assert_eq!(speed.word(later + SPACING, false), Some(Word::More(None)));
        // And it is not held to anything any more.
        assert_eq!(speed.word(later + 3 * SPACING, false), None);
    }

    #[test]
    fn a_client_that_never_asked_for_fewer_has_nothing_to_ask_more_of() {
        let now = Instant::now();
        let mut speed = measured(MS, MEASURED, 60);

        assert_eq!(speed.word(now, false), None);
    }

    #[test]
    fn a_client_that_falls_behind_while_it_has_room_for_more_than_it_said_asks_for_nothing() {
        let now = Instant::now();
        let mut speed = measured(25 * MS, MEASURED, 60);
        speed.word(now, true);
        // Its decoder keeps up with the 36 frames it is sent: a pause.
        feed(&mut speed, 25 * MS, MEASURED, 36);

        assert_eq!(speed.word(now + SPACING, true), None);
    }

    #[test]
    fn a_word_is_said_as_a_decode_rate() {
        assert_eq!(
            Word::Fewer(most(36)).message(),
            Message::DecodeRate {
                most: Some(most(36))
            }
        );
        assert_eq!(
            Word::More(None).message(),
            Message::DecodeRate { most: None }
        );
    }
}
