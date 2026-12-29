//! Prompt messages: each whole in a datagram of its own, which leaves ahead
//! of all others and is neither followed by parity nor kept to be sent again.

use std::sync::Arc;

use bytes::Bytes;

use super::fragment::PROMPT;
use super::line::Line;
use super::link::Link;
use super::outgoing::Outgoing;
use crate::{PromptSender, TransportError};

/// Sends the prompt messages of a connection.
pub(super) struct QuicPromptSender {
    link: Arc<Link>,
    outgoing: Outgoing,
}

impl QuicPromptSender {
    pub(super) fn new(link: Arc<Link>, outgoing: Outgoing) -> Self {
        Self { link, outgoing }
    }
}

impl PromptSender for QuicPromptSender {
    fn send(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        send(&self.link.line, &self.outgoing, &message)
    }
}

/// Queues the prompt `message` on the way out of the connection `line`.
///
/// # Errors
///
/// Those of [`PromptSender::send`].
pub(super) fn send(line: &Line, outgoing: &Outgoing, message: &[u8]) -> Result<(), TransportError> {
    let connection = &line.connection;
    let open = connection.close_reason().is_none();
    let Some(largest) = connection.max_datagram_size().filter(|_| open) else {
        return Err(line.takes_no_datagrams());
    };
    let limit = largest.saturating_sub(1);
    if message.len() > limit {
        return Err(TransportError::MessageTooLarge {
            len: message.len(),
            limit,
        });
    }
    let mut datagram = Vec::with_capacity(1 + message.len());
    datagram.push(PROMPT);
    datagram.extend_from_slice(message);
    outgoing
        .prompt(Bytes::from(datagram))
        .map_err(|_| line.failure().unwrap_or(TransportError::Closed))
}
