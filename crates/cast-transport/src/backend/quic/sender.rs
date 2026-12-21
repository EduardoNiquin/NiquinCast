//! The sending half of a QUIC connection.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::FutureExt;
use quinn::{SendStream, WriteError};

use super::config::MAX_MESSAGE_LEN;
use super::congestion::RealTimeController;
use super::in_flight::{InFlight, PathState};
use super::link::{CLOSE_ABORTED, Link, RELIABLE_STREAM, SINGLE_MESSAGE_STREAM, Violation};
use crate::{Delivery, MessageSender, TransportError};

const NOT_TAKING: Violation = "the peer stopped taking data";
const NOT_ACKNOWLEDGING: Violation = "the peer stopped acknowledging data";

/// How often the state of the path is written to the log, while somebody
/// asks whether the connection is congested.
const PATH_LOG_INTERVAL: Duration = Duration::from_secs(1);

pub(super) struct QuicSender {
    link: Arc<Link>,
    /// The stream of reliable messages, opened by the first of them.
    reliable: Option<SendStream>,
    /// A stream opened ahead of the unreliable message that will use it.
    spare: Option<SendStream>,
    in_flight: InFlight,
    closed: bool,
    /// When the state of the path was last written to the log.
    path_logged: Instant,
}

impl QuicSender {
    pub(super) fn new(link: Arc<Link>) -> Self {
        Self {
            link,
            reliable: None,
            spare: None,
            in_flight: InFlight::default(),
            closed: false,
            path_logged: Instant::now(),
        }
    }

    fn send_reliable(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        let too_large = || TransportError::MessageTooLarge {
            len: message.len(),
            limit: MAX_MESSAGE_LEN,
        };
        let length = u32::try_from(message.len()).map_err(|_| too_large())?;
        let mut chunks = [
            Bytes::copy_from_slice(&length.to_le_bytes()),
            Bytes::from(message),
        ];

        let Self { link, reliable, .. } = self;
        link.endpoint.runtime.block_on(async {
            let mut stream = match reliable.take() {
                Some(stream) => stream,
                None => open_reliable(link).await?,
            };
            let written = write_all(link, &mut stream, &mut chunks).await;
            *reliable = Some(stream);
            written?.map_err(|error| write_error(link, error))
        })
    }

    fn send_single(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        let len = message.len();
        // Handed over as they are: the message is not copied again.
        let mut chunks = [
            Bytes::from_static(&[SINGLE_MESSAGE_STREAM]),
            Bytes::from(message),
        ];

        let Self {
            link,
            spare,
            in_flight,
            ..
        } = self;
        link.endpoint.runtime.block_on(async {
            let mut stream = match spare.take() {
                Some(stream) => stream,
                None => open(link).await?,
            };

            match write_all(link, &mut stream, &mut chunks).await? {
                Ok(()) => {}
                // The peer discarded the message, which this class allows.
                Err(WriteError::Stopped(_)) => return Ok(()),
                Err(error) => return Err(write_error(link, error)),
            }

            // Finishing fails only on a stream that is already finished.
            let _ = stream.finish();
            let acknowledged = stream.stopped();
            in_flight.track(len, async {
                // However it ends, the message is no longer in flight.
                let _ = acknowledged.await;
            });
            Ok(())
        })
    }
}

impl MessageSender for QuicSender {
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if message.len() > MAX_MESSAGE_LEN {
            return Err(TransportError::MessageTooLarge {
                len: message.len(),
                limit: MAX_MESSAGE_LEN,
            });
        }
        match delivery {
            Delivery::Reliable => self.send_reliable(message),
            Delivery::Unreliable => self.send_single(message),
        }
    }

    fn is_congested(&mut self) -> bool {
        if self.spare.is_none() {
            // Polled once: either the peer has room for another stream now,
            // or it is still working through the ones it has.
            match self.link.connection.open_uni().now_or_never() {
                Some(Ok(stream)) => self.spare = Some(stream),
                None => return true,
                // The connection is gone, which the next send reports.
                Some(Err(_)) => return false,
            }
        }

        let now = Instant::now();
        let path = self.link.connection.stats().path;
        let state = PathState {
            round_trip: path.rtt,
            congestion_window: path.cwnd,
        };
        let backed_up = self.in_flight.is_backed_up(state, now);
        // What the path is like explains most of what a stream does on it,
        // and it is the sending side that knows.
        if now.saturating_duration_since(self.path_logged) >= PATH_LOG_INTERVAL {
            self.path_logged = now;
            tracing::debug!(
                round_trip_ms = path.rtt.as_millis(),
                congestion_window = path.cwnd,
                in_flight = self.in_flight.bytes(),
                backed_up,
                lost_packets = path.lost_packets,
                congestion_events = path.congestion_events,
                "the path"
            );
        }
        backed_up
    }

    /// What the congestion controller of the connection found the path to
    /// carry.
    fn capacity(&self) -> Option<u64> {
        let controller = self.link.connection.congestion_state().into_any();
        // Every connection of this transport is given this controller.
        let controller = controller.downcast::<RealTimeController>().ok()?;
        controller.carried()
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }

        let Self {
            link,
            reliable,
            spare,
            in_flight,
            ..
        } = self;
        link.endpoint.runtime.block_on(async {
            // An unused stream ends empty, which the peer ignores.
            drop(spare.take());

            // The end of the reliable stream is how the peer learns that this
            // is an orderly close: the frame that closes the connection
            // travels once and may be lost. The stream is opened for that
            // alone if nothing reliable was ever sent.
            let ending = match reliable.take() {
                Some(stream) => Ok(stream),
                None => open_reliable(link).await,
            };

            // Closing a QUIC connection discards what is still in transit, so
            // everything sent must be acknowledged first.
            let delivery = async {
                if let Ok(mut stream) = ending {
                    let _ = stream.finish();
                    let _ = stream.stopped().await;
                }
                in_flight.drain().await;
            };
            acknowledged(link, delivery).await;
        });

        // A connection that was lost stays lost: closing it now would only
        // hide how it ended.
        if let Some(failure) = link.failure() {
            return Err(failure);
        }
        link.close_in_order();
        Ok(())
    }
}

impl Drop for QuicSender {
    /// A sender dropped without being closed tells the peer right away that
    /// the connection is lost, even while the receiving half lives on.
    fn drop(&mut self) {
        if !self.closed {
            self.link.connection.close(CLOSE_ABORTED, b"dropped");
        }
    }
}

/// Waits for one step of a send that needs the peer to take data: a stream
/// to open, or room for some bytes.
///
/// A step that takes longer than the peer may stall ends the connection.
async fn taken<T>(link: &Link, step: impl Future<Output = T>) -> Result<T, TransportError> {
    let waited = tokio::time::timeout(link.stall_timeout, step).await;
    waited.map_err(|_| link.give_up(NOT_TAKING))
}

/// Waits for `delivery`, which ends once the peer has acknowledged what it
/// was sent.
///
/// The time it takes has no limit: a slow link needs as long as it needs.
/// What has one is the time the peer may go without acknowledging anything,
/// after which the connection ends. A peer that vanishes ends the wait
/// sooner, through the idle timeout.
async fn acknowledged(link: &Link, delivery: impl Future<Output = ()>) {
    tokio::pin!(delivery);
    let mut seen = link.acknowledgements();
    while tokio::time::timeout(link.stall_timeout, &mut delivery)
        .await
        .is_err()
    {
        let acknowledgements = link.acknowledgements();
        if acknowledgements == seen {
            link.give_up(NOT_ACKNOWLEDGING);
            return;
        }
        seen = acknowledgements;
    }
}

async fn open(link: &Link) -> Result<SendStream, TransportError> {
    let opened = taken(link, link.connection.open_uni()).await?;
    opened.map_err(|end| link.error(&end))
}

/// Opens the stream that carries every reliable message.
async fn open_reliable(link: &Link) -> Result<SendStream, TransportError> {
    let mut stream = open(link).await?;
    let announced = taken(link, stream.write_all(&[RELIABLE_STREAM])).await?;
    announced.map_err(|error| write_error(link, error))?;
    Ok(stream)
}

/// Writes all of `chunks` on `stream`, at the pace the peer takes them.
///
/// Returns what the stream said, or the error of a peer that was given up
/// on: every part that is taken gives the peer its time again.
async fn write_all(
    link: &Link,
    stream: &mut SendStream,
    mut chunks: &mut [Bytes],
) -> Result<Result<(), WriteError>, TransportError> {
    while !chunks.is_empty() {
        match taken(link, stream.write_chunks(chunks)).await? {
            Ok(written) => chunks = &mut chunks[written.chunks..],
            Err(error) => return Ok(Err(error)),
        }
    }
    Ok(Ok(()))
}

fn write_error(link: &Link, error: WriteError) -> TransportError {
    match error {
        WriteError::ConnectionLost(end) => link.error(&end),
        other => TransportError::Lost(other.to_string()),
    }
}
