//! What a host does for a client that lacks frames.
//!
//! A client says which frame is the first it lacks, and it has decoded
//! every one before it. The host asks its encoder to leave that frame, and
//! every one it made after it, out of what the next frame refers to: that
//! frame is then whole for the client, and says from which frame on it is
//! independent. An encoder that cannot, or no longer knows the frame, makes
//! a keyframe instead, at the spacing of keyframes (ADR 0036).
//!
//! What a client can make its host do this way is bounded: at most one
//! request a frame is acted on, the frames its numbers are looked up among
//! are few, and a frame made from an older picture costs what a frame
//! does. Anything else is a keyframe, which the host spaces as it does
//! those asked for.

use std::collections::VecDeque;
use std::time::Duration;

use cast_codec::Encoder;

/// Frames whose numbers a client may name: more than an encoder refers
/// back to.
const REMEMBERED: usize = 64;

/// What the client lacks, and the frames sent last.
#[derive(Debug, Default)]
pub(crate) struct Recovery {
    /// The number of each frame sent last, and the time it was shown at,
    /// which an encoder knows it by; oldest first.
    sent: VecDeque<(u64, Duration)>,
    /// The first frame the client lacks, of all it said since the last
    /// frame was encoded.
    asked: Option<u64>,
}

/// What came of asking the encoder to go on without what the client lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recovered {
    /// The client lacks nothing that it said.
    Nothing,
    /// The next frame depends on no frame from this one on.
    From(u64),
    /// The encoder cannot: a keyframe is the way.
    Cannot,
}

impl Recovery {
    /// Takes note that the client lacks the frames from `since` on. The
    /// earliest frame it said it lacks counts: a frame independent of it
    /// is independent of every later one.
    pub(crate) fn ask(&mut self, since: u64) {
        self.asked = Some(self.asked.map_or(since, |asked| asked.min(since)));
    }

    /// Whether the client lacks frames that the next one has to answer.
    pub(crate) const fn is_asked(&self) -> bool {
        self.asked.is_some()
    }

    /// Takes note that the next frame answers what the client asked, as a
    /// keyframe does.
    pub(crate) fn answered(&mut self) {
        self.asked = None;
    }

    /// Asks `encoder` to make its next frame independent of the frames the
    /// client lacks, if it lacks any.
    pub(crate) fn recover(&mut self, encoder: &mut dyn Encoder) -> Recovered {
        let Some(since) = self.asked.take() else {
            return Recovered::Nothing;
        };
        let shown_at = self
            .sent
            .iter()
            .find(|(sequence, _)| *sequence == since)
            .map(|(_, pts)| *pts);
        match shown_at {
            Some(pts) if encoder.forget(pts) => Recovered::From(since),
            _ => Recovered::Cannot,
        }
    }

    /// Takes note that the frame numbered `sequence`, shown at `pts`, was
    /// encoded to be sent.
    pub(crate) fn sent(&mut self, sequence: u64, pts: Duration) {
        if self.sent.len() >= REMEMBERED {
            self.sent.pop_front();
        }
        self.sent.push_back((sequence, pts));
    }
}

#[cfg(test)]
mod tests {
    use cast_codec::{CodecError, Target};
    use cast_frame::{Codec, EncodedFrame, Frame};

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// An encoder that leaves out frames shown at the times it knows.
    #[derive(Default)]
    struct Forgetting {
        knows: Vec<Duration>,
        forgotten: Vec<Duration>,
    }

    impl Encoder for Forgetting {
        fn codec(&self) -> Codec {
            Codec::H264
        }
        fn request_keyframe(&mut self) {}
        fn encode(&mut self, _frame: &Frame) -> Result<EncodedFrame, CodecError> {
            Err(CodecError::UnsupportedFrame("never encodes"))
        }
        fn can_refine(&self) -> bool {
            false
        }
        fn target(&self) -> Option<Target> {
            None
        }
        fn retarget(&mut self, _target: Target) {}
        fn forget(&mut self, lost: Duration) -> bool {
            self.forgotten.push(lost);
            self.knows.contains(&lost)
        }
    }

    fn sent(count: u64) -> Recovery {
        let mut recovery = Recovery::default();
        for sequence in 0..count {
            recovery.sent(sequence, MS * u32::try_from(sequence * 10).unwrap());
        }
        recovery
    }

    #[test]
    fn a_frame_the_client_lacks_is_left_out_by_the_time_it_was_shown_at() {
        let mut recovery = sent(10);
        let mut encoder = Forgetting {
            knows: vec![70 * MS],
            ..Forgetting::default()
        };

        recovery.ask(7);
        assert!(recovery.is_asked());

        assert_eq!(recovery.recover(&mut encoder), Recovered::From(7));
        assert_eq!(encoder.forgotten, [70 * MS]);
        // Answered: the next frame has nothing to recover from.
        assert!(!recovery.is_asked());
        assert_eq!(recovery.recover(&mut encoder), Recovered::Nothing);
    }

    #[test]
    fn of_several_reports_before_a_frame_the_earliest_counts() {
        let mut recovery = sent(10);
        let mut encoder = Forgetting {
            knows: vec![40 * MS],
            ..Forgetting::default()
        };

        recovery.ask(6);
        recovery.ask(4);
        recovery.ask(8);

        assert_eq!(recovery.recover(&mut encoder), Recovered::From(4));
        assert_eq!(encoder.forgotten, [40 * MS]);
    }

    #[test]
    fn an_encoder_that_cannot_leave_the_frame_out_leaves_a_keyframe_to_do_it() {
        let mut recovery = sent(10);
        let mut encoder = Forgetting::default();

        recovery.ask(3);

        assert_eq!(recovery.recover(&mut encoder), Recovered::Cannot);
    }

    #[test]
    fn a_frame_never_sent_or_long_gone_is_answered_with_a_keyframe_and_asks_nothing_of_the_encoder()
    {
        let mut recovery = sent(REMEMBERED as u64 + 10);
        let mut encoder = Forgetting::default();

        for since in [0, 9, u64::MAX] {
            recovery.ask(since);

            assert_eq!(recovery.recover(&mut encoder), Recovered::Cannot);
        }
        assert_eq!(encoder.forgotten, Vec::<Duration>::new());
        // The ones still remembered are looked up.
        recovery.ask(10);
        recovery.recover(&mut encoder);
        assert_eq!(encoder.forgotten, [100 * MS]);
    }

    #[test]
    fn a_keyframe_answers_what_the_client_lacks() {
        let mut recovery = sent(10);
        recovery.ask(5);

        recovery.answered();

        assert!(!recovery.is_asked());
        assert_eq!(
            recovery.recover(&mut Forgetting::default()),
            Recovered::Nothing
        );
    }
}
