//! The exchange of greetings that opens every connection.

use cast_proto::{Message, PROTOCOL_VERSION};
use cast_transport::Connection;

use crate::{SessionError, messaging};

/// Introduces this side to the peer and waits for the peer to do the same.
///
/// Both sides greet without waiting for the other, so neither blocks.
pub(crate) fn perform(connection: &mut Connection) -> Result<(), SessionError> {
    messaging::send(
        connection.sender.as_mut(),
        &Message::Hello {
            version: PROTOCOL_VERSION,
        },
    )?;

    loop {
        let bytes = connection
            .receiver
            .recv()?
            .ok_or(SessionError::ClosedBeforeHandshake)?;
        match Message::decode(&bytes)? {
            Message::Hello {
                version: PROTOCOL_VERSION,
            } => return Ok(()),
            Message::Hello { version } => {
                return Err(SessionError::IncompatibleVersion {
                    ours: PROTOCOL_VERSION,
                    theirs: version,
                });
            }
            // An unreliable message may overtake the greeting. It cannot be
            // used yet, so it counts as lost.
            Message::Video(_) => {}
        }
    }
}
