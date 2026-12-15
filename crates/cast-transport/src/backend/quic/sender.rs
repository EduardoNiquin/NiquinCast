//! The sending half of a QUIC connection.

use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use futures_util::FutureExt;
use quinn::{SendStream, WriteError};

use super::in_flight::{InFlight, PathState};
use super::link::{
    CLOSE_ABORTED, CLOSE_DONE, Link, RELIABLE_STREAM, SINGLE_MESSAGE_STREAM, is_orderly,
};
use crate::{Delivery, MessageSender, TransportError};

pub(super) struct QuicSender {
    link: Arc<Link>,
    max_message_len: usize,
    /// The stream of reliable messages, opened by the first of them.
    reliable: Option<SendStream>,
    /// A stream opened ahead of the unreliable message that will use it.
    spare: Option<SendStream>,
    in_flight: InFlight,
    closed: bool,
}

impl QuicSender {
    pub(super) fn new(link: Arc<Link>, max_message_len: usize) -> Self {
        Self {
            link,
            max_message_len,
            reliable: None,
            spare: None,
            in_flight: InFlight::default(),
            closed: false,
        }
    }

    fn send_reliable(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        let too_large = || TransportError::MessageTooLarge {
            len: message.len(),
            limit: self.max_message_len,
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
            let written = stream.write_all_chunks(&mut chunks).await;
            *reliable = Some(stream);
            written.map_err(|error| write_error(link, error))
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

            match stream.write_all_chunks(&mut chunks).await {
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
        if message.len() > self.max_message_len {
            return Err(TransportError::MessageTooLarge {
                len: message.len(),
                limit: self.max_message_len,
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

        let path = self.link.connection.stats().path;
        let path = PathState {
            round_trip: path.rtt,
            congestion_window: path.cwnd,
        };
        self.in_flight.is_backed_up(path, Instant::now())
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
            // everything sent must be acknowledged first. There is no time
            // limit: a slow link needs as long as it needs, and a peer that
            // vanishes ends the wait through the idle timeout.
            if let Ok(mut stream) = ending {
                let _ = stream.finish();
                let _ = stream.stopped().await;
            }
            in_flight.drain().await;
        });

        let lost = link
            .connection
            .close_reason()
            .filter(|end| !is_orderly(end));
        link.connection.close(CLOSE_DONE, b"done");
        lost.map_or(Ok(()), |end| Err(link.error(&end)))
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

async fn open(link: &Link) -> Result<SendStream, TransportError> {
    let opened = link.connection.open_uni().await;
    opened.map_err(|end| link.error(&end))
}

/// Opens the stream that carries every reliable message.
async fn open_reliable(link: &Link) -> Result<SendStream, TransportError> {
    let mut stream = open(link).await?;
    let announced = stream.write_all(&[RELIABLE_STREAM]).await;
    announced.map_err(|error| write_error(link, error))?;
    Ok(stream)
}

fn write_error(link: &Link, error: WriteError) -> TransportError {
    match error {
        WriteError::ConnectionLost(end) => link.error(&end),
        other => TransportError::Lost(other.to_string()),
    }
}
