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
    /// What sending first failed with.
    failure: Option<TransportError>,
    /// Since when this side has had nothing to do but to wait for the
    /// receiving half.
    since: Option<Instant>,
}

impl Verdict {
    /// Takes note of what came of sending something.
    ///
    /// # Errors
    ///
    /// Returns a failure that is not the end of the connection, on which
    /// the receiving half has nothing to say.
    pub(super) fn sent(
        &mut self,
        outcome: Result<(), TransportError>,
    ) -> Result<(), TransportError> {
        match outcome {
            Err(failure @ (TransportError::Lost(_) | TransportError::Closed)) => {
                self.failure.get_or_insert(failure);
                Ok(())
            }
            other => other,
        }
    }

    /// Whether sending has failed: the host hears nothing more.
    pub(super) const fn is_awaited(&self) -> bool {
        self.failure.is_some()
    }

    /// Takes note that there is something to do: a message came, or a frame
    /// is still to be decoded. What a client that is seconds behind has yet
    /// to take is no silence.
    pub(super) const fn may_wait(&mut self) {
        self.since = None;
    }

    /// Until when the receiving half is waited for, if it is, by a client
    /// that has nothing else to do at `now`.
    pub(super) fn deadline(&mut self, now: Instant) -> Option<Instant> {
        self.failure.as_ref()?;
        Some(*self.since.get_or_insert(now) + VERDICT_PATIENCE)
    }

    /// What sending failed with, if the receiving half, which has nothing
    /// more to give at `now`, had its time to say how the connection ended.
    ///
    /// # Errors
    ///
    /// Returns that failure: it is all that is known of the end.
    pub(super) fn given_up(&mut self, now: Instant) -> Result<(), TransportError> {
        if self.deadline(now).is_none_or(|deadline| now < deadline) {
            return Ok(());
        }
        self.failure.take().map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_the_connection_waits_for_its_verdict_and_then_stands() {
        let start = Instant::now();
        let mut verdict = Verdict::default();
        verdict.sent(Ok(())).unwrap();
        assert!(!verdict.is_awaited());
        assert_eq!(verdict.deadline(start), None);

        verdict.sent(Err(TransportError::Closed)).unwrap();
        assert_eq!(verdict.deadline(start), Some(start + VERDICT_PATIENCE));
        // A later failure does not stretch the wait.
        let later = start + VERDICT_PATIENCE / 2;
        verdict.sent(Err(TransportError::Closed)).unwrap();

        assert!(verdict.is_awaited());
        assert!(verdict.given_up(later).is_ok());
        let failure = verdict.given_up(start + VERDICT_PATIENCE);
        assert!(
            matches!(failure, Err(TransportError::Closed)),
            "{failure:?}"
        );
    }

    #[test]
    fn a_client_that_still_has_something_to_do_gives_nothing_up() {
        let start = Instant::now();
        let mut verdict = Verdict::default();
        verdict.sent(Err(TransportError::Closed)).unwrap();
        verdict.deadline(start);

        // It decoded for longer than it waits for a word.
        verdict.may_wait();
        let later = start + 3 * VERDICT_PATIENCE;

        assert!(verdict.given_up(later).is_ok());
        assert_eq!(verdict.deadline(later), Some(later + VERDICT_PATIENCE));
    }

    #[test]
    fn a_failure_of_the_message_itself_is_told_at_once() {
        let too_large = TransportError::MessageTooLarge { len: 2, limit: 1 };
        let mut verdict = Verdict::default();

        let told = verdict.sent(Err(too_large));

        assert!(told.is_err());
        assert!(!verdict.is_awaited());
    }
}
