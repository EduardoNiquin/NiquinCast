//! Makes frames of the pictures a display lends: on the graphics card for
//! an encoder that takes them there, in memory otherwise.

use std::time::Duration;

use cast_frame::{Frame, PixelFormat, Size};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

use super::card::Converter;
use super::follow::Failure;
use super::memory::Reader;
use super::turn::Turn;

/// Copies pictures of one size, which their display takes back.
#[derive(Debug)]
pub(super) struct Pictures {
    device: ID3D11Device,
    size: Size,
    turn: Turn,
    /// What copies them on the card, where they stay there.
    converter: Option<Converter>,
    /// What reads them into memory, once one comes that way.
    reader: Option<Reader>,
}

impl Pictures {
    /// Copies pictures of `size` on `device`, which need `turn` to stand
    /// upright: onto the card when `on_card` and the card can, into memory
    /// otherwise.
    pub(super) fn new(device: &ID3D11Device, size: Size, turn: Turn, on_card: bool) -> Self {
        let converter = if on_card {
            Converter::new(device, size, turn)
                .inspect_err(|failure| {
                    tracing::warn!(%failure, "the card cannot convert the screen for the encoder: it is captured in memory");
                })
                .ok()
        } else {
            None
        };
        let shown = turn.upright(size);
        tracing::info!(
            width = shown.width,
            height = shown.height,
            ?turn,
            place = %if converter.is_some() {
                "Card"
            } else {
                "Memory"
            },
            "the screen is captured"
        );
        Self {
            device: device.clone(),
            size,
            turn,
            converter,
            reader: None,
        }
    }

    /// The size of the pictures, as their display lends them.
    pub(super) const fn size(&self) -> Size {
        self.size
    }

    /// A frame of `picture`, shown at `pts`. A picture that cannot be
    /// copied on the card comes in memory, and so does every one after it.
    pub(super) fn copy(
        &mut self,
        picture: &ID3D11Texture2D,
        pts: Duration,
    ) -> Result<Frame, Failure> {
        if let Some(converter) = &self.converter {
            match converter.convert(picture) {
                Ok(converted) => {
                    return Frame::from_gpu(self.turn.upright(self.size), converted, pts)
                        .map_err(unusable);
                }
                Err(failure) => {
                    tracing::warn!(%failure, "a picture cannot be converted on the graphics card: the screen is captured in memory from now on");
                    self.converter = None;
                }
            }
        }

        let reader = match &mut self.reader {
            Some(reader) => reader,
            none => none.insert(Reader::new(&self.device, self.size)?),
        };
        let pixels = reader
            .read(picture, |rows, pitch| {
                self.turn.copy(rows, pitch, self.size)
            })?
            .ok_or_else(|| Failure::Unusable(TooShort.into()))?;
        let shown = self.turn.upright(self.size);
        // The fourth byte of a pixel of a screen means nothing.
        Frame::from_packed(shown, PixelFormat::Bgrx8, pixels, pts).map_err(unusable)
    }
}

/// A picture that makes no frame: none of its display would.
fn unusable(error: cast_frame::FrameError) -> Failure {
    Failure::Unusable(error.into())
}

/// The card lent less memory than the picture takes.
#[derive(Debug, thiserror::Error)]
#[error("the graphics card lent fewer rows than the picture of the screen has")]
struct TooShort;

#[cfg(test)]
mod tests {
    use cast_frame::FrameBuffer;

    use super::super::testing::{self, QUARTERS, QUARTERS_NV12, SIZE};
    use super::*;

    const PTS: Duration = Duration::from_millis(7);

    /// The pixel at the middle of each quarter of a frame in memory.
    fn middles(frame: &Frame) -> [[u8; 3]; 4] {
        let FrameBuffer::Cpu(buffer) = frame.buffer() else {
            panic!("expected a picture in memory, got {:?}", frame.buffer());
        };
        assert_eq!(buffer.format(), PixelFormat::Bgrx8);
        testing::middles_of_bgrx(buffer.data(), frame.size())
    }

    #[test]
    fn a_picture_comes_in_memory_as_the_screen_shows_it() {
        let device = testing::software_card();
        let screen = testing::quarters(&device);
        let mut pictures = Pictures::new(&device, SIZE, Turn::None, false);

        // More than once: what it is read through is used again.
        for _ in 0..2 {
            let frame = pictures.copy(&screen, PTS).unwrap();

            assert_eq!((frame.size(), frame.pts()), (SIZE, PTS));
            assert_eq!(middles(&frame), QUARTERS);
        }
    }

    #[test]
    fn a_picture_of_a_turned_display_stands_upright() {
        let device = testing::software_card();
        let screen = testing::quarters(&device);
        let mut pictures = Pictures::new(&device, SIZE, Turn::Quarter, false);

        let frame = pictures.copy(&screen, PTS).unwrap();

        assert_eq!(frame.size(), Size::new(SIZE.height, SIZE.width));
        // Turned clockwise, the bottom left comes to the top left.
        let [top_left, top_right, bottom_left, bottom_right] = QUARTERS;
        let turned = [bottom_left, top_left, bottom_right, top_right];
        assert_eq!(middles(&frame), turned);
    }

    /// The software card has no video processor by its documentation, and
    /// then this is about pictures that come in memory for want of one. If
    /// it has one after all, it is about its colours.
    #[test]
    fn a_picture_meant_for_the_card_has_its_colours_wherever_it_comes() {
        let device = testing::software_card();
        let screen = testing::quarters(&device);
        let mut pictures = Pictures::new(&device, SIZE, Turn::None, true);

        let frame = pictures.copy(&screen, PTS).unwrap();

        assert_eq!((frame.size(), frame.pts()), (SIZE, PTS));
        if let FrameBuffer::Gpu(picture) = frame.buffer() {
            testing::assert_close(testing::middles_of_nv12(picture, SIZE), QUARTERS_NV12);
        } else {
            assert_eq!(middles(&frame), QUARTERS);
        }
    }
}
