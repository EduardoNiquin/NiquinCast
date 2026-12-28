//! The encoder of a stream on a card's own encoder.

use std::num::NonZeroU32;
use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Frame, Size};

use super::device::{Device, DeviceError};
use super::nv12;
use super::rate::Rate;
use super::session::{Session, SessionError};
use super::transform::{FLOOR, Mft, MftError, Setup};
use crate::{CodecError, Encoder, Target};

/// Encodes H.264 on a graphics card, through Media Foundation.
///
/// It holds nothing of the card until its first frame, and starts a stream
/// anew when the size of the frames changes.
pub(crate) struct MediaFoundationEncoder {
    /// The card it encodes on, whose pictures it takes where they are.
    device: Device,
    target: Target,
    /// Whether it keeps long-term references, where the card can.
    long_term: bool,
    open: Option<Open>,
    keyframe_wanted: bool,
    /// Whether the last frame was coarser than the floor.
    refinable: bool,
}

/// A stream that runs, and what it was started for.
struct Open {
    session: Session<Mft>,
    size: Size,
    frame_rate: NonZeroU32,
}

impl MediaFoundationEncoder {
    /// An encoder on the card of `device`, for a stream of `target`, which
    /// keeps long-term references if `long_term` says so and the card can.
    pub(crate) const fn new(device: Device, target: Target, long_term: bool) -> Self {
        Self {
            device,
            target,
            long_term,
            open: None,
            keyframe_wanted: false,
            refinable: false,
        }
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
                let setup = Setup {
                    size,
                    frame_rate,
                    rate: Rate::of(self.target, frame_rate),
                    long_term: self.long_term,
                };
                let session = self
                    .device
                    .session(&setup)
                    .map_err(|cause| Failure::Open { size, cause })?;
                vacant.insert(Open {
                    session,
                    size,
                    frame_rate,
                })
            }
        };
        Ok(&mut open.session)
    }
}

impl Encoder for MediaFoundationEncoder {
    fn codec(&self) -> Codec {
        Codec::H264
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
        let encoded = self.session_for(frame.size())?.encode(frame, keyframe);
        let finished = match encoded {
            Ok(finished) => finished,
            Err(cause) => {
                // An encoder that failed is in no state to go on from.
                self.open = None;
                self.refinable = false;
                return Err(match cause {
                    SessionError::Transform(MftError::Unsupported(why)) => {
                        CodecError::UnsupportedFrame(why)
                    }
                    cause => Failure::Encode(cause).into(),
                });
            }
        };
        // One that does not say how fine it is is taken for fine: sent
        // again without end, it would never be found to be.
        self.refinable = finished.quantizer.is_some_and(|used| used > FLOOR);
        Ok(EncodedFrame {
            codec: Codec::H264,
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
        let rate = Rate::of(target, open.frame_rate);
        if let Err(failure) = open.session.retarget(rate) {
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
    #[error("the hardware encoder failed")]
    Encode(#[source] SessionError<MftError>),
}

impl From<Failure> for CodecError {
    fn from(failure: Failure) -> Self {
        Self::Backend(Box::new(failure))
    }
}
