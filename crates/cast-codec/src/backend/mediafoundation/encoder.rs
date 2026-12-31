//! The encoder of a stream on a card's own encoder.

use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Frame, Size};

use super::call::chain;
use super::device::{Device, DeviceError};
use super::fineness::can_be_finer;
use super::nv12;
use super::prompt::FineTimer;
use super::rate::Rate;
use super::session::{Session, SessionError};
use super::settings::Settings;
use super::stream::Finished;
use super::transform::{Mft, MftError, Setup};
use crate::{CodecError, Encoder, Target};

/// Encodes one codec on a graphics card, through Media Foundation.
///
/// It holds nothing of the card until its first frame, and starts a stream
/// anew when the size of the frames changes, when the bitrate outgrows what
/// the stream was started for, and when the card's encoder fails in it.
pub(crate) struct MediaFoundationEncoder {
    /// The card it encodes on, whose pictures it takes where they are.
    device: Device,
    codec: Codec,
    settings: Settings,
    target: Target,
    /// Whether it keeps long-term references, where the card can.
    long_term: bool,
    open: Option<Open>,
    keyframe_wanted: bool,
    /// Whether the picture of the last frame could be made finer.
    refinable: bool,
}

/// A stream that runs, and what it was started for.
struct Open {
    session: Session<Mft>,
    /// Ends with the stream, if Windows granted it.
    _timer: Option<FineTimer>,
    size: Size,
    frame_rate: NonZeroU32,
    rate: Rate,
}

impl MediaFoundationEncoder {
    /// An encoder of `codec` on the card of `device`, for a stream of
    /// `target`, which keeps long-term references if `long_term` says so and
    /// the card can.
    pub(crate) const fn new(device: Device, codec: Codec, target: Target, long_term: bool) -> Self {
        Self {
            device,
            codec,
            settings: Settings::of(codec),
            target,
            long_term,
            open: None,
            keyframe_wanted: false,
            refinable: false,
        }
    }

    /// The same encoder with other `settings`, to find out what they do.
    #[cfg(all(test, feature = "ffmpeg"))]
    pub(super) const fn with(mut self, settings: Settings) -> Self {
        self.settings = settings;
        self
    }

    /// The stream for frames of `size`: the one that runs if it is for that
    /// size, a new one otherwise.
    fn session_for(&mut self, size: Size) -> Result<&mut Session<Mft>, Failure> {
        // Ended before the next one starts: a card has few to give.
        self.open.take_if(|open| open.size != size);
        let open = match &mut self.open {
            Some(open) => open,
            vacant => {
                let frame_rate = self.target.frame_rate;
                let rate = Rate::of(self.target, frame_rate);
                let setup = Setup {
                    codec: self.codec,
                    size,
                    frame_rate,
                    rate,
                    settings: self.settings,
                    long_term: self.long_term,
                };
                let session = self
                    .device
                    .session(&setup)
                    .map_err(|cause| Failure::Open { size, cause })?;
                vacant.insert(Open {
                    session,
                    _timer: FineTimer::start(),
                    size,
                    frame_rate,
                    rate,
                })
            }
        };
        Ok(&mut open.session)
    }

    /// Encodes `frame` in the stream for its size, which is ended if that
    /// fails: such an encoder is in no state to go on from.
    fn attempt(&mut self, frame: &Frame, keyframe: bool) -> Result<Finished, Failure> {
        let encoded = self.session_for(frame.size())?.encode(frame, keyframe);
        encoded.map_err(|cause| {
            self.open = None;
            match cause {
                SessionError::Transform(MftError::Unsupported(why)) => Failure::Unsupported(why),
                cause => Failure::Encode(cause),
            }
        })
    }
}

impl Encoder for MediaFoundationEncoder {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn request_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        if nv12::len_of(frame.size()).is_none() {
            return Err(CodecError::UnsupportedFrame(
                "the hardware encoder takes no picture of odd width or height",
            ));
        }
        let keyframe = std::mem::take(&mut self.keyframe_wanted);
        let was_running = self.open.is_some();
        let mut finished = self.attempt(frame, keyframe);
        if let Err(Failure::Encode(cause)) = &finished
            && was_running
        {
            // What an encoder dies of in the middle of a stream need not be
            // in the picture: another one is given it, once.
            let failure = chain(cause);
            tracing::warn!(failure, "the card's encoder failed: its stream starts anew");
            finished = self.attempt(frame, keyframe);
        }
        let finished = finished.inspect_err(|_| self.refinable = false)?;
        self.refinable = can_be_finer(&finished, frame.size());
        Ok(EncodedFrame {
            codec: self.codec,
            keyframe: finished.keyframe,
            pts: frame.pts(),
            data: finished.data.into(),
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
        let Some(open) = &mut self.open else {
            return;
        };
        let Rate { bitrate, .. } = Rate::of(target, open.frame_rate);
        if bitrate > open.rate.highest() {
            tracing::debug!(bitrate, "the bitrate outgrew the stream, which starts anew");
            self.open = None;
        } else if let Err(failure) = open.session.set_bitrate(bitrate) {
            // Started anew at the next frame, at the new rate.
            tracing::warn!(%failure, "the card did not change its rate: its stream starts anew");
            self.open = None;
        }
    }

    fn forget(&mut self, lost: Duration) -> bool {
        self.open
            .as_mut()
            .is_some_and(|open| open.session.forget(lost))
    }

    fn takes_gpu_pictures(&self) -> bool {
        true
    }
}

/// Why the card did not encode.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("no hardware encoder could be opened for frames of {}x{}", size.width, size.height)]
    Open {
        size: Size,
        #[source]
        cause: DeviceError,
    },
    #[error("the encoder does not take {0}")]
    Unsupported(&'static str),
    #[error("the hardware encoder failed")]
    Encode(#[source] SessionError<MftError>),
}

impl From<Failure> for CodecError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Unsupported(why) => Self::UnsupportedFrame(why),
            failure => Self::Backend(Box::new(failure)),
        }
    }
}
