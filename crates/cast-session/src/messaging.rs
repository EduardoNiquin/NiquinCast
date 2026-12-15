//! Puts protocol messages on a transport.

use cast_proto::Message;
use cast_transport::{Delivery, MessageSender, TransportError};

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

/// The delivery class of each message, as specified in `docs/protocol.md`.
const fn delivery_of(message: &Message) -> Delivery {
    match message {
        Message::Hello { .. } => Delivery::Reliable,
        // A frame that arrives late is worthless: a newer one replaces it.
        Message::Video(_) => Delivery::Unreliable,
    }
}
