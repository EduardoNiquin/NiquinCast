//! The exchange of greetings that opens every connection.

use std::time::{Duration, Instant};

use cast_proto::{Message, PROTOCOL_VERSION};
use cast_transport::Connection;

use crate::messaging::{self, Incoming};
use crate::{SessionError, StopSignal};

/// What a peer is allowed before it has greeted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// How long the peer may take to greet.
    pub(crate) patience: Duration,
    /// How many messages may overtake the greeting.
    pub(crate) early_messages: u32,
}

/// The limits that `docs/protocol.md` sets.
pub(crate) const PROTOCOL_LIMITS: Limits = Limits {
    patience: Duration::from_secs(5),
    early_messages: 64,
};

/// How an exchange of greetings ended, when it did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Both sides know each other: the stream can start.
    Greeted,
    /// A stop was requested before the peer greeted.
    Stopped,
}

/// Introduces this side to the peer and waits for the peer to do the same,
/// within `limits`.
///
/// Both sides greet without waiting for the other, so neither blocks.
pub(crate) fn perform(
    connection: &mut Connection,
    limits: Limits,
    stop: &StopSignal,
) -> Result<Outcome, SessionError> {
    messaging::send(
        connection.sender.as_mut(),
        &Message::Hello {
            version: PROTOCOL_VERSION,
        },
    )?;

    let deadline = Instant::now() + limits.patience;
    let mut early_messages = 0;
    loop {
        let message = match messaging::recv(connection.receiver.as_mut(), Some(deadline), stop)? {
            Incoming::Message(message, _) => message,
            Incoming::Ended => return Err(SessionError::ClosedBeforeHandshake),
            Incoming::TimedOut => return Err(SessionError::HandshakeTimedOut(limits.patience)),
            Incoming::Stopped => return Ok(Outcome::Stopped),
        };
        match message {
            Message::Hello {
                version: PROTOCOL_VERSION,
            } => return Ok(Outcome::Greeted),
            Message::Hello { version } => {
                return Err(SessionError::IncompatibleVersion {
                    ours: PROTOCOL_VERSION,
                    theirs: version,
                });
            }
            // An unreliable message may overtake the greeting. It cannot be
            // used yet, so it counts as lost. A peer that sends many is not
            // one whose greeting is merely late.
            Message::Video(_) if early_messages < limits.early_messages => early_messages += 1,
            Message::Video(_) => {
                return Err(SessionError::TooMuchBeforeHandshake(limits.early_messages));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Codec, EncodedFrame};
    use cast_proto::VideoPacket;
    use cast_transport::Received;

    use super::*;
    use crate::testing::ScriptedPeer;

    /// Longer than anything here takes: a test that waits it out has failed.
    const PATIENT: Limits = Limits {
        patience: Duration::from_secs(10),
        early_messages: 2,
    };

    #[test]
    fn the_limits_of_the_greeting_are_the_ones_the_protocol_document_gives() {
        // Spelled out: a number that changes here changes the protocol.
        assert_eq!(PROTOCOL_LIMITS.patience, Duration::from_secs(5));
        assert_eq!(PROTOCOL_LIMITS.early_messages, 64);
    }

    fn greeting() -> Received {
        let hello = Message::Hello {
            version: PROTOCOL_VERSION,
        };
        Received::Message(hello.encode())
    }

    fn video() -> Received {
        let frame = EncodedFrame {
            codec: Codec::Raw,
            keyframe: true,
            pts: Duration::ZERO,
            data: Vec::new(),
        };
        Received::Message(Message::Video(VideoPacket { sequence: 0, frame }).encode())
    }

    fn outcome(
        script: impl IntoIterator<Item = Received>,
        limits: Limits,
    ) -> Result<Outcome, SessionError> {
        let mut connection = ScriptedPeer::saying(script).connection();
        perform(&mut connection, limits, &StopSignal::new())
    }

    #[test]
    fn a_peer_that_greets_is_accepted() {
        assert_eq!(outcome([greeting()], PATIENT).unwrap(), Outcome::Greeted);
    }

    #[test]
    fn a_silent_peer_fails_the_greeting_when_its_time_is_up() {
        let hurried = Limits {
            patience: Duration::from_millis(40),
            ..PATIENT
        };
        let started = Instant::now();

        let error = outcome([], hurried).unwrap_err();

        assert!(
            matches!(error, SessionError::HandshakeTimedOut(waited) if waited == hurried.patience),
            "the greeting failed with {error:?}"
        );
        assert!(
            started.elapsed() >= hurried.patience,
            "the wait ended early"
        );
    }

    #[test]
    fn messages_that_overtake_the_greeting_are_discarded() {
        let script = [video(), video(), greeting()];

        assert_eq!(outcome(script, PATIENT).unwrap(), Outcome::Greeted);
    }

    #[test]
    fn a_peer_that_sends_too_much_before_greeting_is_refused() {
        let script = [video(), video(), video(), greeting()];

        let error = outcome(script, PATIENT).unwrap_err();

        assert!(
            matches!(error, SessionError::TooMuchBeforeHandshake(2)),
            "the greeting failed with {error:?}"
        );
    }

    #[test]
    fn a_stop_request_ends_the_wait_for_the_greeting() {
        let mut connection = ScriptedPeer::silent().connection();
        let stop = StopSignal::new();
        stop.request();

        let outcome = perform(&mut connection, PATIENT, &stop).unwrap();

        assert_eq!(outcome, Outcome::Stopped);
    }
}
