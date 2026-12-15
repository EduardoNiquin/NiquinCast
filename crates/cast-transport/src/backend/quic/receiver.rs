//! The receiving half of a QUIC connection.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use quinn::{ReadError, ReadExactError, ReadToEndError, RecvStream};
use tokio::sync::mpsc;

use super::{CLOSE_VIOLATION, Link, RELIABLE_STREAM, SINGLE_MESSAGE_STREAM, is_orderly};
use crate::{MessageReceiver, TransportError};

/// A way in which the peer broke the rules of this transport.
type Violation = &'static str;

const OVERSIZED: Violation = "the peer sent a message over the size limit";
const TRUNCATED: Violation = "the peer cut a reliable message short";
const ABANDONED: Violation = "the peer abandoned its reliable stream";
const DUPLICATED: Violation = "the peer opened a second reliable stream";
const UNKNOWN_KIND: Violation = "the peer opened a stream of an unknown kind";

/// What the background task reports to the receiver.
pub(super) enum Event {
    Message(Vec<u8>),
    /// The connection ended in an orderly way.
    Ended,
    /// The connection ended any other way, for the reason given.
    Lost(String),
}

pub(super) struct QuicReceiver {
    /// Keeps the connection open while this half is alive.
    _link: Arc<Link>,
    events: mpsc::Receiver<Event>,
    ended: bool,
}

impl QuicReceiver {
    pub(super) fn new(link: Arc<Link>, events: mpsc::Receiver<Event>) -> Self {
        Self {
            _link: link,
            events,
            ended: false,
        }
    }
}

impl MessageReceiver for QuicReceiver {
    fn recv(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        if self.ended {
            return Ok(None);
        }
        match self.events.blocking_recv() {
            Some(Event::Message(message)) => Ok(Some(message)),
            Some(Event::Ended) => {
                self.ended = true;
                Ok(None)
            }
            Some(Event::Lost(reason)) => Err(TransportError::Lost(reason)),
            None => Err(TransportError::Lost(
                "the connection is no longer being read".to_owned(),
            )),
        }
    }
}

/// Reads everything the peer sends and reports it through `events`, until the
/// connection ends.
///
/// All streams are read by this one task, in the order their data arrives.
/// Messages that reach this machine in order are therefore delivered in
/// order; a message only overtakes another that is still incomplete.
pub(super) async fn run(
    connection: quinn::Connection,
    events: mpsc::Sender<Event>,
    max_message_len: usize,
) {
    let reliable_seen = Arc::new(AtomicBool::new(false));
    let mut reads = FuturesUnordered::new();
    let mut violation: Option<Violation> = None;

    let end = loop {
        tokio::select! {
            // Finishing what is in flight comes before admitting more.
            biased;
            Some(outcome) = reads.next(), if !reads.is_empty() => {
                violation = violation.or(Result::<(), Violation>::err(outcome));
            }
            accepted = connection.accept_uni() => match accepted {
                Ok(stream) => {
                    let reader = Reader {
                        connection: connection.clone(),
                        events: events.clone(),
                        reliable_seen: Arc::clone(&reliable_seen),
                        max_message_len,
                    };
                    reads.push(reader.read(stream));
                }
                Err(error) => break error,
            },
        }
    };

    // Streams that arrived before the connection ended can still be read.
    while let Some(outcome) = reads.next().await {
        violation = violation.or(Result::<(), Violation>::err(outcome));
    }

    let event = match violation {
        Some(violation) => Event::Lost(violation.to_owned()),
        None if is_orderly(&end) => Event::Ended,
        None => Event::Lost(end.to_string()),
    };
    // Nobody is listening if the receiver is already gone.
    let _ = events.send(event).await;
}

/// Reads one incoming stream.
struct Reader {
    connection: quinn::Connection,
    events: mpsc::Sender<Event>,
    reliable_seen: Arc<AtomicBool>,
    max_message_len: usize,
}

impl Reader {
    /// Reads `stream` to its end. A violation closes the connection.
    async fn read(self, mut stream: RecvStream) -> Result<(), Violation> {
        let mut kind = [0];
        if stream.read_exact(&mut kind).await.is_err() {
            // Given up, or cut by the end of the connection, before saying
            // what it carried.
            return Ok(());
        }

        let outcome = match kind[0] {
            SINGLE_MESSAGE_STREAM => self.read_single(&mut stream).await,
            RELIABLE_STREAM if self.reliable_seen.swap(true, Ordering::Relaxed) => Err(DUPLICATED),
            RELIABLE_STREAM => self.read_reliable(&mut stream).await,
            _ => Err(UNKNOWN_KIND),
        };
        if let Err(violation) = outcome {
            self.connection.close(CLOSE_VIOLATION, violation.as_bytes());
        }
        outcome
    }

    async fn read_single(&self, stream: &mut RecvStream) -> Result<(), Violation> {
        // Taking the place in the queue first bounds how many messages are
        // held in memory when the receiver falls behind.
        let Ok(place) = self.events.reserve().await else {
            return Ok(());
        };

        match stream.read_to_end(self.max_message_len).await {
            Ok(message) => {
                place.send(Event::Message(message));
                Ok(())
            }
            Err(ReadToEndError::TooLong) => Err(OVERSIZED),
            // Given up by the sender, or cut by the end of the connection:
            // the message is lost, as this class allows.
            Err(ReadToEndError::Read(_)) => Ok(()),
        }
    }

    async fn read_reliable(&self, stream: &mut RecvStream) -> Result<(), Violation> {
        loop {
            let mut length = [0; 4];
            match stream.read_exact(&mut length).await {
                Ok(()) => {}
                // The sender finished the stream between two messages.
                Err(ReadExactError::FinishedEarly(0)) => return Ok(()),
                Err(error) => return reliable_failure(&error),
            }
            let length = usize::try_from(u32::from_le_bytes(length)).map_err(|_| OVERSIZED)?;
            if length > self.max_message_len {
                return Err(OVERSIZED);
            }

            let mut message = vec![0; length];
            if let Err(error) = stream.read_exact(&mut message).await {
                return reliable_failure(&error);
            }
            if self.events.send(Event::Message(message)).await.is_err() {
                return Ok(());
            }
        }
    }
}

/// A reliable stream may be cut short only by the end of the connection.
fn reliable_failure(error: &ReadExactError) -> Result<(), Violation> {
    match error {
        ReadExactError::ReadError(ReadError::ConnectionLost(_)) => Ok(()),
        ReadExactError::FinishedEarly(_) => Err(TRUNCATED),
        ReadExactError::ReadError(_) => Err(ABANDONED),
    }
}
