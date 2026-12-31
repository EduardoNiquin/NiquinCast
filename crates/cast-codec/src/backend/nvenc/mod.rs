//! Encoding on an NVIDIA card, through NVENC's own interface (ADR 0036).
//!
//! The card takes the pixels of a screen as they are and turns them into
//! the colours of a video stream itself. It is asked for the shortest
//! delay: one frame out for every frame in, each depending only on frames
//! before it. A picture that is already on the card, in memory of the
//! encoder's own context, is read where it is (ADR 0031).
//!
//! Through its own interface, the card changes its rate in the stream that
//! runs, without a keyframe, and leaves frames a client lost out of what
//! later frames refer to, so that the next one is made from a frame the
//! client has: neither reaches the card through FFmpeg (ADR 0033).

mod api;
#[cfg(target_os = "linux")]
mod cuda;
mod fitting;
mod floor;
mod library;
#[cfg(not(target_os = "linux"))]
mod no_device;
mod parameter_sets;
mod references;
mod session;

use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Frame, FrameBuffer, PixelFormat, Size};

pub(crate) use self::card::Device;
#[cfg(target_os = "linux")]
use self::cuda as card;
use self::fitting::{Order, Shrinker, fitting};
use self::floor::{FINE, Floor};
#[cfg(not(target_os = "linux"))]
use self::no_device as card;
use self::session::{Input, Pixels, Session, SessionError, Shape};
use crate::backend::level;
use crate::{CodecError, Encoder, Target};

/// Keeps the tests that open sessions of NVENC from doing so side by side:
/// sessions of one process, one closed and another opened while a third
/// runs, now and then crash a thread of driver 620.85.02 (ADR 0036). A host
/// never holds two at once.
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static SESSIONS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SESSIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The video codecs NVENC encodes for this project, most wanted first.
const CODECS: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// The picture that tells whether the card encodes a codec at all.
const TRIAL: Shape = Shape {
    size: Size::new(1280, 720),
    input: Input::Memory,
};

/// The stream a trial is opened for.
const TRIAL_TARGET: Target = Target {
    bitrate: NonZeroU32::new(10_000_000).unwrap(),
    frame_rate: NonZeroU32::new(60).unwrap(),
};

/// Finds out whether the card of `device` encodes `codec`, by opening a
/// session of it.
pub(super) fn try_out(device: &Device, codec: Codec) -> Result<(), SessionError> {
    let Target {
        bitrate,
        frame_rate,
    } = TRIAL_TARGET;
    Session::open(device, codec, TRIAL, frame_rate, bitrate.get())
        .map(drop)
        .inspect_err(|failure| {
            tracing::info!(?codec, %failure, "the card encodes no stream of a codec");
        })
}

/// Encodes on an NVIDIA card.
///
/// It holds nothing of the card until its first frame, and opens a session
/// anew when the size of the frames changes, or where they are.
pub(crate) struct NvencEncoder {
    codec: Codec,
    target: Target,
    /// The card it encodes on, whose pictures it takes where they are.
    device: Device,
    /// The encoder on the card, open for frames of one shape.
    session: Option<Session>,
    /// The largest picture the card encodes in this codec, once it was given
    /// a larger one.
    most: Option<Size>,
    /// What makes such pictures fit.
    shrinker: Option<Shrinker>,
    /// Pixels of a picture on the card, on their way to that.
    read: Vec<u8>,
    keyframe_wanted: bool,
    /// Whether the last frame was coarser than it may stay.
    refinable: bool,
    /// The frames of the session since its last keyframe, the newest last,
    /// as many as it refers back to: those it can leave out of what later
    /// frames refer to, while one before them is still there to refer to.
    recent: VecDeque<Made>,
    /// The frames to leave out, which the session is told just before the
    /// next frame: a session opened anew meanwhile knows none of them.
    forgotten: Vec<u64>,
    /// How fine the next frame may be.
    floor: Floor,
}

/// A frame the session made.
#[derive(Debug, Clone, Copy)]
struct Made {
    /// The time it was shown at, which the caller knows it by.
    pts: Duration,
    /// What the session calls it.
    stamp: u64,
}

impl NvencEncoder {
    /// An encoder of `codec` on the card of `device`, for a stream of
    /// `target`, if NVENC has one.
    pub(crate) fn of(codec: Codec, target: Target, device: Device) -> Option<Self> {
        CODECS.contains(&codec).then_some(Self {
            codec,
            target,
            device,
            session: None,
            most: None,
            shrinker: None,
            read: Vec::new(),
            keyframe_wanted: false,
            refinable: false,
            recent: VecDeque::new(),
            forgotten: Vec::new(),
            floor: Floor::default(),
        })
    }

    /// The session for frames of `shape`: the one that is open if it is
    /// for that shape, a new one otherwise.
    fn session_for(&mut self, shape: Shape) -> Result<&mut Session, Failure> {
        if self
            .session
            .as_ref()
            .is_some_and(|open| open.shape() != shape)
        {
            // Closed before the next one opens: a card has few sessions to
            // give.
            self.close();
        }
        match &mut self.session {
            Some(session) => Ok(session),
            vacant => {
                let Target { frame_rate, .. } = self.target;
                let frame_rate = level::frame_rate_for(self.codec, shape.size, frame_rate);
                let bitrate = for_frame_rate(self.target, frame_rate);
                let opened = Session::open(&self.device, self.codec, shape, frame_rate, bitrate);
                if let Err(SessionError::TooLarge { most }) = &opened {
                    self.most = Some(*most);
                }
                let opened = opened.map_err(|cause| Failure::Open {
                    size: shape.size,
                    cause,
                })?;
                Ok(vacant.insert(opened))
            }
        }
    }

    /// The picture of `frame`, in memory and made to fit, if it is larger than
    /// the card is known to encode.
    fn shrunk(&mut self, frame: &Frame) -> Result<Option<Frame>, CodecError> {
        let from = frame.size();
        let Some(most) = self.most else {
            return Ok(None);
        };
        if from.width <= most.width && from.height <= most.height {
            return Ok(None);
        }
        let kept = self.shrinker.take().filter(|kept| kept.from() == from);
        let shrinker = self.shrinker.insert(kept.unwrap_or_else(|| {
            let to = fitting(from, most);
            tracing::info!(
                codec = ?self.codec,
                ?from,
                ?to,
                "the picture is larger than the card encodes: it is made smaller"
            );
            Shrinker::new(from, to)
        }));
        let shrunk = match frame.buffer() {
            FrameBuffer::Cpu(pixels) => {
                shrinker.shrink(pixels.data(), pixels.stride(), Order::BlueFirst)
            }
            FrameBuffer::Gpu(picture)
                if self.device.holds(picture) && card::resource_of(picture).is_some() =>
            {
                card::read(&self.device, picture, from, &mut self.read).map_err(Failure::Read)?;
                let stride = self.read.len() / usize::try_from(from.height).unwrap_or(1);
                shrinker.shrink(&self.read, stride, Order::RedFirst)
            }
            // Refused as it is.
            FrameBuffer::Gpu(_) | FrameBuffer::Yuv420(_) => return Ok(None),
        };
        let shrunk = shrunk.ok_or(CodecError::UnsupportedFrame(
            "the picture has fewer pixels than its size says",
        ))?;
        let to = shrinker.to();
        Ok(Some(Frame::from_packed(
            to,
            PixelFormat::Bgrx8,
            shrunk,
            frame.pts(),
        )?))
    }

    /// Closes the session, and forgets what it made.
    fn close(&mut self) {
        self.session = None;
        self.recent.clear();
        self.forgotten.clear();
    }

    /// Encodes `frame`, made to fit if it is larger than the card is known to
    /// take.
    fn encode_as_known(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        let shrunk = self.shrunk(frame)?;
        let frame = shrunk.as_ref().unwrap_or(frame);
        let (pixels, input) = match frame.buffer() {
            FrameBuffer::Cpu(pixels) => (Pixels::Memory(pixels), Input::Memory),
            FrameBuffer::Gpu(picture) if self.device.holds(picture) => {
                let resource = card::resource_of(picture).ok_or(CodecError::UnsupportedFrame(
                    "a picture on the card that NVENC cannot reach",
                ))?;
                (Pixels::Card(resource), Input::Card)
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
            input,
        };
        let floor = self.floor.of_next();
        if let Some(Err(failure)) = self.session.as_mut().map(|open| open.keep_above(floor)) {
            // As after a change of the rate that failed.
            tracing::warn!(%failure, "the card did not change its floor on quality: its session starts anew");
            self.close();
        }
        let mut forgotten = std::mem::take(&mut self.forgotten);
        // A session opened anew refers to nothing of the one before, and
        // stamps its frames anew.
        if self
            .session
            .as_ref()
            .is_none_or(|open| open.shape() != shape)
        {
            forgotten.clear();
        }
        let session = self.session_for(shape)?;
        let encoded = forgotten
            .into_iter()
            .try_for_each(|stamp| session.forget(stamp))
            .and_then(|()| session.encode(&pixels, keyframe));
        let references = session.references;
        let encoded = match encoded {
            Ok(encoded) => encoded,
            Err(cause) => {
                // An encoder that failed is in no state to go on from.
                self.close();
                self.refinable = false;
                return Err(Failure::Encode(cause).into());
            }
        };
        if encoded.keyframe {
            self.recent.clear();
        }
        if self.recent.len() >= usize::try_from(references).unwrap_or(usize::MAX) {
            self.recent.pop_front();
        }
        self.recent.push_back(Made {
            pts: frame.pts(),
            stamp: encoded.stamp,
        });
        self.refinable = encoded.quantizer > FINE;
        let data = if codec == Codec::H264 && encoded.keyframe {
            parameter_sets::allow_gaps(&encoded.data).map_err(Failure::ParameterSets)?
        } else {
            encoded.data
        };
        Ok(EncodedFrame {
            codec,
            keyframe: encoded.keyframe,
            pts: frame.pts(),
            data: data.into(),
        })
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
        let known = self.most;
        let encoded = self.encode_as_known(frame);
        if encoded.is_err() && self.most != known {
            // The card has just said how large a picture may be.
            return self.encode_as_known(frame);
        }
        encoded
    }
    fn can_refine(&self) -> bool {
        self.refinable
    }

    fn target(&self) -> Option<Target> {
        Some(self.target)
    }

    /// The card spends by the frame, a second's worth divided by the frames
    /// a second its session was opened for. A target of another frame rate
    /// is kept to by giving it the bitrate that makes a frame cost what
    /// `target` lets it: a session is not opened anew, which would take a
    /// tenth of a second and a keyframe.
    fn retarget(&mut self, target: Target) {
        self.target = target;
        let Some(session) = &mut self.session else {
            return;
        };
        let bitrate = for_frame_rate(target, session.frame_rate());
        if let Err(failure) = session.retarget(bitrate) {
            // Opened anew at the next frame, at the new rate.
            tracing::warn!(%failure, "the card did not change its rate: its session starts anew");
            self.close();
        }
    }

    fn forget(&mut self, lost: Duration) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        if !session.forgets {
            return false;
        }
        // The first frame of those it knows is not one: a frame before the
        // lost one has to be there to refer to.
        let Some(place) = self.recent.iter().position(|made| made.pts == lost) else {
            return false;
        };
        if place == 0 {
            return false;
        }
        self.forgotten
            .extend(self.recent.iter().skip(place).map(|made| made.stamp));
        // They are no longer what anything refers to.
        self.recent.truncate(place);
        self.floor.lost();
        true
    }

    fn takes_gpu_pictures(&self) -> bool {
        true
    }
}

/// The bitrate that, spent over `frame_rate` frames a second, gives each
/// frame what `target` gives it. At least a bit a second.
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
        cause: SessionError,
    },
    #[error("a picture that is to be made smaller could not be read off the card")]
    Read(#[source] card::DeviceError),
    #[error("the hardware encoder failed")]
    Encode(#[source] SessionError),
    #[error("the hardware encoder made a stream that could not be marked")]
    ParameterSets(#[source] parameter_sets::MalformedSet),
}

impl From<Failure> for CodecError {
    fn from(failure: Failure) -> Self {
        Self::Backend(Box::new(failure))
    }
}

#[cfg(test)]
mod tests;
