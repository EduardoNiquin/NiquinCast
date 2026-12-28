//! How a connection ended, once sending on it has failed.
//!
//! A host that ends its stream closes the connection, and its client may
//! have something to say at that moment: sending fails, while frames that
//! came whole still wait to be taken, and the word that the host closed
//! behind them. So a failure to send is not how the stream ended. The
//! receiving half says that, after everything that arrived.

use std::time::Instant;

use cast_transport::TransportError;

use crate::messaging::VERDICT_PATIENCE;

/// What the receiving half still has to say of a connection on which
/// sending failed.
#[derive(Debug, Default)]
pub(super) struct Verdict {
    /// When sending first failed, and with what.
    failure: Option<(Instant, TransportError)>,
}

impl Verdict {
    /// Takes note of what came of sending something, at `now`.
    ///
    /// # Errors
    ///
    /// Returns a failure that is not the end of the connection, on which
    /// the receiving half has nothing to say.
    pub(super) fn sent(
        &mut self,
        outcome: Result<(), TransportError>,
        now: Instant,
    ) -> Result<(), TransportError> {
        match outcome {
            Err(failure @ (TransportError::Lost(_) | TransportError::Closed)) => {
                self.failure.get_or_insert((now, failure));
                Ok(())
            }
            other => other,
        }
    }

    /// Whether sending has failed: the host hears nothing more.
    pub(super) const fn is_awaited(&self) -> bool {
        self.failure.is_some()
    }

    /// Until when the receiving half is waited for, if it is.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.failure.as_ref().map(|(at, _)| *at + VERDICT_PATIENCE)
    }

    /// What sending failed with, if the receiving half, which has nothing
    /// more to give at `now`, had its time to say how the connection ended.
    ///
    /// # Errors
    ///
    /// Returns that failure: it is all that is known of the end.
    pub(super) fn given_up(&mut self, now: Instant) -> Result<(), TransportError> {
        if self.deadline().is_none_or(|deadline| now < deadline) {
            return Ok(());
        }
        self.failure
            .take()
            .map_or(Ok(()), |(_, failure)| Err(failure))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_the_connection_waits_for_its_verdict_and_then_stands() {
        let start = Instant::now();
        let mut verdict = Verdict::default();
        verdict.sent(Ok(()), start).unwrap();
        assert!(!verdict.is_awaited());

        verdict.sent(Err(TransportError::Closed), start).unwrap();
        // A later failure does not stretch the wait.
        let later = start + VERDICT_PATIENCE / 2;
        verdict.sent(Err(TransportError::Closed), later).unwrap();

        assert!(verdict.is_awaited());
        assert!(verdict.given_up(later).is_ok());
        let failure = verdict.given_up(start + VERDICT_PATIENCE);
        assert!(
            matches!(failure, Err(TransportError::Closed)),
            "{failure:?}"
        );
    }

    #[test]
    fn a_failure_of_the_message_itself_is_told_at_once() {
        let too_large = TransportError::MessageTooLarge { len: 2, limit: 1 };
        let mut verdict = Verdict::default();

        let told = verdict.sent(Err(too_large), Instant::now());

        assert!(told.is_err());
        assert!(!verdict.is_awaited());
    }
}
