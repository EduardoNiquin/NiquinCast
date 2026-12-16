//! Encoding on an NVIDIA card: NVENC.
//!
//! The card takes the pixels of a screen as they are and turns them into
//! the colours of a video stream itself. It is asked for the shortest
//! delay: one frame out for every frame in, each depending only on frames
//! before it.

use std::ffi::CStr;
use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{Codec, CpuBuffer, EncodedFrame, Frame, FrameBuffer, PixelFormat, Size};

use super::ffi;
use crate::backend::Target;
use crate::{CodecError, Encoder};

/// How NVENC is asked to work.
const OPTIONS: [(&CStr, &CStr); 8] = [
    // The fastest of its presets, tuned for the shortest delay.
    (c"preset", c"p1"),
    (c"tune", c"ull"),
    // A rate that is capped, not constant: at a constant rate the card
    // fills a picture that does not change with padding up to the target.
    (c"rc", c"vbr"),
    // No finer than the eye can tell. Without a floor the card goes on
    // refining a picture that does not change, at megabits per second
    // for as long as it stays.
    (c"qmin", c"16"),
    // One frame out for every frame in.
    (c"zerolatency", c"1"),
    (c"delay", c"0"),
    (c"rc-lookahead", c"0"),
    // A keyframe that is asked for starts the stream anew, with all a
    // decoder needs to pick it up there.
    (c"forced-idr", c"1"),
];

/// The picture that tells whether the card encodes a codec at all.
const TRIAL: Shape = Shape {
    size: Size::new(1280, 720),
    layout: ffi::Layout::Bgrx,
};

/// The stream a trial is opened for.
const TRIAL_TARGET: Target = Target {
    bitrate: NonZeroU32::new(10_000_000).unwrap(),
    frame_rate: NonZeroU32::new(60).unwrap(),
};

/// The codecs NVENC has an encoder for, most wanted first.
const CODECS: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// The codecs the card of this machine encodes, most wanted first, found
/// by opening an encoder of each.
pub(in crate::backend) fn usable() -> Vec<Codec> {
    let usable = |codec: &Codec| {
        let name = name_of(*codec)?;
        match Session::open(name, TRIAL, TRIAL_TARGET) {
            Ok(_) => Some(*codec),
            Err(failure) => {
                // A machine without such a card is nothing to report.
                tracing::debug!(?codec, %failure, "this machine has no hardware encoder for a codec");
                None
            }
        }
    };
    CODECS.iter().filter_map(usable).collect()
}

/// FFmpeg's name for the NVENC encoder of `codec`, if there is one.
const fn name_of(codec: Codec) -> Option<&'static CStr> {
    match codec {
        Codec::Hevc => Some(c"hevc_nvenc"),
        Codec::H264 => Some(c"h264_nvenc"),
        Codec::Raw => None,
    }
}

/// Encodes on an NVIDIA card.
///
/// It holds nothing of the card until its first frame, and opens the
/// encoder anew when the size of the frames changes.
pub(in crate::backend) struct NvencEncoder {
    codec: Codec,
    name: &'static CStr,
    target: Target,
    /// The encoder on the card, open for frames of one shape.
    session: Option<Session>,
    keyframe_wanted: bool,
}

impl NvencEncoder {
    /// An encoder of `codec` for a stream of `target`, if NVENC has one.
    pub(in crate::backend) fn of(codec: Codec, target: Target) -> Option<Self> {
        Some(Self {
            codec,
            name: name_of(codec)?,
            target,
            session: None,
            keyframe_wanted: false,
        })
    }

    /// The session for frames of `shape`: the one that is open if it is
    /// for that shape, a new one otherwise.
    fn session_for(&mut self, shape: Shape) -> Result<&mut Session, Failure> {
        if self
            .session
            .as_ref()
            .is_some_and(|open| open.shape != shape)
        {
            // Closed before the next one opens: a card has few sessions to
            // give.
            self.session = None;
        }
        match &mut self.session {
            Some(session) => Ok(session),
            vacant => Ok(vacant.insert(Session::open(self.name, shape, self.target)?)),
        }
    }
}

impl Encoder for NvencEncoder {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn request_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        let FrameBuffer::Cpu(pixels) = frame.buffer() else {
            return Err(CodecError::UnsupportedFrame(
                "the hardware encoder takes packed pixels and no others",
            ));
        };
        let codec = self.codec;
        let keyframe = std::mem::take(&mut self.keyframe_wanted);
        let shape = Shape {
            size: frame.size(),
            layout: layout_of(pixels.format()),
        };
        let session = self.session_for(shape)?;

        let encoded = session.encode(pixels, frame.pts(), keyframe);
        if encoded.is_err() {
            // An encoder that failed is in no state to go on from.
            self.session = None;
        }
        let (data, keyframe) = encoded?;
        Ok(EncodedFrame {
            codec,
            keyframe,
            pts: frame.pts(),
            data,
        })
    }
}

/// What a session is open for: frames of one size and layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    size: Size,
    layout: ffi::Layout,
}

/// How FFmpeg calls the layout of packed pixels.
const fn layout_of(format: PixelFormat) -> ffi::Layout {
    match format {
        PixelFormat::Bgrx8 => ffi::Layout::Bgrx,
        PixelFormat::Bgra8 => ffi::Layout::Bgra,
    }
}

/// An encoder open on the card, with the memory it works in.
struct Session {
    shape: Shape,
    encoder: ffi::Encoder,
    /// Where each frame is laid out for the encoder.
    picture: ffi::Picture,
    /// Where the encoder leaves each encoded frame.
    packet: ffi::Packet,
}

impl Session {
    fn open(name: &CStr, shape: Shape, target: Target) -> Result<Self, Failure> {
        let Size { width, height } = shape.size;
        let config = ffi::Config {
            name,
            width,
            height,
            layout: shape.layout,
            frame_rate: target.frame_rate.get(),
            bitrate: target.bitrate.get(),
            buffer: buffer_of(target),
            options: &OPTIONS,
        };
        let open = || {
            Ok(Self {
                shape,
                encoder: ffi::Encoder::open(&config)?,
                picture: ffi::Picture::new(shape.layout, width, height)?,
                packet: ffi::Packet::new()?,
            })
        };
        open().map_err(|cause| Failure::Open {
            size: shape.size,
            cause,
        })
    }

    /// Encodes `pixels`, shown `pts` into the stream, as a keyframe if
    /// `keyframe` says so. Returns the bytes of the encoded frame and
    /// whether it is a keyframe.
    fn encode(
        &mut self,
        pixels: &CpuBuffer,
        pts: Duration,
        keyframe: bool,
    ) -> Result<(Vec<u8>, bool), Failure> {
        self.picture
            .fill(pixels.rows(), micros(pts), keyframe)
            .map_err(Failure::Encode)?;

        let made = self
            .encoder
            .encode(&self.picture, &mut self.packet)
            .map_err(Failure::Encode)?;
        if !made || self.packet.data().is_empty() {
            return Err(Failure::HeldBack);
        }
        Ok((self.packet.data().to_vec(), self.packet.is_keyframe()))
    }
}

/// Bits the encoder may spend ahead of its rate: what one frame takes at
/// that rate. No frame, then, takes longer to send than the next one takes
/// to come.
fn buffer_of(target: Target) -> u32 {
    target.bitrate.get() / target.frame_rate
}

/// A timestamp as FFmpeg counts it. One too far off to count cannot occur
/// in practice (292,000 years); it saturates rather than fail.
fn micros(pts: Duration) -> i64 {
    i64::try_from(pts.as_micros()).unwrap_or(i64::MAX)
}

/// Why the card did not encode.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("no hardware encoder could be opened for frames of {}x{}", size.width, size.height)]
    Open {
        size: Size,
        #[source]
        cause: ffi::Error,
    },
    #[error("the hardware encoder failed")]
    Encode(#[source] ffi::Error),
    #[error("the hardware encoder kept a frame back instead of encoding it at once")]
    HeldBack,
}

impl From<Failure> for CodecError {
    fn from(failure: Failure) -> Self {
        Self::Backend(Box::new(failure))
    }
}

#[cfg(test)]
mod tests;
