//! The sending half of a QUIC connection.

use std::sync::Arc;

use bytes::Bytes;
use quinn::SendStream;

use super::config::MAX_MESSAGE_LEN;
use super::datagrams::Datagrams;
use super::line::CLOSE_ABORTED;
use super::link::Link;
use super::outgoing::Outgoing;
use super::patience::while_acknowledging;
use super::prompt::QuicPromptSender;
use super::reliable;
use crate::{Delivery, HangUp, MessageSender, PromptSender, TransportError};

pub(super) struct QuicSender {
    link: Arc<Link>,
    /// The stream of reliable messages, opened by the first of them.
    reliable: Option<SendStream>,
    datagrams: Datagrams,
    outgoing: Outgoing,
    closed: bool,
}

impl QuicSender {
    pub(super) fn new(link: Arc<Link>, datagrams: Datagrams, outgoing: Outgoing) -> Self {
        Self {
            link,
            reliable: None,
            datagrams,
            outgoing,
            closed: false,
        }
    }

    fn send_reliable(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        let length = length_of(&message)?;
        let mut chunks = [
            Bytes::copy_from_slice(&length.to_le_bytes()),
            Bytes::from(message),
        ];

        let Self { link, reliable, .. } = self;
        let line = &link.line;
        link.endpoint.runtime.block_on(async {
            let mut stream = match reliable.take() {
                Some(stream) => stream,
                None => reliable::open(line).await?,
            };
            let written = reliable::write_all(line, &mut stream, &mut chunks).await;
            *reliable = Some(stream);
            written?.map_err(|error| reliable::write_error(line, error))
        })
    }
}

/// The length of `message`, as it travels.
///
/// # Errors
///
/// Returns [`TransportError::MessageTooLarge`] for one larger than this
/// transport sends.
pub(super) fn length_of(message: &[u8]) -> Result<u32, TransportError> {
    let too_large = TransportError::MessageTooLarge {
        len: message.len(),
        limit: MAX_MESSAGE_LEN,
    };
    if message.len() > MAX_MESSAGE_LEN {
        return Err(too_large);
    }
    u32::try_from(message.len()).map_err(|_| too_large)
}

impl MessageSender for QuicSender {
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        length_of(&message)?;
        match delivery {
            Delivery::Reliable => self.send_reliable(message),
            Delivery::Unreliable => {
                let Self {
                    link, datagrams, ..
                } = self;
                link.endpoint.runtime.block_on(datagrams.send(&message))
            }
        }
    }

    fn is_congested(&mut self) -> bool {
        self.datagrams.is_congested()
    }

    fn capacity(&self) -> Option<u64> {
        self.datagrams.capacity()
    }

    /// Never: this connection has one way, and ends with it.
    fn was_interrupted(&mut self) -> bool {
        false
    }

    fn prompt(&self) -> Box<dyn PromptSender> {
        Box::new(QuicPromptSender::new(
            Arc::clone(&self.link),
            self.outgoing.clone(),
        ))
    }

    fn hang_up(&self) -> Box<dyn HangUp> {
        Box::new(self.link.line.connection.clone())
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }

        let Self {
            link,
            reliable,
            datagrams,
            ..
        } = self;
        let line = &link.line;
        link.endpoint.runtime.block_on(async {
            // The end of the reliable stream is how the peer learns that this
            // is an orderly close: the frame that closes the connection
            // travels once and may be lost. The stream is opened for that
            // alone if nothing reliable was ever sent.
            let ending = match reliable.take() {
                Some(stream) => Ok(stream),
                None => reliable::open(line).await,
            };

            // Closing a QUIC connection discards what is still in transit.
            // Every datagram leaves first, and the end of the reliable
            // stream after them: once the peer has acknowledged it, what
            // left before it has had its chance to arrive.
            let delivery = async {
                datagrams.drained().await;
                if let Ok(mut stream) = ending {
                    let _ = stream.finish();
                    let _ = stream.stopped().await;
                }
            };
            let _ = while_acknowledging(line, delivery).await;
        });

        // A connection that was lost stays lost: closing it now would only
        // hide how it ended.
        if let Some(failure) = line.failure() {
            return Err(failure);
        }
        line.close_in_order();
        Ok(())
    }
}

impl Drop for QuicSender {
    /// A sender dropped without being closed tells the peer right away that
    /// the connection is lost, even while the receiving half lives on.
    fn drop(&mut self) {
        if !self.closed {
            self.link.line.connection.close(CLOSE_ABORTED, b"dropped");
        }
    }
}
