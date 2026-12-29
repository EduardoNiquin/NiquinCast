//! Where the task that reads a connection leaves what it read.

use std::sync::Arc;
use std::time::Instant;

use tokio::sync::mpsc;

use super::assembly::MALFORMED;
use super::line::Violation;
use super::ways::Ways;

/// What the receiving half of a connection is told.
pub(super) enum Event {
    /// A message, and when the last of it was read off the connection.
    Message(Vec<u8>, Instant),
    /// The connection ended in an orderly way.
    Ended,
    /// The connection ended any other way, for the reason given.
    Lost(String),
}

/// How a QUIC connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum End {
    /// In an orderly way.
    InOrder,
    /// One of the two sides closed it for good, for the reason given: its peer
    /// broke the rules, or it is gone.
    Broken(String),
    /// Nobody closed it, or not because of the connection but of its path,
    /// for the reason given.
    Lost(String),
}

/// Where a QUIC connection leaves what it reads.
#[derive(Clone)]
pub(super) enum Inbox {
    /// With whoever receives: the connection is all there is.
    Alone(mpsc::Sender<Event>),
    /// With the others that carry the same messages, by the number of this
    /// one among them.
    OneOf(Arc<Ways>, u32),
}

impl Inbox {
    /// Whether every reliable message comes with a number.
    pub(super) const fn numbers_messages(&self) -> bool {
        matches!(self, Self::OneOf(..))
    }

    /// Leaves an unreliable message or a prompt one, which `arrived` then.
    /// Waits while the receiver falls behind.
    pub(super) async fn leave(&self, message: Vec<u8>, arrived: Instant) {
        let events = match self {
            Self::Alone(events) => events,
            Self::OneOf(ways, _) => ways.events(),
        };
        // Nobody is listening if the receiver is already gone.
        let _ = events.send(Event::Message(message, arrived)).await;
    }

    /// Leaves a reliable message, which has arrived now. Its `number` means
    /// something if this inbox [numbers messages](Self::numbers_messages).
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer that left out a message.
    pub(super) async fn leave_reliable(
        &self,
        number: u64,
        message: Vec<u8>,
    ) -> Result<(), Violation> {
        match self {
            Self::Alone(_) => {
                self.leave(message, Instant::now()).await;
                Ok(())
            }
            Self::OneOf(ways, _) => ways.take(number, message).await,
        }
    }

    /// Takes the beat in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns the violation of a peer whose beat is none, or that sends one
    /// where there is nothing it could be for.
    pub(super) fn beat(&self, bytes: &[u8]) -> Result<(), Violation> {
        match self {
            Self::Alone(_) => Err(MALFORMED),
            Self::OneOf(ways, number) => ways.heard(*number, bytes),
        }
    }

    /// Says that the connection ended, and how.
    pub(super) async fn end(&self, end: End) {
        match self {
            Self::Alone(events) => {
                let event = match end {
                    End::InOrder => Event::Ended,
                    End::Broken(reason) | End::Lost(reason) => Event::Lost(reason),
                };
                let _ = events.send(event).await;
            }
            Self::OneOf(ways, number) => ways.ended(*number, end).await,
        }
    }
}
