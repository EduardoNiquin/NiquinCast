//! One QUIC connection as this side sees it: how it ends, and why.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use quinn::{ConnectionError, VarInt};

use crate::TransportError;

/// First byte of the stream that carries every reliable message.
pub(super) const RELIABLE_STREAM: u8 = 0x00;

// Codes sent when closing a connection. Zero is what QUIC itself sends for a
// connection that is dropped without a word, so it has no meaning here.

/// The sender closed the connection after delivering its messages.
pub(super) const CLOSE_DONE: VarInt = VarInt::from_u32(1);
/// The connection was dropped without being closed.
pub(super) const CLOSE_ABORTED: VarInt = VarInt::from_u32(2);
/// The peer broke the rules of this transport.
pub(super) const CLOSE_VIOLATION: VarInt = VarInt::from_u32(3);
/// The path of the connection stopped working, and what it carried goes on
/// by another connection between the same two.
pub(super) const CLOSE_MOVED: VarInt = VarInt::from_u32(4);

const NO_DATAGRAMS: Violation = "the peer takes no datagrams";

/// A way in which a peer broke the rules of this transport.
pub(super) type Violation = &'static str;

/// What `end` says of why a connection ended or never came about, in one line of
/// plain characters. The peer may give a reason of its own, and that goes to
/// logs and terminals here: what else is in it is written by its number.
pub(super) fn in_words(end: &ConnectionError) -> String {
    let is_plain = |c: char| c == ' ' || c.is_ascii_graphic();
    let said = end.to_string();
    let mut plain = String::with_capacity(said.len());
    for c in said.chars() {
        if is_plain(c) {
            plain.push(c);
        } else {
            plain.extend(c.escape_unicode());
        }
    }
    plain
}

/// Why a connection ended that did not end in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Loss {
    /// The peer broke the rules, and this side ended it.
    Breach(Violation),
    /// It stopped working, or the peer ended it.
    Gone(String),
}

impl Loss {
    /// That it stopped working, as `reason` says.
    pub(super) fn gone(reason: impl Into<String>) -> Self {
        Self::Gone(reason.into())
    }
}

impl fmt::Display for Loss {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Breach(violation) => violation,
            Self::Gone(reason) => reason,
        })
    }
}

impl From<Loss> for TransportError {
    fn from(loss: Loss) -> Self {
        match loss {
            Loss::Breach(violation) => Self::BrokenRules(violation),
            Loss::Gone(reason) => Self::Lost(reason),
        }
    }
}

/// A connection, shared by all that send on it. Whoever holds one does not
/// keep the socket it runs on.
#[derive(Debug, Clone)]
pub(super) struct Line {
    pub(super) connection: quinn::Connection,
    pub(super) fate: Arc<Fate>,
    /// How long the peer may go without taking or acknowledging data that
    /// waits for it.
    pub(super) stall_timeout: Duration,
}

impl Line {
    pub(super) fn of(connection: quinn::Connection, stall_timeout: Duration) -> Self {
        Self {
            connection,
            fate: Arc::default(),
            stall_timeout,
        }
    }

    /// The error a caller gets for an operation the end of the connection
    /// prevented.
    pub(super) fn error(&self, end: &ConnectionError) -> TransportError {
        match self.fate.of(end) {
            Ok(()) => TransportError::Closed,
            Err(loss) => loss.into(),
        }
    }

    /// How the connection failed, unless it is open or ended in an orderly
    /// way.
    pub(super) fn failure(&self) -> Option<TransportError> {
        let end = self.connection.close_reason()?;
        match self.error(&end) {
            TransportError::Closed => None,
            failure => Some(failure),
        }
    }

    /// The error of a connection on which no datagram can be sent: it has
    /// ended, or the peer broke the mapping, for which it ends.
    pub(super) fn takes_no_datagrams(&self) -> TransportError {
        match self.failure() {
            Some(failure) => failure,
            None if self.connection.close_reason().is_some() => TransportError::Closed,
            None => self.give_up(Loss::Breach(NO_DATAGRAMS)),
        }
    }

    /// Ends the connection because the peer broke the rules or stalled, and
    /// returns the error that says so.
    pub(super) fn give_up(&self, why: Loss) -> TransportError {
        self.fate.disconnect(&self.connection, why).into()
    }

    /// Ends the connection in an orderly way, which tells the peer that
    /// everything it was sent has arrived.
    pub(super) fn close_in_order(&self) {
        // Said before the connection closes, so that whoever sees it closed
        // already knows how.
        self.fate.closed_here.store(true, Ordering::Relaxed);
        self.connection.close(CLOSE_DONE, b"done");
    }

    /// Tells the peer right away that this side is gone. Does nothing if the
    /// connection was already closed in an orderly way.
    pub(super) fn let_go(&self) {
        self.connection.close(CLOSE_ABORTED, b"dropped");

        // What the path was like explains most of what a stream did on it.
        let path = self.connection.stats().path;
        tracing::debug!(
            round_trip_ms = path.rtt.as_millis(),
            congestion_window = path.cwnd,
            sent_packets = path.sent_packets,
            lost_packets = path.lost_packets,
            congestion_events = path.congestion_events,
            "the connection ended"
        );
    }

    /// How much the peer has said so far: a count that grows with every packet
    /// of its that says anything, and with nothing that others send. QUIC
    /// counts datagrams of UDP before it knows whose they are, and frames
    /// once it has decrypted them, and no packet twice.
    pub(super) fn heard(&self) -> u64 {
        let frames = self.connection.stats().frame_rx;
        frames.datagram + frames.stream + frames.acks + frames.ping
    }

    /// ACK frames received so far: a count that grows while the peer
    /// acknowledges what it is sent.
    pub(super) fn acknowledgements(&self) -> u64 {
        self.connection.stats().frame_rx.acks
    }
}

/// What this side knows about how its connection ended, beyond what QUIC
/// says. Both halves and the task that reads share it, so they all tell
/// the same story.
#[derive(Debug, Default)]
pub(super) struct Fate {
    /// Set when this side closes the connection because the peer broke the
    /// rules or stalled.
    given_up: OnceLock<Loss>,
    /// Set when this side closes the connection in an orderly way. QUIC
    /// only says that this side closed it, which is also what it says of a
    /// connection that was dropped.
    closed_here: AtomicBool,
}

impl Fate {
    /// Whether a connection that ended with `end` ended in an orderly way,
    /// and why it was lost if it did not.
    pub(super) fn of(&self, end: &ConnectionError) -> Result<(), Loss> {
        if let Some(why) = self.given_up.get() {
            return Err(why.clone());
        }
        match end {
            ConnectionError::ApplicationClosed(close) if close.error_code == CLOSE_DONE => Ok(()),
            ConnectionError::LocallyClosed if self.closed_here.load(Ordering::Relaxed) => Ok(()),
            ConnectionError::LocallyClosed => Err(Loss::gone("this side dropped the connection")),
            lost => Err(Loss::gone(in_words(lost))),
        }
    }

    /// Whether this side closed the connection because the peer broke the
    /// rules or stalled.
    pub(super) fn is_given_up(&self) -> bool {
        self.given_up.get().is_some()
    }

    /// Whether a connection that ended with `end` was closed by either side
    /// because it was done with the other, and not only with this path.
    pub(super) fn is_for_good(&self, end: &ConnectionError) -> bool {
        let by_the_peer = matches!(
            end,
            ConnectionError::ApplicationClosed(close)
                if [CLOSE_ABORTED, CLOSE_VIOLATION].contains(&close.error_code)
        );
        by_the_peer || self.is_given_up()
    }

    /// Closes `connection` because its peer broke the rules or stalled, as
    /// `why` says. Returns the reason that counts, which is the first: it is
    /// the one that closed.
    pub(super) fn disconnect(&self, connection: &quinn::Connection, why: Loss) -> Loss {
        let first = self.given_up.get_or_init(|| why);
        connection.close(CLOSE_VIOLATION, first.to_string().as_bytes());
        first.clone()
    }
}
