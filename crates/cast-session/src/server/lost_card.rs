//! What a host does once it has lost the graphics card of its screen.
//!
//! The card is back in a moment, when its driver has started anew, and nothing
//! that was made on it works any more. The client is told to connect again, and
//! its stream is opened anew: for as long as an encoder that fails is waited
//! for, one that cannot be opened yet is no reason to turn it away.

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use cast_capture::CaptureError;

use crate::SessionError;
use crate::host::CARD_PATIENCE;

/// When the card was last lost.
#[derive(Debug, Default)]
pub(super) struct LostCard(Mutex<Option<Instant>>);

impl LostCard {
    /// Takes note that a stream ended at `now` with `error`, if that was the
    /// loss of the card.
    pub(super) fn note(&self, error: &SessionError, now: Instant) {
        if matches!(error, SessionError::Capture(CaptureError::CardLost(_))) {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
        }
    }

    /// Whether the card may only not be back yet at `now`.
    pub(super) fn may_come_back(&self, now: Instant) -> bool {
        let lost = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lost.is_some_and(|lost| now.saturating_duration_since(lost) < CARD_PATIENCE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_waited_for_only_for_a_while_after_it_was_lost() {
        let now = Instant::now();
        let card = LostCard::default();
        assert!(!card.may_come_back(now));

        card.note(&CaptureError::Backend("no picture".into()).into(), now);
        assert!(!card.may_come_back(now));
        card.note(&CaptureError::CardLost("reset".into()).into(), now);

        assert!(card.may_come_back(now + CARD_PATIENCE / 2));
        assert!(!card.may_come_back(now + CARD_PATIENCE));
    }
}
