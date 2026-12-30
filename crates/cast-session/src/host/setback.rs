//! What a host does about an encoder that fails.
//!
//! The encoder of a card fails for reasons that pass: another program took
//! the last session, the driver was restarted, the machine slept. It opens
//! anew at the frame after, so the stream goes on where that works.

use std::time::{Duration, Instant};

use cast_codec::{CodecError, Encoder};
use cast_frame::{EncodedFrame, Frame};

/// How long an encoder may fail without making a frame in between before the
/// stream ends: a driver that restarts is back by then. The client keeps its
/// last picture meanwhile.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

/// How long the host waits before it tries again: opening an encoder keeps
/// the card busy, and with it the desktop.
pub(crate) const PAUSE: Duration = Duration::from_millis(250);

/// How the encoder of a stream has fared.
#[derive(Debug, Default)]
pub(super) struct Setback {
    /// Whether it has made a frame yet.
    has_worked: bool,
    /// Since when it has failed at every frame, and when it did last.
    failing: Option<(Instant, Instant)>,
}

impl Setback {
    /// Has `encoder` encode `frame`. None if it failed and the stream is to
    /// go on: the frame is to be tried again once this
    /// [allows](Self::allows) it, and becomes a keyframe.
    pub(super) fn encode(
        &mut self,
        encoder: &mut dyn Encoder,
        frame: &Frame,
    ) -> Result<Option<EncodedFrame>, CodecError> {
        let outcome = encoder.encode(frame);
        let now = Instant::now();
        match outcome {
            Ok(made) => {
                if let Some(without) = self.is_over(now) {
                    tracing::info!(?without, "the encoder works again");
                }
                Ok(Some(made))
            }
            Err(error) if self.may_pass(now) => {
                let error = cast_core::app::chain(&error);
                tracing::warn!(error, "a frame was not encoded: it is tried again");
                // What it made before is gone with what failed.
                encoder.request_keyframe();
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Takes note of a frame that was encoded, and says for how long there
    /// was none, if it failed before.
    fn is_over(&mut self, now: Instant) -> Option<Duration> {
        self.has_worked = true;
        let (since, _) = self.failing.take()?;
        Some(now.saturating_duration_since(since))
    }

    /// Takes note of a frame that was not, at `now`, and says whether the
    /// stream is to go on. An encoder that has never made one will not.
    fn may_pass(&mut self, now: Instant) -> bool {
        let since = self.failing.map_or(now, |(since, _)| since);
        self.failing = Some((since, now));
        self.has_worked && now.saturating_duration_since(since) < PATIENCE
    }

    /// Whether the encoder is to be given a frame at `now`.
    pub(super) fn allows(&self, now: Instant) -> bool {
        self.failing
            .is_none_or(|(_, last)| now.saturating_duration_since(last) >= PAUSE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encoder_that_failed_is_tried_again_after_a_pause() {
        let start = Instant::now();
        let mut setback = Setback::default();
        assert!(setback.allows(start));
        assert_eq!(setback.is_over(start), None);

        assert!(setback.may_pass(start));

        assert!(!setback.allows(start + PAUSE / 2));
        assert!(setback.allows(start + PAUSE));
        assert_eq!(setback.is_over(start + PAUSE), Some(PAUSE));
        assert!(setback.allows(start + PAUSE));
    }

    #[test]
    fn an_encoder_that_goes_on_failing_ends_the_stream() {
        let start = Instant::now();
        let mut setback = Setback::default();
        setback.is_over(start);

        assert!(setback.may_pass(start));
        assert!(setback.may_pass(start + PATIENCE / 2));
        assert!(!setback.may_pass(start + PATIENCE));

        // One frame in between, and it counts from the next failure on.
        setback.is_over(start + PATIENCE);
        assert!(setback.may_pass(start + PATIENCE));
        assert!(setback.may_pass(start + PATIENCE + PATIENCE / 2));
    }

    #[test]
    fn an_encoder_that_never_worked_is_not_waited_for() {
        assert!(!Setback::default().may_pass(Instant::now()));
    }
}
