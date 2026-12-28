//! Assembles the host and client pipelines from layer implementations.
//!
//! This is the only crate that knows about every layer. The pipelines receive
//! their capturer, codec, connection and renderer already built, so they work
//! the same with hardware backends and with the synthetic ones.
//!
//! A pipeline blocks the thread that runs it. It ends when its stream does,
//! or when the [`StopSignal`] it runs with is raised from another thread.
//! How its stages are spread over threads is its own matter, with one
//! exception a caller has to know: a client presents on the thread that
//! runs it.

mod client;
mod clock;
mod handshake;
mod host;
mod latest;
mod measure;
mod messaging;
mod rumbles;
mod stop;
#[cfg(test)]
mod testing;

use std::time::Duration;

use cast_capture::CaptureError;
use cast_codec::CodecError;
use cast_frame::Codec;
use cast_proto::ProtoError;
use cast_render::RenderError;
use cast_transport::TransportError;

pub use self::client::{ClientPipeline, ClientSummary};
pub use self::host::{HostPipeline, HostSummary};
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
    #[error("the peer speaks protocol version {theirs} but this build speaks {ours}")]
    IncompatibleVersion {
        /// The version this build speaks.
        ours: u16,
        /// The version the peer announced.
        theirs: u16,
    },
    /// Host and client have no codec in common.
    #[error("the host sends {host:?} and the client shows {client:?}: they share no codec")]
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
                | Self::ClosedBeforeHandshake
                | Self::HandshakeTimedOut(_)
                | Self::TooMuchBeforeHandshake(_)
                | Self::IncompatibleVersion { .. }
                | Self::NoCommonCodec { .. }
                | Self::AnotherCodec { .. }
                | Self::UnexpectedMessage(_)
        )
    }
}
