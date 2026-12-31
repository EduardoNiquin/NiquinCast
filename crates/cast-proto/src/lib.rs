//! Wire messages and protocol versioning.
//!
//! A [`Message`] is the unit host and client exchange. This crate defines the
//! messages and their binary encoding; moving the bytes is the transport's job.
//! The encoding is specified in `docs/protocol.md`.
//!
//! Times travel in microseconds. Those of a host are readings of its stream
//! clock, which counts from a moment the host fixes for the stream.

mod host_pointer;
mod pairing;
mod refusal;
mod window;
mod wire;

use std::num::NonZeroU16;
use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, EncodedSound, Input, PadSlot, Rumble, Switch};

pub use self::host_pointer::HostPointer;
pub use self::pairing::Pairing;
pub use self::refusal::Refusal;
pub use self::window::Window;

/// Version of the protocol this build speaks.
///
/// Peers must agree on it exactly; it changes whenever the encoding, the
/// connection flow or what a codec's payload may hold does.
pub const PROTOCOL_VERSION: u16 = 20;

/// Everything host and client can say to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// First message each side sends: announces its protocol version and
    /// the codecs it has.
    Hello {
        /// The sender's [`PROTOCOL_VERSION`].
        version: u16,
        /// The codecs a host can send, most wanted first, or the ones a
        /// client can show. A client that comes to pair with its host, and
        /// not to be streamed to, has none.
        ///
        /// Empty when `version` is not this build's: what follows the
        /// version belongs to that version, and is not read.
        codecs: Vec<Codec>,
        /// Which of the windows of its machine a client is. Hosts have none.
        /// One that does not say is a window that has just been opened, and
        /// that will not come back.
        window: Option<Window>,
    },
    /// One encoded video frame.
    Video(VideoPacket),
    /// One piece of encoded sound, and the one before it once more.
    Sound(SoundPacket),
    /// Sent by a client that cannot go on from the frames it has: asks its
    /// host for a keyframe.
    KeyframeRequest,
    /// Sent by a client that has decoded no frame numbered `since` or
    /// higher, and every frame before it: it asks its host for a frame
    /// [independent](VideoPacket::independent_from) of `since` on, or a
    /// keyframe.
    Missing {
        /// The first frame the client lacks.
        since: u64,
    },
    /// Sent by a client to learn how far its host is and what its host's
    /// clock reads: the host answers with a [`Pong`](Self::Pong).
    Ping {
        /// What the client's own clock read when it asked. It means nothing
        /// to the host, which sends it back.
        asked: Duration,
    },
    /// Sent by a client whose decoder decodes fewer frames a second than
    /// its host sends: how many it is to be sent at the most.
    DecodeRate {
        /// The most frames a second the client is to be sent, or none for
        /// as many as its host has: its decoder keeps up again.
        most: Option<NonZeroU16>,
    },
    /// Sent by a client that shows its frames on a display: how often that
    /// refreshes. It is said again when that changes.
    DisplayRate {
        /// Refreshes a second, to the nearest whole number, or none where the
        /// client does not know any more.
        refreshes: Option<NonZeroU16>,
    },
    /// The answer of a host to a [`Ping`](Self::Ping).
    Pong {
        /// The `asked` of the ping it answers.
        asked: Duration,
        /// What the stream clock of the host read when the ping arrived.
        heard: Duration,
        /// What it read when the host handed this answer to the transport.
        /// The time between the two is the host's, and no part of the way.
        answered: Duration,
    },
    /// Sent by a host to a client that may control it, and again when that
    /// ends.
    Control {
        /// Whether the client may control the host from now on. Before a
        /// host has said so, it may not.
        allowed: bool,
    },
    /// Sent by a client that may control its host: what its user did.
    Input(Input),
    /// Sent by a host to a client that controls it: how strongly a game has
    /// one of the client's gamepads rumble from now on. A host says it again
    /// every second for as long as it does.
    Rumble(PadSlot, Rumble),
    /// Sent by a host that streams nothing, or nothing more, to a client it
    /// has greeted: why not. It is the last message of the host.
    Refused(Refusal),
    /// Sent by a host whose pointer is no part of its picture: what became
    /// of it.
    HostPointer(HostPointer),
    /// Sent by a client that comes to pair with its host, and by that host:
    /// a step of the exchange that shows that both have the same code.
    Pairing(Pairing),
}

impl Message {
    /// Short name of the message type, for logs and errors.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Hello { .. } => "hello",
            Self::Video(_) => "video",
            Self::Sound(_) => "sound",
            Self::KeyframeRequest => "keyframe request",
            Self::Missing { .. } => "missing frames",
            Self::Ping { .. } => "ping",
            Self::DecodeRate { .. } => "decode rate",
            Self::DisplayRate { .. } => "display rate",
            Self::Pong { .. } => "pong",
            Self::Control { .. } => "control",
            Self::Input(Input::Pointer(_)) => "pointer",
            Self::Input(Input::Motion(_)) => "motion",
            Self::Input(Input::Wheel(_)) => "wheel",
            Self::Input(Input::Down(Switch::Button(_)) | Input::Up(Switch::Button(_))) => "button",
            Self::Input(Input::Down(Switch::Key(_)) | Input::Up(Switch::Key(_))) => "key",
            Self::Input(Input::Pad(..)) => "gamepad",
            Self::Input(Input::LetGo) => "let go",
            Self::Input(Input::NextDisplay) => "next display",
            Self::Rumble(..) => "rumble",
            Self::Refused(_) => "refusal",
            Self::Pairing(Pairing::Share(_)) => "pairing share",
            Self::Pairing(Pairing::Proof(_)) => "pairing proof",
            Self::Pairing(Pairing::FoundThrough(_)) => "server of the host",
            Self::HostPointer(HostPointer::Unseen) => "pointer unseen",
            Self::HostPointer(HostPointer::Looks { .. }) => "pointer look",
            Self::HostPointer(HostPointer::LooksNew { .. }) => "pointer shape",
            Self::HostPointer(HostPointer::At(_)) => "pointer place",
            Self::HostPointer(HostPointer::Following) => "pointer following",
            Self::HostPointer(HostPointer::Held) => "pointer held",
        }
    }

    /// Serializes the message into its wire form.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        wire::encode(self)
    }

    /// Parses a message from its wire form, which it takes.
    ///
    /// The header of a video message is read off the front of its bytes,
    /// and the frame keeps the rest where it lies: a payload is not copied
    /// out of its message.
    ///
    /// # Errors
    ///
    /// Returns a [`ProtoError`] when `bytes` is not a valid message.
    pub fn decode(bytes: Vec<u8>) -> Result<Self, ProtoError> {
        wire::decode(bytes)
    }
}

/// An encoded video frame and its position in the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacket {
    /// Counts frames from zero. The receiver uses it to notice lost frames and
    /// to discard the ones that arrive after a newer frame.
    pub sequence: u64,
    /// The frame depends on no frame numbered this or higher: a client
    /// that has every frame before this number, and none of those from it
    /// on, decodes it whole. Its own number for a frame that may depend on
    /// every frame before it, and zero for a keyframe.
    pub independent_from: u64,
    /// What the stream clock of the host read when it handed the frame to
    /// the transport.
    pub sent: Duration,
    /// The frame itself. Its timestamp is what the stream clock of the host
    /// read when the frame was captured.
    pub frame: EncodedFrame,
}

/// A piece of encoded sound, and the one before it once more, for a client
/// that did not get that one: a packet that is lost then costs no sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundPacket {
    /// The piece itself. Its timestamp is what the stream clock of the host
    /// read when it was captured, as that of a frame is.
    pub sound: EncodedSound,
    /// The piece numbered one less, unless there is none, or it is of no use
    /// any more. Its number does not travel.
    pub before: Option<EncodedSound>,
}

/// Reasons why bytes are not a valid [`Message`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtoError {
    /// The message ends before all of its fields do.
    #[error("the message is truncated")]
    Truncated,
    /// A fixed-size message is followed by extra bytes.
    #[error("the message has trailing bytes")]
    TrailingBytes,
    /// The message type is not part of this protocol version.
    #[error("unknown message type {0:#04x}")]
    UnknownMessage(u8),
    /// The greeting does not start with the protocol's magic bytes, so the
    /// peer is not speaking this protocol at all.
    #[error("the peer is not speaking the NiquinCast protocol")]
    BadMagic,
    /// The codec identifier is not part of this protocol version.
    #[error("unknown codec identifier {0:#04x}")]
    UnknownCodec(u8),
    /// A frame says it is independent of frames from one later than
    /// itself, which says nothing.
    #[error("a frame is said to be independent of frames from a later one")]
    IndependentOfLaterFrames,
    /// A yes or no is neither.
    #[error("{0:#04x} is neither yes nor no")]
    NeitherYesNorNo(u8),
    /// The button is not part of this protocol version.
    #[error("unknown button {0:#04x}")]
    UnknownButton(u8),
    /// A client has fewer gamepads than that.
    #[error("there is no gamepad number {0}")]
    UnknownPad(u8),
    /// One of the buttons said to be down is on no gamepad.
    #[error("unknown buttons of a gamepad among {0:#06x}")]
    UnknownPadButtons(u16),
    /// The reason of a refusal is not part of this protocol version.
    #[error("unknown reason for a refusal {0:#04x}")]
    UnknownRefusal(u8),
    /// What is said to be a server is no text, or longer than any.
    #[error("the address of the server is none")]
    NoServer,
    /// The number of a shape is beyond [`HostPointer::SHAPES`].
    #[error("no shape of a pointer has the number {0}")]
    NoSuchShape(u8),
    /// The size, the hotspot and the pixels of a shape do not belong
    /// together, or it is larger than a shape can be.
    #[error("the shape of a pointer is not one")]
    Misshapen,
}
