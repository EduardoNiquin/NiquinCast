//! The exchange of greetings that opens every connection.

use std::time::{Duration, Instant};

use cast_frame::Codec;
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Both sides know each other: the stream can start. With it, the
    /// codecs the peer has.
    Greeted(Vec<Codec>),
    /// A stop was requested before the peer greeted.
    Stopped,
}

/// Introduces this side and its `codecs` to the peer and waits for the peer
/// to do the same, within `limits`.
///
/// Both sides greet without waiting for the other, so neither blocks.
pub(crate) fn perform(
    connection: &mut Connection,
    codecs: &[Codec],
    limits: Limits,
    stop: &StopSignal,
) -> Result<Outcome, SessionError> {
    messaging::send(
        connection.sender.as_mut(),
        &Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: codecs.to_vec(),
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
                codecs,
            } => return Ok(Outcome::Greeted(codecs)),
            Message::Hello { version, .. } => {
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

/// The codec of a stream between a host that sends `host`, most wanted
/// first, and a client that shows `client`: the one the host wants most
/// among those the client shows. Returned as its place in `host`.
///
/// Both sides work it out from the two greetings, so neither has to tell
/// the other.
pub(crate) fn agreed(host: &[Codec], client: &[Codec]) -> Result<usize, SessionError> {
    let shared = host.iter().position(|codec| client.contains(codec));
    shared.ok_or_else(|| SessionError::NoCommonCodec {
        host: host.to_vec(),
        client: client.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use cast_frame::EncodedFrame;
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

    /// The codecs of the peer in these tests.
    const THEIRS: [Codec; 2] = [Codec::H264, Codec::Raw];

    fn greeting() -> Received {
        let hello = Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: THEIRS.to_vec(),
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
        perform(&mut connection, &[Codec::Raw], limits, &StopSignal::new())
    }

    #[test]
    fn a_peer_that_greets_is_accepted_and_its_codecs_are_known() {
        assert_eq!(
            outcome([greeting()], PATIENT).unwrap(),
            Outcome::Greeted(THEIRS.to_vec())
        );
    }

    #[test]
    fn a_stream_uses_the_codec_its_host_wants_most_among_those_its_client_shows() {
        use Codec::{H264, Hevc, Raw};

        let codec = |host: &[Codec], client: &[Codec]| {
            let place = agreed(host, client).ok()?;
            host.get(place).copied()
        };

        assert_eq!(codec(&[Hevc, H264, Raw], &[Raw, H264]), Some(H264));
        assert_eq!(codec(&[Hevc, H264, Raw], &[Raw, H264, Hevc]), Some(Hevc));
        assert_eq!(codec(&[Raw], &[Hevc, Raw]), Some(Raw));
        assert_eq!(codec(&[Hevc, H264], &[Raw]), None);
        assert_eq!(codec(&[], &[Raw]), None);
        assert_eq!(codec(&[Raw], &[]), None);
    }

    #[test]
    fn sides_without_a_codec_in_common_are_told_what_each_has() {
        let error = agreed(&[Codec::Hevc], &[Codec::Raw]).unwrap_err();

        assert!(
            matches!(
                &error,
                SessionError::NoCommonCodec { host, client }
                    if host == &[Codec::Hevc] && client == &[Codec::Raw]
            ),
            "the codecs were refused with {error:?}"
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
        let script = [video(), video(), greeting()];

        assert_eq!(
            outcome(script, PATIENT).unwrap(),
            Outcome::Greeted(THEIRS.to_vec())
        );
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

        let outcome = perform(&mut connection, &[Codec::Raw], PATIENT, &stop).unwrap();

        assert_eq!(outcome, Outcome::Stopped);
    }
}
