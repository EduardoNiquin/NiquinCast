//! Decoding on an NVIDIA card, through NVDEC's own interface (ADR 0060).
//!
//! FFmpeg reaches NVDEC through decoders of its own that take the stream
//! apart first, which Fedora leaves out of its build: NVDEC's library has a
//! parser, and asks nothing of the system but the card's driver.
//!
//! One picture comes of every frame, before the next frame is given. Its
//! picture is in memory of the card, where a renderer that shares the card
//! shows it from; without one, it is copied into memory.

mod api;
mod library;
mod session;

use cast_frame::{Codec, EncodedFrame, Frame, GpuDevice, GpuLayout, GpuPicture};

use self::library::{Interface, LoadError};
use self::session::{Picture, SessionError, Stream};
use super::cuda::{Device, DeviceError};
use crate::{CodecError, Decoder};

/// An NVIDIA card that decodes video.
pub(super) struct Card {
    interface: &'static Interface,
    device: Device,
    /// Where the pictures go.
    destination: Destination,
}

/// Where the pictures of a decoder go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    /// Nowhere: they stay on the card, for a renderer that shares it.
    Card,
    /// Into memory: nobody shares the card.
    Memory,
}

impl Card {
    /// The card `shared` is a context on, whose pictures stay there, or
    /// else the first card of this machine, whose pictures go to memory.
    pub(super) fn open(shared: Option<&GpuDevice>) -> Result<Self, CardError> {
        let interface = Interface::get()?;
        let (device, destination) = match shared {
            Some(shared) => (Device::of(shared)?, Destination::Card),
            None => (Device::open()?, Destination::Memory),
        };
        Ok(Self {
            interface,
            device,
            destination,
        })
    }

    /// A decoder of `codec`. It takes nothing of the card until its first
    /// frame. Fails when the card does not decode the codec.
    pub(super) fn decoder(&self, codec: Codec) -> Result<NvdecDecoder, NotDecoded> {
        if !session::decodes(self.interface, &self.device, codec)? {
            return Err(NotDecoded::ByThisCard);
        }
        Ok(NvdecDecoder {
            codec,
            interface: self.interface,
            device: self.device.clone(),
            destination: self.destination,
            stream: None,
            chroma: Vec::new(),
            announced: false,
        })
    }
}

/// Decodes a video codec on an NVIDIA card.
pub(super) struct NvdecDecoder {
    codec: Codec,
    interface: &'static Interface,
    device: Device,
    destination: Destination,
    /// The stream on the card, from its first frame on. A stream that
    /// failed is let go of, and the next frame starts another.
    stream: Option<Stream>,
    /// Where the chroma of a picture is read to on its way to memory, kept
    /// for the next one.
    chroma: Vec<u8>,
    /// Whether the log says where the pictures are made.
    announced: bool,
}

impl NvdecDecoder {
    /// The picture of `frame`, on the card.
    fn picture(&mut self, frame: &EncodedFrame) -> Result<Picture, SessionError> {
        let mut stream = match self.stream.take() {
            Some(stream) => stream,
            None => Stream::open(self.interface, &self.device, self.codec)?,
        };
        let picture = stream.decode(&frame.data, frame.pts)?;
        self.stream = Some(stream);
        Ok(picture)
    }

    /// A frame of `picture`, left where it is.
    fn on_card(&self, picture: Picture) -> Result<Frame, CodecError> {
        let layout = GpuLayout::Nv12 {
            chroma: chroma_of(&picture),
        };
        let on_card = GpuPicture::new(
            self.device.gpu_device(),
            layout,
            picture.address,
            picture.pitch,
            Box::new(picture.lent),
        );
        Ok(Frame::from_gpu(picture.size, on_card, picture.pts)?)
    }

    /// A frame of `picture`, copied into memory.
    fn in_memory(&mut self, picture: &Picture) -> Result<Frame, CodecError> {
        let mut data = vec![0; Frame::yuv420_len(picture.size)?];
        let columns = in_memory(picture.size.width);
        let rows = in_memory(picture.size.height);
        let (luma, chroma) = data.split_at_mut(columns * rows);
        let read = |address, rows, to: &mut [u8]| {
            self.device
                .read(address, picture.pitch, rows, to)
                .map_err(SessionError::from)
        };
        read(picture.address, rows, luma)?;
        self.chroma.resize(chroma.len(), 0);
        read(chroma_of(picture), rows.div_ceil(2), &mut self.chroma)?;
        unweave(&self.chroma, chroma);
        Ok(Frame::from_yuv420(picture.size, data, picture.pts)?)
    }
}

impl Decoder for NvdecDecoder {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn begin_anew(&mut self) {
        self.stream = None;
    }

    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        if frame.codec != self.codec {
            return Err(CodecError::AnotherCodec {
                expected: self.codec,
                given: frame.codec,
            });
        }
        let picture = self.picture(&frame)?;
        let frame = match self.destination {
            Destination::Card => self.on_card(picture),
            Destination::Memory => self.in_memory(&picture),
        }?;
        if !self.announced {
            self.announced = true;
            tracing::info!(codec = ?self.codec, pictures_stay_in = ?self.destination, "decoding on the graphics card, through NVDEC");
        }
        Ok(Some(frame))
    }
}

/// Where the top row of chroma of `picture` starts: below the rows of
/// brightness, of which the card keeps an even number.
fn chroma_of(picture: &Picture) -> u64 {
    let rows = u64::from(picture.size.height).next_multiple_of(2);
    // A pitch is a length in memory, which fits.
    picture.address + rows * u64::try_from(picture.pitch).unwrap_or(0)
}

/// A side of a picture, as a length in memory.
fn in_memory(side: u32) -> usize {
    // The picture is in memory of the card: its sides fit.
    usize::try_from(side).unwrap_or(usize::MAX)
}

/// Takes the two planes of chroma that `woven` holds, a sample of each in
/// turn, apart into `planes`, one after the other and as long together.
fn unweave(woven: &[u8], planes: &mut [u8]) {
    let (blue, red) = planes.split_at_mut(planes.len() / 2);
    let (pairs, _) = woven.as_chunks::<2>();
    for ((pair, blue), red) in pairs.iter().zip(blue).zip(red) {
        [*blue, *red] = *pair;
    }
}

/// Why there is no decoding on the card.
#[derive(Debug, thiserror::Error)]
pub(super) enum CardError {
    #[error(transparent)]
    Library(#[from] LoadError),
    #[error(transparent)]
    Device(#[from] DeviceError),
}

/// Why the card has no decoder of a codec.
#[derive(Debug, thiserror::Error)]
pub(super) enum NotDecoded {
    #[error("this card does not decode it")]
    ByThisCard,
    #[error("the card did not say whether it decodes it")]
    Unsaid(#[from] DeviceError),
}

impl From<SessionError> for CodecError {
    fn from(failure: SessionError) -> Self {
        Self::Backend(Box::new(failure))
    }
}

#[cfg(test)]
mod tests;
