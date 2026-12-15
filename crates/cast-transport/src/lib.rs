//! Message transport between host and client.
//!
//! A transport moves opaque messages and preserves their boundaries. It knows
//! nothing about what the messages mean; that is the protocol's job. What the
//! sender does choose, message by message, is a [`Delivery`] class.

pub mod backend;

use std::fmt;

/// How hard the transport tries to deliver a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// The message arrives exactly once, after every reliable message sent
    /// before it. For data that must not be missed.
    Reliable,
    /// The message arrives whole or not at all, in any order relative to other
    /// messages. For data that is worthless once it is late.
    Unreliable,
}

/// The sending half of a connection.
pub trait MessageSender: Send {
    /// Hands `message` to the transport for delivery to the peer.
    ///
    /// # Errors
    ///
    /// Returns a [`TransportError`] when the message cannot be sent.
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError>;

    /// Ends the connection in an orderly way.
    ///
    /// Messages already sent are given the chance to arrive; the peer's
    /// receiver then reports the end of the connection. Sending afterwards
    /// fails with [`TransportError::Closed`].
    ///
    /// Dropping a sender without closing it tells the peer that the
    /// connection was lost.
    fn close(&mut self);
}

/// The receiving half of a connection.
pub trait MessageReceiver: Send {
    /// Blocks until the next message arrives and returns it.
    ///
    /// Returns `Ok(None)` once the connection has ended in an orderly way.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Lost`] when the connection ends any other
    /// way: the peer vanished, timed out or broke the transport's rules.
    fn recv(&mut self) -> Result<Option<Vec<u8>>, TransportError>;
}

/// Both halves of a connection to one peer.
pub struct Connection {
    /// Sends messages to the peer.
    pub sender: Box<dyn MessageSender>,
    /// Receives messages from the peer.
    pub receiver: Box<dyn MessageReceiver>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection").finish_non_exhaustive()
    }
}

/// Reasons why a transport can fail.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    /// The connection has ended in an orderly way; nothing more can be sent.
    #[error("the connection is closed")]
    Closed,
    /// The connection ended without an orderly close.
    #[error("the connection was lost: {0}")]
    Lost(String),
    /// The message is larger than the transport accepts.
    #[error("a message of {len} bytes exceeds the limit of {limit} bytes")]
    MessageTooLarge {
        /// Length of the rejected message.
        len: usize,
        /// Largest message the transport accepts.
        limit: usize,
    },
    /// The connection to the peer could not be established.
    #[error("could not connect: {0}")]
    Connect(String),
    /// The transport itself could not be set up.
    #[error("the transport could not be set up")]
    Setup(#[source] Box<dyn std::error::Error + Send + Sync>),
}
