//! Assembles the host and client pipelines from layer implementations.
//!
//! This is the only crate that knows about every layer. The pipelines receive
//! their capturer, codec, connection and renderer already built, so they work
//! the same with hardware backends and with the synthetic ones.
//!
//! [`serve`] makes a host of them: it streams to the clients it knows, one
//! at a time, and has a factory open the stages of each stream. A client gets
//! to be known with [`pair`]. Two that share no address find each other with
//! [`be_found`] and [`find`], and a client that does not know whether they
//! share one has [`reach_either_way`].
//!
//! A pipeline blocks the thread that runs it. It ends when its stream does,
//! or when the [`StopSignal`] it runs with is raised from another thread.
//! How its stages are spread over threads is its own matter, with one
//! exception a caller has to know: a client presents on the thread that
//! runs it.

mod client;
mod clock;
mod either_way;
mod farewell;
mod finding;
mod handshake;
mod host;
mod latest;
mod measure;
mod messaging;
mod pairing;
mod rumbles;
mod server;
mod stop;
#[cfg(test)]
mod testing;
mod trouble;

use std::time::Duration;

use cast_capture::CaptureError;
use cast_codec::CodecError;
use cast_frame::Codec;
use cast_identity::InvalidShare;
use cast_proto::{ProtoError, Refusal};
use cast_render::RenderError;
use cast_transport::TransportError;

pub use self::client::{ClientPipeline, ClientSound, ClientSummary, explain};
pub use self::either_way::{NeitherWay, NoConnection, reach_either_way};
pub use self::finding::{SearchError, be_found, find};
pub use self::host::{HostPipeline, HostSound, HostStages, HostSummary};
pub use self::pairing::{PairError, pair, pair_through, pair_with};
pub use self::server::{OpenError, Place, StageFactory, serve};
pub use self::stop::StopSignal;

/// Reasons why a pipeline stops with a failure.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// Capturing a frame failed.
    #[error("capture failed")]
    Capture(#[from] CaptureError),
    /// Encoding or decoding a frame failed.
    #[error("the codec failed")]
    Codec(#[from] CodecError),
    /// The connection failed.
    #[error("the transport failed")]
    Transport(#[from] TransportError),
    /// The connection to the host was lost, and it was not reached again. Why
    /// the last attempt failed is what there is to say.
    #[error("the connection was lost, and the host was not reached again")]
    NotReachedAgain(#[source] NoConnection),
    /// The peer sent bytes that are not a valid message.
    #[error("the peer sent an invalid message")]
    Protocol(#[from] ProtoError),
    /// Presenting a frame failed.
    #[error("rendering failed")]
    Render(#[from] RenderError),
    /// The connection ended before the peer introduced itself.
    #[error("the peer closed the connection before the handshake")]
    ClosedBeforeHandshake,
    /// The peer did not introduce itself in the time the protocol allows.
    #[error("the peer did not greet within {0:?}")]
    HandshakeTimedOut(Duration),
    /// The peer sent more messages ahead of its greeting than the protocol
    /// allows to be discarded.
    #[error("the peer sent more than {0} messages before greeting")]
    TooMuchBeforeHandshake(u32),
    /// The peer speaks a different protocol version.
    #[error(
        "the other machine speaks version {theirs} of the protocol and this one version {ours}: \
         update the program on {} machine",
        if theirs < ours { "the other" } else { "this" }
    )]
    IncompatibleVersion {
        /// The version this build speaks.
        ours: u16,
        /// The version the peer announced.
        theirs: u16,
    },
    /// Host and client have no codec in common.
    #[error(
        "the host sends {host:?} and the client shows {client:?}, so there is no codec to stream \
         in: install one of the host's on the client's system"
    )]
    NoCommonCodec {
        /// The codecs the host can send, most wanted first.
        host: Vec<Codec>,
        /// The codecs the client can show.
        client: Vec<Codec>,
    },
    /// The host sent a frame of a codec other than the one the greetings
    /// settled.
    #[error("the host sent a frame of {sent:?} on a stream of {agreed:?}")]
    AnotherCodec {
        /// The codec of the stream.
        agreed: Codec,
        /// The codec of the frame.
        sent: Codec,
    },
    /// The host streams nothing to this client, or nothing more.
    #[error("the host refused this client: {}", in_words(*.0))]
    Refused(Refusal),
    /// The peer has left in the middle of a pairing.
    #[error("the other side ended the connection before the two were paired")]
    ClosedWhilePairing,
    /// The peer did not take the next step of a pairing in time.
    #[error("the other side did not go on with the pairing within {0:?}")]
    PairingTimedOut(Duration),
    /// The peer sent something in a pairing that is no part of it.
    #[error("the pairing failed")]
    Pairing(#[source] InvalidShare),
    /// The peer took this client's proof that it has the code, and has none.
    #[error(
        "the other side does not have the code, so it is not the host: somebody may be between \
         the two machines"
    )]
    Unproven,
    /// The peer sent a valid message at a point where it is not allowed.
    #[error("the peer sent an unexpected `{0}` message")]
    UnexpectedMessage(&'static str),
    /// A thread the pipeline runs on could not be started.
    #[error("a thread of the pipeline could not be started")]
    Thread(#[source] std::io::Error),
}

impl SessionError {
    /// Whether the peer brought this about by not following the protocol:
    /// by its silence, by what it said or by when it said it.
    ///
    /// Anybody who reaches a host can do so, as often as they like, so a
    /// host that reports it loudly lets strangers fill its log.
    #[must_use]
    pub fn is_the_peers_doing(&self) -> bool {
        matches!(
            self,
            Self::Protocol(_)
                | Self::Transport(TransportError::BrokenRules(_))
                | Self::ClosedBeforeHandshake
                | Self::HandshakeTimedOut(_)
                | Self::TooMuchBeforeHandshake(_)
                | Self::IncompatibleVersion { .. }
                | Self::NoCommonCodec { .. }
                | Self::AnotherCodec { .. }
                | Self::ClosedWhilePairing
                | Self::PairingTimedOut(_)
                | Self::Pairing(_)
                | Self::Unproven
                | Self::UnexpectedMessage(_)
        )
    }
}

/// What `refusal` means to the user of the client, and what they can do.
const fn in_words(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Busy => {
            "it is streaming to another client, and serves one at a time; try again once that one \
             has left"
        }
        Refusal::NoScreen => {
            "it has no screen to show; look at the host, whose desktop may be asking to share its \
             screen or whose user may have said no, and at its log"
        }
        Refusal::ScreenLost => {
            "it lost the graphics card that its screen was on, as when the driver starts anew; \
             try again in a moment"
        }
        Refusal::Replaced => {
            "this machine connected to it again, and the newer connection took over; close the \
             other client to go on with this one"
        }
        Refusal::Unpaired => {
            "it does not know this machine; start the host with `--pair`, and then this client \
             with `--pair` and the code that the host shows"
        }
        Refusal::NotInviting => {
            "it has no code to pair with; start it with `--pair`, and give this client the code \
             it shows: each is good for one client and a few minutes"
        }
        Refusal::WrongCode => {
            "it shows another code; look at the host, and try again with the one it shows now. \
             If the code was right, somebody is between the two machines"
        }
        Refusal::RightsChanged => {
            "what this machine may do there was changed; connect again to go on"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_meets_another_version_is_told_which_of_the_two_programs_to_update() {
        let met = |ours, theirs| SessionError::IncompatibleVersion { ours, theirs }.to_string();

        assert!(met(12, 10).ends_with("update the program on the other machine"));
        assert!(met(12, 13).ends_with("update the program on this machine"));
    }

    #[test]
    fn a_client_that_is_refused_is_told_what_its_user_can_do() {
        for (refusal, advice) in [
            (Refusal::Busy, "try again once that one has left"),
            (Refusal::NoScreen, "look at the host"),
            (Refusal::Replaced, "close the other client"),
            (Refusal::Unpaired, "start the host with `--pair`"),
            (Refusal::NotInviting, "start it with `--pair`"),
            (Refusal::WrongCode, "try again with the one it shows now"),
            (Refusal::RightsChanged, "connect again"),
        ] {
            let told = SessionError::Refused(refusal).to_string();

            assert!(told.contains(advice), "the user is told: {told}");
        }
    }
}
