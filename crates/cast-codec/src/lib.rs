//! Video encoding and decoding.
//!
//! Codecs are set up for the shortest delay. An encoder makes one frame of
//! every frame it is given, and none depends on a later one. A decoder
//! makes a picture of every frame as soon as it has it, where the library
//! behind it can.

pub mod backend;

use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Frame, FrameError};

/// Bytes after the end of a bitstream that a decoder may read, as FFmpeg's
/// readers do, a few at a time. A frame whose memory has this much room
/// after its bitstream is decoded where it lies; any other is first copied
/// to memory that has.
pub const BITSTREAM_PADDING: usize = 64;

/// What a stream is encoded for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// Bits per second the stream may take.
    pub bitrate: NonZeroU32,
    /// Frames per second the encoder is given. It spends by the frame: a
    /// frame may take what a second takes divided by this many.
    pub frame_rate: NonZeroU32,
}

/// Compresses raw frames.
pub trait Encoder: Send {
    /// The format of the frames this encoder produces.
    fn codec(&self) -> Codec;

    /// Makes the next frame a keyframe: one that can be decoded without any
    /// frame before it.
    fn request_keyframe(&mut self);

    /// Encodes `frame` and returns its bitstream.
    ///
    /// # Errors
    ///
    /// Returns a [`CodecError`] when the frame cannot be encoded. The encoder
    /// may be given it again, or another one, and starts anew for it: what
    /// failed need not fail twice.
    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError>;

    /// Whether the picture of the last frame would come out finer if it
    /// were encoded again. A frame that had to keep to the bitrate may be
    /// coarser than the finest this encoder makes, and the next frame of
    /// the same picture then spends what it needs on the difference.
    ///
    /// False before the first frame, and when the last frame was as fine
    /// as this encoder makes any.
    fn can_refine(&self) -> bool;

    /// What this encoder keeps to: what it was made for, or what it was
    /// [retargeted](Self::retarget) to since. None for one that keeps to
    /// no bitrate, which makes of every frame what that frame takes.
    fn target(&self) -> Option<Target>;

    /// Keeps to `target` from the next frame on, in the stream that runs.
    ///
    /// Where the encoder can, the stream goes on as it was, without a
    /// keyframe; one that cannot change its rate otherwise makes the next
    /// frame a keyframe. An encoder that keeps to no bitrate takes no
    /// notice.
    fn retarget(&mut self, target: Target);

    /// Leaves the frame shown at `lost`, and every frame made after it, out
    /// of what later frames refer to: the next frame refers only to frames
    /// made before `lost`, so that a decoder that has those, and none of
    /// the others, decodes it whole. It may be a keyframe, where nothing
    /// is left to refer to.
    ///
    /// Returns whether it did. An encoder that cannot, or does not know a
    /// frame shown at `lost` among those it may still refer to, leaves its
    /// stream as it was: a keyframe is then the way back.
    fn forget(&mut self, lost: Duration) -> bool {
        let _ = lost;
        false
    }

    /// Whether the encoder takes frames whose picture is on the graphics
    /// card: those of the device its hardware hands out
    /// ([`Hardware::gpu_device`](backend::Hardware::gpu_device)). Every
    /// encoder takes frames in memory.
    fn takes_gpu_pictures(&self) -> bool {
        false
    }
}

/// Decompresses encoded frames.
pub trait Decoder: Send {
    /// The format of the frames this decoder takes.
    fn codec(&self) -> Codec;

    /// Lets go of the stream so far: the next frame is the first of another
    /// one, and no picture of the one before comes any more. A decoder that
    /// keeps nothing between two frames has nothing to do.
    fn begin_anew(&mut self) {}

    /// Decodes `frame` and returns the picture that is ready.
    ///
    /// That is the picture of this frame, with the time it is shown at.
    /// Some decoders are a frame late: they have nothing for the first
    /// frame they are given, and from then on the picture of the frame
    /// before, with its own time.
    ///
    /// The decoder takes the frame, so that it can keep or hand on its
    /// memory instead of copying the bitstream out of it.
    ///
    /// # Errors
    ///
    /// Returns a [`CodecError`] when the bitstream cannot be decoded.
    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError>;
}

/// Reasons why encoding or decoding can fail.
#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    /// The bitstream does not follow the codec's format.
    #[error("malformed bitstream: {0}")]
    MalformedBitstream(&'static str),
    /// The frame is of a codec this decoder does not take.
    #[error("a decoder of {expected:?} was given a frame of {given:?}")]
    AnotherCodec {
        /// The codec the decoder takes.
        expected: Codec,
        /// The codec of the frame.
        given: Codec,
    },
    /// The decoded pixels do not form a valid frame.
    #[error("the decoded frame is invalid")]
    Frame(#[from] FrameError),
    /// The frame is of a kind this encoder does not take.
    #[error("the frame cannot be encoded: {0}")]
    UnsupportedFrame(&'static str),
    /// The codec backend reported a failure.
    #[error("the codec backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}
