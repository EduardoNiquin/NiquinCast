//! Message transport between host and client.
//!
//! A transport moves opaque messages and preserves their boundaries. It knows
//! nothing about what the messages mean; that is the protocol's job. What the
//! sender does choose, message by message, is a [`Delivery`] class.

pub mod backend;
#[cfg(test)]
mod testing;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use cast_identity::Fingerprint;
use tokio::sync::mpsc;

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
    /// Blocks while the transport has no room for the message, which is how a
    /// peer that falls behind slows its sender down. A peer that is slow is
    /// waited for; a transport may give up on one that takes nothing at all,
    /// and the connection is then lost. An unreliable message may instead
    /// be lost by a peer that falls behind, as on the way.
    ///
    /// # Errors
    ///
    /// Returns a [`TransportError`] when the message cannot be sent.
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError>;

    /// Whether the connection is falling behind: a message sent now would
    /// wait behind earlier ones instead of leaving at once.
    ///
    /// A source of real-time data should skip what it was about to send and
    /// ask again before the next message. It is an estimate; sending anyway
    /// is allowed and waits as [`send`](Self::send) describes.
    ///
    /// A connection that has ended is never congested, so that the next
    /// [`send`](Self::send) reports how it ended.
    fn is_congested(&mut self) -> bool;

    /// Bits per second the connection is found to carry now without a
    /// queue building on its way: what a source of real-time data can
    /// keep to and stay clear of [`is_congested`](Self::is_congested).
    ///
    /// None while no limit has been found: the connection has carried all
    /// it was given, or has only begun, or the transport has none.
    ///
    /// It is an estimate, which rises only while the connection is used:
    /// a sender that keeps well below it does not learn that the
    /// connection carries more. What a transport adds to messages to
    /// rebuild those that lose packets on the way is already taken out of
    /// it; some of the rest is taken by what else the connection carries,
    /// and by sending a lost packet of a reliable message again.
    fn capacity(&self) -> Option<u64>;

    /// Whether much of what was sent since the last call, or since the start,
    /// may have been lost at once, because the connection had to go on by
    /// another path. Reliable messages were not.
    ///
    /// A source of messages that build on one another should begin anew with
    /// the next: the peer will say only later that it lacks some, if it can.
    fn was_interrupted(&mut self) -> bool;

    /// Another way of sending on this connection, on any thread, for small
    /// messages that leave at once or not at all.
    fn prompt(&self) -> Box<dyn PromptSender>;

    /// What ends this connection from outside, on any thread.
    fn hang_up(&self) -> Box<dyn HangUp>;

    /// Ends the connection in an orderly way.
    ///
    /// Blocks until the messages already sent have been delivered, however
    /// long that takes while the peer goes on acknowledging them, or for an
    /// unreliable one until it had its chance to arrive; the peer's
    /// receiver then reports the end of the connection. Sending afterwards
    /// fails with [`TransportError::Closed`]. Prompt messages are not waited
    /// for.
    ///
    /// Dropping a sender without closing it tells the peer that the
    /// connection was lost.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Lost`] when the connection is lost before
    /// everything was delivered.
    fn close(&mut self) -> Result<(), TransportError>;
}

/// Sends messages that are worth nothing unless they arrive soon, however
/// much else the connection has to carry.
///
/// Such a message goes ahead of every other that waits to leave. It is lost
/// as an unreliable one may be, but nothing is done about it: it is never
/// sent again, and nothing is added to rebuild it. It does not count for
/// [`MessageSender::is_congested`], so a source of them has to be one that
/// takes little of what a connection carries.
///
/// The peer accepts it if it accepts unreliable messages of its size, and
/// its receiver takes it as it takes any other message.
pub trait PromptSender: Send {
    /// Hands `message` to the transport, and never waits. If too many wait to
    /// leave already, one of them is lost.
    ///
    /// # Errors
    ///
    /// Returns a [`TransportError`] when the connection has ended, or the
    /// message is larger than what a transport sends in one piece: about a
    /// kilobyte, on a network.
    fn send(&mut self, message: Vec<u8>) -> Result<(), TransportError>;
}

/// The receiving half of a connection.
pub trait MessageReceiver: Send {
    /// Waits up to `timeout` for the next message.
    ///
    /// A message that is already waiting is returned whatever the timeout,
    /// even zero. After [`Received::TimedOut`] the connection is still up and
    /// the call can be repeated: no wait is unbounded, so the caller decides
    /// how long a silent peer is worth waiting for.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Lost`] when the connection ends any way but
    /// an orderly one: the peer vanished or timed out. When it broke the
    /// transport's rules that is [`TransportError::BrokenRules`].
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError>;
}

/// What a receiver has for a caller that waited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    /// The next message from the peer, and the moment it had arrived whole
    /// on this side.
    ///
    /// The moment is the transport's own: a caller that was busy while the
    /// message arrived still learns when that was. The memory of the message
    /// has the room after it that the connection was asked for
    /// ([`ReceiveLimits::tailroom`]).
    Message(Vec<u8>, Instant),
    /// Nothing arrived in the time allowed.
    TimedOut,
    /// The connection has ended in an orderly way. Every later call reports
    /// the same.
    Ended,
}

/// The largest message of each [`Delivery`] class that a side accepts from
/// its peer, and the room it is given after each one it takes.
///
/// A peer that sends a larger one has broken the rules of the connection,
/// which ends for it. What a peer can make this side hold in memory grows
/// with these limits, so they should be no larger than the messages that
/// are expected from it. A limit of zero accepts no message of that class,
/// not even an empty one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiveLimits {
    /// Largest reliable message, in bytes.
    pub reliable: usize,
    /// Largest unreliable message, in bytes, a prompt one included.
    pub unreliable: usize,
    /// Bytes the memory of every message has to spare after its end, so
    /// that whoever takes the message can add that much to it without
    /// moving it. Nothing of the peer's is kept there, and no limit counts
    /// it. A transport that is not told limits leaves what a message came
    /// with.
    pub tailroom: usize,
}

/// Both halves of a connection to one peer.
pub struct Connection {
    /// Sends messages to the peer.
    pub sender: Box<dyn MessageSender>,
    /// Receives messages from the peer.
    pub receiver: Box<dyn MessageReceiver>,
    /// By which way it goes, for whoever shows that to the user.
    pub route: Route,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection").finish_non_exhaustive()
    }
}

/// By which way a connection goes, which may change while it lasts.
///
/// Its clones say the same, also once the connection has ended.
#[derive(Debug, Clone, Default)]
pub struct Route(Arc<AtomicBool>);

impl Route {
    /// Whether it goes through a [`Relay`] now: a server of the user's, whose
    /// traffic it takes.
    #[must_use]
    pub fn is_relayed(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn set_relayed(&self, relayed: bool) {
        self.0.store(relayed, Ordering::Relaxed);
    }
}

/// What two machines that share no address are given by whoever introduces
/// them to each other. They need not trust them with anything.
#[derive(Debug)]
pub enum Introduced<P> {
    /// A stream of bytes between the two, for some words with which they
    /// open a way of their own.
    Pipe(P),
    /// A way for all that they have to say.
    Relay(Relay),
}

/// Datagrams that somebody else carries between two machines, each whole or
/// not at all, for as long as this lasts. Both queues end when nobody carries
/// them any more.
///
/// It lets go of what it cannot carry soon: a queue that is full is no reason
/// to wait for more than a moment.
#[derive(Debug)]
pub struct Relay {
    /// Takes the datagrams for the peer.
    pub outgoing: mpsc::Sender<Bytes>,
    /// Gives those of the peer.
    pub incoming: mpsc::Receiver<Bytes>,
    /// Bits a second that each side may send, which it is to keep to. The
    /// headers of IP and UDP are among them.
    pub rate: u64,
}

/// Where a host waits for its clients.
///
/// A backend admits clients in the background and holds no more of them
/// than it has places for, so a host that asks seldom keeps them waiting and
/// one that never asks costs nothing.
pub trait Listener: Send {
    /// Waits up to `timeout` for a client and returns it, or `None` when no
    /// client arrived in that time.
    fn accept(&mut self, timeout: Duration) -> Option<Accepted>;
}

/// Ends a connection from outside, whatever its halves are doing.
///
/// A call on either half waits for the peer, and a peer may take what it is
/// sent so slowly that the wait has no end. Whoever is not that patient ends
/// it with this, from another thread.
pub trait HangUp: Send + Sync {
    /// Ends the connection at once and without waiting. The peer sees it
    /// lost, with what was on its way. A call on either half that waits
    /// returns [`TransportError::Lost`], and later ones fail as they do once
    /// a connection was lost.
    ///
    /// Does nothing to a connection that has ended.
    fn hang_up(&self);
}

/// A client that was accepted.
pub struct Accepted {
    /// The connection to it.
    pub connection: Connection,
    /// The identity it proved. Any client proves one: whether it is one that
    /// the host knows is for whoever accepts it to see.
    pub client: Fingerprint,
    /// What ends the connection when the client does not let go of it.
    pub hang_up: Box<dyn HangUp>,
}

impl fmt::Debug for Accepted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Accepted")
            .field("client", &self.client)
            .finish_non_exhaustive()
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
    /// The peer broke the rules of the transport, and this side ended the
    /// connection for it.
    #[error("the connection was ended: {0}")]
    BrokenRules(&'static str),
    /// The message is larger than the transport sends.
    #[error("a message of {len} bytes exceeds the limit of {limit} bytes")]
    MessageTooLarge {
        /// Length of the rejected message.
        len: usize,
        /// Largest message the transport sends.
        limit: usize,
    },
    /// The connection to the peer could not be established.
    #[error("could not connect: {0}")]
    Connect(String),
    /// Whoever answered is not the host that was called.
    #[error("the host proved the identity {proved}, not {expected}")]
    AnotherHost {
        /// The identity it proved.
        proved: Fingerprint,
        /// That of the host.
        expected: Fingerprint,
    },
    /// The transport itself could not be set up.
    #[error("the transport could not be set up")]
    Setup(#[source] Box<dyn std::error::Error + Send + Sync>),
}
