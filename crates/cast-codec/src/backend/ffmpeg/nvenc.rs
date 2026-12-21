//! Encoding on an NVIDIA card: NVENC.
//!
//! The card takes the pixels of a screen as they are and turns them into
//! the colours of a video stream itself. It is asked for the shortest
//! delay: one frame out for every frame in, each depending only on frames
//! before it.
//!
//! The rate of a stream that runs is changed through FFmpeg, which hands it
//! to the card and makes the next frame a keyframe: its NVENC encoder does
//! so at every change of the rate, in version 9.0 (ADR 0027).
//!
//! A picture that is already on the card, in memory of the encoder's own
//! context, is read where it is: it does not come back to memory and go to
//! the card again (ADR 0031).

use std::ffi::CStr;
use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{
    Codec, CpuBuffer, EncodedFrame, Frame, FrameBuffer, GpuPicture, PixelFormat, Size,
};

use super::{CODECS, ffi, micros};
use crate::{CodecError, Encoder, Target};

/// How NVENC is asked to work.
const OPTIONS: [(&CStr, &CStr); 8] = [
    // The fastest of its presets, tuned for the shortest delay.
    (c"preset", c"p1"),
    (c"tune", c"ull"),
    // A rate that is capped, not constant: at a constant rate the card
    // fills a picture that does not change with padding up to the target.
    (c"rc", c"vbr"),
    // No finer than the eye can tell: `FLOOR`. Without a floor the card
    // goes on refining a picture that does not change, at megabits per
    // second for as long as it stays.
    (c"qmin", c"22"),
    // One frame out for every frame in.
    (c"zerolatency", c"1"),
    (c"delay", c"0"),
    (c"rc-lookahead", c"0"),
    // A keyframe that is asked for starts the stream anew, with all a
    // decoder needs to pick it up there.
    (c"forced-idr", c"1"),
];

/// The finest quantizer the encoder is let use, which `OPTIONS` gives it as
/// `qmin`. A frame made with it is as fine as this encoder makes any.
const FLOOR: u32 = 22;

/// The picture that tells whether the card encodes a codec at all.
const TRIAL: Shape = Shape {
    size: Size::new(1280, 720),
    input: Input::Memory(ffi::Layout::Bgrx),
};

/// The stream a trial is opened for.
const TRIAL_TARGET: Target = Target {
    bitrate: NonZeroU32::new(10_000_000).unwrap(),
    frame_rate: NonZeroU32::new(60).unwrap(),
};

/// The codecs the card of this machine encodes, most wanted first, found
/// by opening an encoder of each.
pub(in crate::backend) fn usable() -> Vec<Codec> {
    let usable = |codec: &Codec| {
        let name = name_of(*codec)?;
        match Session::open(name, TRIAL, TRIAL_TARGET, None) {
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
/// encoder anew when the size of the frames changes, or where they are.
pub(in crate::backend) struct NvencEncoder {
    codec: Codec,
    name: &'static CStr,
    target: Target,
    /// The card whose pictures it takes where they are, if any.
    card: Option<ffi::CardDevice>,
    /// The encoder on the card, open for frames of one shape.
    session: Option<Session>,
    keyframe_wanted: bool,
    /// Whether the last frame was coarser than the floor.
    refinable: bool,
}

impl NvencEncoder {
    /// An encoder of `codec` for a stream of `target`, if NVENC has one,
    /// that takes pictures in memory, and on `card` if one is given.
    pub(in crate::backend) fn of(
        codec: Codec,
        target: Target,
        card: Option<ffi::CardDevice>,
    ) -> Option<Self> {
        Some(Self {
            codec,
            name: name_of(codec)?,
            target,
            card,
            session: None,
            keyframe_wanted: false,
            refinable: false,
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
            vacant => Ok(vacant.insert(Session::open(
                self.name,
                shape,
                self.target,
                self.card.as_ref(),
            )?)),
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
        let pixels = match frame.buffer() {
            FrameBuffer::Cpu(pixels) => Pixels::Memory(pixels),
            FrameBuffer::Gpu(picture)
                if self.card.as_ref().is_some_and(|card| card.holds(picture)) =>
            {
                Pixels::Card(picture)
            }
            FrameBuffer::Gpu(_) | FrameBuffer::Yuv420(_) => {
                return Err(CodecError::UnsupportedFrame(
                    "the hardware encoder takes packed pixels, in memory or on its own card",
                ));
            }
        };
        let codec = self.codec;
        let keyframe = std::mem::take(&mut self.keyframe_wanted);
        let shape = Shape {
            size: frame.size(),
            input: pixels.input(),
        };
        let session = self.session_for(shape)?;

        let encoded = session.encode(&pixels, frame.pts(), keyframe);
        if encoded.is_err() {
            // An encoder that failed is in no state to go on from.
            self.session = None;
            self.refinable = false;
        }
        let Encoded {
            data,
            keyframe,
            quantizer,
        } = encoded?;
        // A frame the card says nothing of may be coarse. Taking it for one
        // costs no more than what a host sends again before it gives up.
        self.refinable = quantizer.is_none_or(|quantizer| quantizer > FLOOR);
        Ok(EncodedFrame {
            codec,
            keyframe,
            pts: frame.pts(),
            data: data.into(),
        })
    }

    fn can_refine(&self) -> bool {
        self.refinable
    }

    fn target(&self) -> Option<Target> {
        Some(self.target)
    }

    fn retarget(&mut self, target: Target) {
        self.target = target;
        if let Some(session) = &mut self.session {
            session.retarget(target);
        }
    }

    fn takes_gpu_pictures(&self) -> bool {
        self.card.is_some()
    }
}

/// The pixels of a frame, where they are.
enum Pixels<'a> {
    Memory(&'a CpuBuffer),
    Card(&'a GpuPicture),
}

impl Pixels<'_> {
    /// What a session has to be open for to take them.
    const fn input(&self) -> Input {
        match self {
            Self::Memory(pixels) => Input::Memory(layout_of(pixels.format())),
            Self::Card(_) => Input::Card,
        }
    }
}

/// What a session is open for: frames of one size, from one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    size: Size,
    input: Input,
}

/// Where the pictures of a session come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input {
    /// Memory, with pixels laid out so.
    Memory(ffi::Layout),
    /// The encoder's own card.
    Card,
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
    /// The frames a second it was opened for, which FFmpeg does not let
    /// change while it runs.
    frame_rate: NonZeroU32,
    /// The bitrate it was last given, for `frame_rate`.
    bitrate: u32,
    encoder: ffi::Encoder,
    /// Where each frame is laid out for the encoder.
    picture: Picture,
    /// Where the encoder leaves each encoded frame.
    packet: ffi::Packet,
}

/// Where a session lays out each frame for the encoder.
enum Picture {
    /// A copy in memory, which FFmpeg copies to the card.
    Memory(ffi::Picture),
    /// The frame's own picture on the card, pointed at.
    Card(ffi::CardPicture),
}

impl Session {
    fn open(
        name: &CStr,
        shape: Shape,
        target: Target,
        card: Option<&ffi::CardDevice>,
    ) -> Result<Self, Failure> {
        let Size { width, height } = shape.size;
        let failed = |cause| Failure::Open {
            size: shape.size,
            cause,
        };
        let picture = match shape.input {
            Input::Memory(layout) => {
                Picture::Memory(ffi::Picture::new(layout, width, height).map_err(failed)?)
            }
            Input::Card => {
                // Only a frame on the encoder's own card is taken that way.
                let card = card.ok_or(Failure::NoCard)?;
                Picture::Card(ffi::CardPicture::new(card, width, height).map_err(failed)?)
            }
        };
        let input = match &picture {
            Picture::Memory(in_memory) => ffi::Input::Memory(in_memory.layout()),
            Picture::Card(on_card) => ffi::Input::Card(on_card),
        };
        let config = ffi::Config {
            name,
            width,
            height,
            input,
            frame_rate: target.frame_rate.get(),
            bitrate: target.bitrate.get(),
            buffer: buffer_of(target),
            options: &OPTIONS,
        };
        let encoder = ffi::Encoder::open(&config).map_err(failed)?;
        Ok(Self {
            shape,
            frame_rate: target.frame_rate,
            bitrate: target.bitrate.get(),
            encoder,
            picture,
            packet: ffi::Packet::new().map_err(failed)?,
        })
    }

    /// Keeps to `target` from the next frame on.
    ///
    /// The card spends by the frame, a second's worth divided by the frames
    /// a second it was opened for. A target of another frame rate is kept
    /// to by giving it the bitrate that makes a frame cost what `target`
    /// lets it: a session is not opened anew, which would take a tenth of
    /// a second. The same rate given again changes nothing, and costs no
    /// keyframe.
    fn retarget(&mut self, target: Target) {
        let bitrate = for_frame_rate(target, self.frame_rate);
        if bitrate != self.bitrate {
            self.bitrate = bitrate;
            let given = Target {
                bitrate: NonZeroU32::new(bitrate).unwrap_or(NonZeroU32::MIN),
                frame_rate: self.frame_rate,
            };
            self.encoder.set_rate(bitrate, buffer_of(given));
        }
    }

    /// Encodes `pixels`, shown `pts` into the stream, as a keyframe if
    /// `keyframe` says so.
    fn encode(
        &mut self,
        pixels: &Pixels<'_>,
        pts: Duration,
        keyframe: bool,
    ) -> Result<Encoded, Failure> {
        let made = match (&mut self.picture, pixels) {
            (Picture::Memory(picture), Pixels::Memory(pixels)) => {
                picture
                    .fill(pixels.rows(), micros(pts), keyframe)
                    .map_err(Failure::Encode)?;
                self.encoder.encode(picture, &mut self.packet)
            }
            (Picture::Card(picture), Pixels::Card(pixels)) => {
                picture
                    .fill(pixels, micros(pts), keyframe)
                    .map_err(Failure::Encode)?;
                self.encoder.encode_card(picture, &mut self.packet)
            }
            // A session is opened for where its frames are.
            (Picture::Memory(_), Pixels::Card(_)) | (Picture::Card(_), Pixels::Memory(_)) => {
                return Err(Failure::Elsewhere);
            }
        }
        .map_err(Failure::Encode)?;
        if !made || self.packet.data().is_empty() {
            return Err(Failure::HeldBack);
        }
        Ok(Encoded {
            data: self.packet.data().to_vec(),
            keyframe: self.packet.is_keyframe(),
            quantizer: self.packet.quantizer().map(quantizer_of),
        })
    }
}

/// What a session made of one frame.
struct Encoded {
    data: Vec<u8>,
    keyframe: bool,
    /// The average quantizer of the frame, if the card said.
    quantizer: Option<u32>,
}

/// The average quantizer of a frame, from the one FFmpeg reports for it:
/// its NVENC encoder reports one less.
const fn quantizer_of(reported: u32) -> u32 {
    reported.saturating_add(1)
}

/// Bits the encoder may spend ahead of its rate: what one frame takes at
/// that rate. No frame, then, takes longer to send than the next one takes
/// to come.
fn buffer_of(target: Target) -> u32 {
    target.bitrate.get() / target.frame_rate
}

/// The bitrate that, spent over `frame_rate` frames a second, gives each
/// frame what `target` gives it. At least a bit a second, and at most what
/// FFmpeg is given.
fn for_frame_rate(target: Target, frame_rate: NonZeroU32) -> u32 {
    let bits = u64::from(target.bitrate.get()) * u64::from(frame_rate.get())
        / u64::from(target.frame_rate.get());
    u32::try_from(bits).unwrap_or(u32::MAX).max(1)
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
    #[error("the hardware encoder was given a picture on the card without a card to take it on")]
    NoCard,
    #[error("the hardware encoder was given a frame from another place than it was opened for")]
    Elsewhere,
}

impl From<Failure> for CodecError {
    fn from(failure: Failure) -> Self {
        Self::Backend(Box::new(failure))
    }
}

#[cfg(test)]
mod tests;
