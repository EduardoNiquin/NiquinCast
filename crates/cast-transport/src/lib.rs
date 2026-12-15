//! Message transport between host and client.
//!
//! A transport moves opaque messages and preserves their boundaries. It knows
//! nothing about what the messages mean; that is the protocol's job.

pub mod backend;

/// The sending half of a connection.
pub trait MessageSender: Send {
    /// Queues `message` for delivery to the peer.
    ///
    /// # Errors
    ///
    /// Returns a [`TransportError`] when the message cannot be sent.
    fn send(&mut self, message: Vec<u8>) -> Result<(), TransportError>;
}

/// The receiving half of a connection.
pub trait MessageReceiver: Send {
    /// Blocks until the next message arrives and returns it.
    ///
    /// Returns `Ok(None)` once the peer has closed the connection.
    ///
    /// # Errors
    ///
    /// Returns a [`TransportError`] when the connection fails.
    fn recv(&mut self) -> Result<Option<Vec<u8>>, TransportError>;
}

/// Reasons why a transport can fail.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// The peer is gone, so nothing more can be sent.
    #[error("the connection is closed")]
    Closed,
}
