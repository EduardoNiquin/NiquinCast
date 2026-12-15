//! Puts protocol messages on a transport.

use cast_proto::Message;
use cast_transport::{Delivery, MessageReceiver, MessageSender, TransportError};

use crate::SessionError;

/// Sends `message` with the delivery class the protocol assigns to it and
/// returns the number of bytes handed to the transport.
pub(crate) fn send(
    sender: &mut dyn MessageSender,
    message: &Message,
) -> Result<usize, TransportError> {
    let bytes = message.encode();
    let len = bytes.len();
    sender.send(delivery_of(message), bytes)?;
    Ok(len)
}

/// Waits for the next message and returns it with the number of bytes it
/// took on the transport, or `None` once the peer has closed the connection.
pub(crate) fn recv(
    receiver: &mut dyn MessageReceiver,
) -> Result<Option<(Message, usize)>, SessionError> {
    let Some(bytes) = receiver.recv()? else {
        return Ok(None);
    };
    Ok(Some((Message::decode(&bytes)?, bytes.len())))
}

/// The delivery class of each message, as specified in `docs/protocol.md`.
const fn delivery_of(message: &Message) -> Delivery {
    match message {
        Message::Hello { .. } => Delivery::Reliable,
        // A frame that arrives late is worthless: a newer one replaces it.
        Message::Video(_) => Delivery::Unreliable,
    }
}
