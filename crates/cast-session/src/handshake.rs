//! The exchange of greetings that opens every connection.

use std::time::{Duration, Instant};

use cast_frame::Codec;
use cast_proto::{Message, PROTOCOL_VERSION, Window};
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

/// What a side says of itself when it greets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Greeting {
    /// The codecs it has.
    pub(crate) codecs: Vec<Codec>,
    /// Which window it is, if it is a client that says so.
    pub(crate) window: Option<Window>,
}

impl Greeting {
    /// That of a side which is no window and has `codecs`.
    pub(crate) fn with(codecs: &[Codec]) -> Self {
        Self {
            codecs: codecs.to_vec(),
            window: None,
        }
    }
}

/// How an exchange of greetings ended, when it did not fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Both sides know each other: the stream can start.
    Greeted(Greeting),
    /// A stop was requested before the peer greeted.
    Stopped,
}

/// Introduces this side to the peer by its `greeting` and waits for the peer
/// to do the same, within `limits`.
pub(crate) fn perform(
    connection: &mut Connection,
    greeting: Greeting,
    limits: Limits,
    stop: &StopSignal,
) -> Result<Outcome, SessionError> {
    greet(connection, greeting)?;
    hear_the_greeting(connection, limits, stop)
}

/// Introduces this side to the peer by its `greeting`.
///
/// Both sides greet without waiting for the other, so neither blocks.
pub(crate) fn greet(connection: &mut Connection, greeting: Greeting) -> Result<(), SessionError> {
    let Greeting { codecs, window } = greeting;
    let greeting = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs,
        window,
    };
    messaging::send(connection.sender.as_mut(), &greeting)?;
    Ok(())
}

/// Waits for the peer to introduce itself, within `limits`.
pub(crate) fn hear_the_greeting(
    connection: &mut Connection,
    limits: Limits,
    stop: &StopSignal,
) -> Result<Outcome, SessionError> {
    let deadline = Instant::now() + limits.patience;
    let mut early_messages = 0;
    loop {
        let message = match messaging::recv(connection.receiver.as_mut(), Some(deadline), stop)? {
            Incoming::Message(message, _, _) => message,
            Incoming::Ended => return Err(SessionError::ClosedBeforeHandshake),
            Incoming::TimedOut => return Err(SessionError::HandshakeTimedOut(limits.patience)),
            Incoming::Stopped => return Ok(Outcome::Stopped),
        };
        match message {
            Message::Hello {
                version: PROTOCOL_VERSION,
                codecs,
                window,
            } => return Ok(Outcome::Greeted(Greeting { codecs, window })),
            Message::Hello { version, .. } => {
                return Err(SessionError::IncompatibleVersion {
                    ours: PROTOCOL_VERSION,
                    theirs: version,
                });
            }
            // An unreliable message may overtake the greeting. It cannot be
            // used yet, so it counts as lost. A peer that sends many is not
            // one whose greeting is merely late.
            Message::Video(_) | Message::Sound(_) if early_messages < limits.early_messages => {
                early_messages += 1;
            }
            Message::Video(_) | Message::Sound(_) => {
                return Err(SessionError::TooMuchBeforeHandshake(limits.early_messages));
            }
            // Sent in order with the greeting, so it cannot have overtaken
            // it: the peer left its greeting out.
            message @ (Message::KeyframeRequest
            | Message::Missing { .. }
            | Message::Ping { .. }
            | Message::Pong { .. }
            | Message::DecodeRate { .. }
            | Message::DisplayRate { .. }
            | Message::Control { .. }
            | Message::Input(_)
            | Message::Rumble(..)
            | Message::HostPointer(_)
            | Message::Pairing(_)
            | Message::Refused(_)) => {
                return Err(SessionError::UnexpectedMessage(message.kind()));
            }
        }
    }
}

/// The codec of the stream between a host that sends `host`, most wanted
/// first, and a client that shows `client`: the first that both have. Each
/// side works it out for itself.
pub(crate) fn agree(host: &[Codec], client: &[Codec]) -> Result<Codec, SessionError> {
    let shown = |codec: &&Codec| client.contains(codec);
    host.iter()
        .find(shown)
        .copied()
        .ok_or_else(|| SessionError::NoCommonCodec {
            host: host.to_vec(),
            client: client.to_vec(),
        })
}

#[cfg(test)]
mod tests {
    use cast_frame::{EncodedFrame, EncodedSound};
    use cast_proto::{SoundPacket, VideoPacket};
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

    /// The codecs of the peer in these tests.
    const THEIRS: [Codec; 2] = [Codec::H264, Codec::Raw];

    fn greeting() -> Received {
        let hello = Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: THEIRS.to_vec(),
            window: None,
        };
        Received::Message(hello.encode(), Instant::now())
    }

    fn video() -> Received {
        let frame = EncodedFrame {
            codec: Codec::Raw,
            keyframe: true,
            pts: Duration::ZERO,
            data: Vec::new().into(),
        };
        let packet = VideoPacket {
            sequence: 0,
            independent_from: 0,
            sent: Duration::ZERO,
            frame,
        };
        Received::Message(Message::Video(packet).encode(), Instant::now())
    }

    fn sound() -> Received {
        let sound = EncodedSound {
            number: 0,
            pts: Duration::ZERO,
            data: Vec::new().into(),
        };
        let packet = SoundPacket {
            sound,
            before: None,
        };
        Received::Message(Message::Sound(packet).encode(), Instant::now())
    }

    fn outcome(
        script: impl IntoIterator<Item = Received>,
        limits: Limits,
    ) -> Result<Outcome, SessionError> {
        let mut connection = ScriptedPeer::saying(script).connection();
        perform(
            &mut connection,
            Greeting::with(&[Codec::Raw]),
            limits,
            &StopSignal::new(),
        )
    }

    #[test]
    fn a_peer_that_greets_is_accepted_and_its_codecs_are_known() {
        assert_eq!(
            outcome([greeting()], PATIENT).unwrap(),
            Outcome::Greeted(Greeting::with(&THEIRS))
        );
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
        let script = [video(), sound(), greeting()];

        assert_eq!(
            outcome(script, PATIENT).unwrap(),
            Outcome::Greeted(Greeting::with(&THEIRS))
        );
    }

    #[test]
    fn a_peer_that_sends_too_much_before_greeting_is_refused() {
        for one_more in [video(), sound()] {
            let script = [sound(), video(), one_more, greeting()];

            let error = outcome(script, PATIENT).unwrap_err();

            assert!(
                matches!(error, SessionError::TooMuchBeforeHandshake(2)),
                "the greeting failed with {error:?}"
            );
        }
    }

    #[test]
    fn a_peer_that_says_anything_else_in_place_of_its_greeting_is_refused() {
        let time = Duration::ZERO;
        let pong = Message::Pong {
            asked: time,
            heard: time,
            answered: time,
        };
        for said in [
            Message::KeyframeRequest,
            Message::Missing { since: 3 },
            Message::Ping { asked: time },
            pong,
            Message::DecodeRate { most: None },
            Message::DisplayRate { refreshes: None },
        ] {
            let early = Received::Message(said.encode(), Instant::now());

            let error = outcome([early, greeting()], PATIENT).unwrap_err();

            assert!(
                matches!(error, SessionError::UnexpectedMessage(kind) if kind == said.kind()),
                "the greeting failed with {error:?}"
            );
        }
    }

    #[test]
    fn a_stop_request_ends_the_wait_for_the_greeting() {
        let mut connection = ScriptedPeer::silent().connection();
        let stop = StopSignal::new();
        stop.request();

        let outcome = perform(
            &mut connection,
            Greeting::with(&[Codec::Raw]),
            PATIENT,
            &stop,
        )
        .unwrap();

        assert_eq!(outcome, Outcome::Stopped);
    }
}
