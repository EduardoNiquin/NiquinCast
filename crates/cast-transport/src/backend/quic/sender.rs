//! The sending half of a QUIC connection.

use std::sync::Arc;
use std::time::Duration;

use quinn::{SendStream, WriteError};
use tokio::task::JoinSet;

use super::{CLOSE_DONE, Link, RELIABLE_STREAM, SINGLE_MESSAGE_STREAM, transport_error};
use crate::{Delivery, MessageSender, TransportError};

/// How long an orderly close waits for the peer to acknowledge what was sent.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct QuicSender {
    link: Arc<Link>,
    max_message_len: usize,
    /// The stream of reliable messages, opened by the first of them.
    reliable: Option<SendStream>,
    /// One task per finished stream the peer has not fully acknowledged yet.
    unacknowledged: JoinSet<()>,
    closed: bool,
}

impl QuicSender {
    pub(super) fn new(link: Arc<Link>, max_message_len: usize) -> Self {
        Self {
            link,
            max_message_len,
            reliable: None,
            unacknowledged: JoinSet::new(),
            closed: false,
        }
    }

    fn send_reliable(&mut self, message: &[u8]) -> Result<(), TransportError> {
        let too_large = || TransportError::MessageTooLarge {
            len: message.len(),
            limit: self.max_message_len,
        };
        let length = u32::try_from(message.len()).map_err(|_| too_large())?;

        let Self { link, reliable, .. } = self;
        link.endpoint.runtime.block_on(async {
            let mut stream = if let Some(stream) = reliable.take() {
                stream
            } else {
                let mut stream = link.connection.open_uni().await.map_err(open_error)?;
                stream
                    .write_all(&[RELIABLE_STREAM])
                    .await
                    .map_err(write_error)?;
                stream
            };

            let written = async {
                stream.write_all(&length.to_le_bytes()).await?;
                stream.write_all(message).await
            }
            .await;
            *reliable = Some(stream);
            written.map_err(write_error)
        })
    }

    fn send_single(&mut self, message: &[u8]) -> Result<(), TransportError> {
        let Self {
            link,
            unacknowledged,
            ..
        } = self;
        link.endpoint.runtime.block_on(async {
            let mut stream = link.connection.open_uni().await.map_err(open_error)?;

            let written = async {
                stream.write_all(&[SINGLE_MESSAGE_STREAM]).await?;
                stream.write_all(message).await
            }
            .await;
            match written {
                Ok(()) => {}
                // The peer discarded the message, which this class allows.
                Err(WriteError::Stopped(_)) => return Ok(()),
                Err(error) => return Err(write_error(error)),
            }

            finish(&mut stream, unacknowledged);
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
            Delivery::Reliable => self.send_reliable(&message),
            Delivery::Unreliable => self.send_single(&message),
        }
    }

    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }

        let Self {
            link,
            reliable,
            unacknowledged,
            ..
        } = self;
        link.endpoint.runtime.block_on(async {
            if let Some(mut stream) = reliable.take() {
                finish(&mut stream, unacknowledged);
            }

            // Closing a QUIC connection discards what is still in transit, so
            // everything sent must be acknowledged first.
            let acknowledged = async { while unacknowledged.join_next().await.is_some() {} };
            if tokio::time::timeout(FLUSH_TIMEOUT, acknowledged)
                .await
                .is_err()
            {
                tracing::warn!("closing a connection whose peer did not acknowledge every message");
            }
        });
        link.connection.close(CLOSE_DONE, b"done");
    }
}

/// Ends `stream` and remembers it until the peer has acknowledged all of it.
///
/// Must run inside the runtime.
fn finish(stream: &mut SendStream, unacknowledged: &mut JoinSet<()>) {
    // Finishing fails only on a stream that is already finished.
    let _ = stream.finish();
    let acknowledged = stream.stopped();
    unacknowledged.spawn(async move {
        let _ = acknowledged.await;
    });

    // Forget the streams acknowledged since the last call.
    while unacknowledged.try_join_next().is_some() {}
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the signature `map_err` expects"
)]
fn open_error(error: quinn::ConnectionError) -> TransportError {
    transport_error(&error)
}

fn write_error(error: WriteError) -> TransportError {
    match error {
        WriteError::ConnectionLost(error) => transport_error(&error),
        other => TransportError::Lost(other.to_string()),
    }
}
