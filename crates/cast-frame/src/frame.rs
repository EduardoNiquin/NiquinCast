//! Raw, uncompressed frames.

use std::time::Duration;

use crate::{GpuPicture, Payload, Yuv420Buffer};

/// Dimensions of a frame in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Number of pixel columns.
    pub width: u32,
    /// Number of pixel rows.
    pub height: u32,
}

impl Size {
    /// Creates a size of `width` by `height` pixels.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Whether the size contains no pixels.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// Memory layout of a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Four 8-bit channels stored as blue, green, red, alpha.
    Bgra8,
    /// Three 8-bit channels stored as blue, green, red, and a fourth byte
    /// that means nothing. What a desktop hands out of an opaque screen.
    Bgrx8,
}

impl PixelFormat {
    /// Number of bytes one pixel occupies.
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgra8 | Self::Bgrx8 => 4,
        }
    }
}

/// One uncompressed picture and the moment it belongs to.
///
/// Frames can be neither cloned nor compared: a frame may come to hold a GPU
/// resource, for which neither operation is cheap or meaningful.
#[derive(Debug)]
pub struct Frame {
    size: Size,
    pts: Duration,
    buffer: FrameBuffer,
}

impl Frame {
    /// Wraps pixels held in system memory whose rows are `stride` bytes apart.
    ///
    /// `data` may be longer than the frame needs; the excess is ignored.
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] when `size` is empty, `stride` is shorter than
    /// one row of pixels or cuts a pixel in two, or `data` is too short for
    /// the frame.
    pub fn from_cpu(
        size: Size,
        format: PixelFormat,
        stride: usize,
        data: Vec<u8>,
        pts: Duration,
    ) -> Result<Self, FrameError> {
        let layout = RowLayout::new(size, format)?;
        let required = layout.len_with_stride(size, format, stride)?;
        if data.len() < required {
            return Err(FrameError::BufferTooSmall {
                actual: data.len(),
                required,
            });
        }

        let buffer = CpuBuffer {
            format,
            stride,
            layout,
            data: data.into(),
        };
        Ok(Self {
            size,
            pts,
            buffer: FrameBuffer::Cpu(buffer),
        })
    }

    /// Wraps pixels held in system memory with no padding between rows.
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] when `size` is empty or `data` is not exactly
    /// the length the frame needs.
    pub fn from_packed(
        size: Size,
        format: PixelFormat,
        data: Vec<u8>,
        pts: Duration,
    ) -> Result<Self, FrameError> {
        Self::from_packed_payload(size, format, data.into(), pts)
    }

    /// Wraps pixels as [`from_packed`](Self::from_packed) does, where they
    /// lie: after a header in their buffer, which is kept as it is.
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] when `size` is empty or `data` is not exactly
    /// the length the frame needs.
    pub fn from_packed_payload(
        size: Size,
        format: PixelFormat,
        data: Payload,
        pts: Duration,
    ) -> Result<Self, FrameError> {
        let layout = RowLayout::new(size, format)?;
        let expected = layout.packed_len(size)?;
        if data.len() != expected {
            return Err(FrameError::PackedLengthMismatch {
                actual: data.len(),
                expected,
            });
        }

        let buffer = CpuBuffer {
            format,
            stride: layout.row_bytes,
            layout,
            data,
        };
        Ok(Self {
            size,
            pts,
            buffer: FrameBuffer::Cpu(buffer),
        })
    }

    /// Wraps a picture in the three planes a video codec decodes to, held
    /// in system memory one after the other with no padding. See
    /// [`Yuv420Buffer`].
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] when `size` is empty or `data` is not exactly
    /// the length [`yuv420_len`](Self::yuv420_len) gives.
    pub fn from_yuv420(size: Size, data: Vec<u8>, pts: Duration) -> Result<Self, FrameError> {
        let buffer = Yuv420Buffer::new(size, data)?;
        Ok(Self {
            size,
            pts,
            buffer: FrameBuffer::Yuv420(buffer),
        })
    }

    /// Wraps a picture held on the graphics card, of `size`.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError::EmptySize`] when `size` is empty.
    pub fn from_gpu(size: Size, picture: GpuPicture, pts: Duration) -> Result<Self, FrameError> {
        if size.is_empty() {
            return Err(FrameError::EmptySize);
        }
        Ok(Self {
            size,
            pts,
            buffer: FrameBuffer::Gpu(picture),
        })
    }

    /// Bytes that [`from_yuv420`](Self::from_yuv420) needs for a picture of
    /// `size`.
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] when no picture can have this size.
    pub fn yuv420_len(size: Size) -> Result<usize, FrameError> {
        Yuv420Buffer::len_for(size)
    }

    /// Bytes that [`from_cpu`](Self::from_cpu) needs for a frame of this
    /// shape, so that a caller can tell before it copies any pixel whether
    /// it has them.
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] when no frame can have this shape.
    pub fn len_with_stride(
        size: Size,
        format: PixelFormat,
        stride: usize,
    ) -> Result<usize, FrameError> {
        RowLayout::new(size, format)?.len_with_stride(size, format, stride)
    }

    /// Bytes that [`from_packed`](Self::from_packed) needs for a frame of
    /// this shape.
    ///
    /// # Errors
    ///
    /// Returns a [`FrameError`] when no frame can have this shape.
    pub fn packed_len(size: Size, format: PixelFormat) -> Result<usize, FrameError> {
        RowLayout::new(size, format)?.packed_len(size)
    }

    /// Dimensions in pixels.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// Presentation timestamp: time since the start of the stream.
    #[must_use]
    pub const fn pts(&self) -> Duration {
        self.pts
    }

    /// Where the pixels live.
    #[must_use]
    pub const fn buffer(&self) -> &FrameBuffer {
        &self.buffer
    }

    /// The same picture at another moment of the stream: a screen that
    /// still shows it at `pts`.
    #[must_use]
    pub fn shown_at(self, pts: Duration) -> Self {
        Self { pts, ..self }
    }
}

/// Storage holding the pixels of a [`Frame`].
#[derive(Debug)]
pub enum FrameBuffer {
    /// Packed pixels in system memory: a screen as it is captured.
    Cpu(CpuBuffer),
    /// A picture in three planes in system memory: what a video codec
    /// decodes to.
    Yuv420(Yuv420Buffer),
    /// A picture held on the graphics card: on Windows what a video codec
    /// decodes to there, for a renderer that draws with the same card, or a
    /// screen converted there, for an encoder; on Linux a screen copied
    /// there, for an encoder that encodes on it.
    Gpu(GpuPicture),
}

/// Pixels in system memory, stored row by row from top to bottom.
#[derive(Debug)]
pub struct CpuBuffer {
    format: PixelFormat,
    stride: usize,
    layout: RowLayout,
    data: Payload,
}

impl CpuBuffer {
    /// Memory layout of each pixel.
    #[must_use]
    pub const fn format(&self) -> PixelFormat {
        self.format
    }

    /// The whole buffer, including any padding between rows.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Bytes from the start of one row to the start of the next. The buffer
    /// holds every row at this distance, the last one without its padding.
    #[must_use]
    pub fn stride(&self) -> usize {
        self.stride
    }

    /// The visible bytes of each row, top to bottom, without padding.
    pub fn rows(&self) -> impl Iterator<Item = &[u8]> {
        self.data()
            .chunks(self.stride)
            .take(self.layout.row_count)
            .map(|row| &row[..self.layout.row_bytes])
    }
}

/// Reasons why a [`Frame`] cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    /// The width or the height is zero.
    #[error("a frame cannot have an empty size")]
    EmptySize,
    /// The byte size of the frame overflows the address space.
    #[error("a {}x{} frame does not fit in memory", .0.width, .0.height)]
    TooLarge(Size),
    /// The stride cannot hold one row of pixels.
    #[error("a stride of {stride} bytes is below the {minimum} bytes one row needs")]
    StrideTooSmall {
        /// The rejected stride.
        stride: usize,
        /// Bytes of visible pixels in one row.
        minimum: usize,
    },
    /// The distance between two rows is not a whole number of pixels.
    #[error("a stride of {stride} bytes is not a multiple of the {pixel} bytes of a pixel")]
    StrideSplitsPixels {
        /// The rejected stride.
        stride: usize,
        /// Bytes one pixel occupies.
        pixel: usize,
    },
    /// The buffer ends before the last row does.
    #[error("the buffer holds {actual} bytes but the frame needs {required}")]
    BufferTooSmall {
        /// Length of the rejected buffer.
        actual: usize,
        /// Minimum length for the frame.
        required: usize,
    },
    /// A packed buffer must match the frame exactly.
    #[error("the packed buffer holds {actual} bytes but the frame is {expected}")]
    PackedLengthMismatch {
        /// Length of the rejected buffer.
        actual: usize,
        /// Exact length of the frame.
        expected: usize,
    },
}

/// Size of a frame expressed in bytes and rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowLayout {
    /// Bytes of visible pixels in one row.
    row_bytes: usize,
    row_count: usize,
}

impl RowLayout {
    fn new(size: Size, format: PixelFormat) -> Result<Self, FrameError> {
        if size.is_empty() {
            return Err(FrameError::EmptySize);
        }

        let too_large = || FrameError::TooLarge(size);
        let width = usize::try_from(size.width).map_err(|_| too_large())?;
        let row_count = usize::try_from(size.height).map_err(|_| too_large())?;
        let row_bytes = width
            .checked_mul(format.bytes_per_pixel())
            .ok_or_else(too_large)?;

        Ok(Self {
            row_bytes,
            row_count,
        })
    }

    /// Bytes of a frame whose rows follow each other without padding.
    fn packed_len(self, size: Size) -> Result<usize, FrameError> {
        self.row_bytes
            .checked_mul(self.row_count)
            .ok_or(FrameError::TooLarge(size))
    }

    /// Bytes of a frame whose rows are `stride` bytes apart.
    fn len_with_stride(
        self,
        size: Size,
        format: PixelFormat,
        stride: usize,
    ) -> Result<usize, FrameError> {
        if stride < self.row_bytes {
            return Err(FrameError::StrideTooSmall {
                stride,
                minimum: self.row_bytes,
            });
        }
        // Whoever draws a frame counts its rows in pixels, not in bytes.
        let pixel = format.bytes_per_pixel();
        if !stride.is_multiple_of(pixel) {
            return Err(FrameError::StrideSplitsPixels { stride, pixel });
        }

        // The last row needs no padding after it.
        stride
            .checked_mul(self.row_count - 1)
            .and_then(|bytes| bytes.checked_add(self.row_bytes))
            .ok_or(FrameError::TooLarge(size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: PixelFormat = PixelFormat::Bgra8;
    const PTS: Duration = Duration::from_millis(16);

    #[test]
    fn rows_skip_stride_padding() {
        let size = Size::new(1, 2);
        // Two rows of one pixel, each followed by four padding bytes.
        let data = vec![
            1, 2, 3, 4, 0xEE, 0xEE, 0xEE, 0xEE, 5, 6, 7, 8, 0xEE, 0xEE, 0xEE, 0xEE,
        ];

        let frame = Frame::from_cpu(size, FORMAT, 8, data, PTS).unwrap();

        let FrameBuffer::Cpu(buffer) = frame.buffer() else {
            panic!("packed pixels were wrapped as something else");
        };
        let rows: Vec<&[u8]> = buffer.rows().collect();
        assert_eq!(rows, [[1, 2, 3, 4], [5, 6, 7, 8]]);
        assert_eq!(frame.size(), size);
        assert_eq!(frame.pts(), PTS);
    }

    #[test]
    fn a_picture_shown_at_another_moment_is_the_same_picture() {
        let frame = Frame::from_packed(Size::new(1, 1), FORMAT, vec![1, 2, 3, 4], PTS).unwrap();
        let later = PTS * 3;

        let again = frame.shown_at(later);

        assert_eq!(again.pts(), later);
        assert_eq!(again.size(), Size::new(1, 1));
        let FrameBuffer::Cpu(buffer) = again.buffer() else {
            panic!("packed pixels became something else");
        };
        assert_eq!(buffer.data(), [1, 2, 3, 4]);
    }

    #[test]
    fn last_row_needs_no_trailing_padding() {
        let data = vec![0; 8 + 4];

        assert!(Frame::from_cpu(Size::new(1, 2), FORMAT, 8, data, PTS).is_ok());
    }

    #[test]
    fn empty_size_is_rejected() {
        let error = Frame::from_packed(Size::new(0, 4), FORMAT, Vec::new(), PTS).unwrap_err();

        assert_eq!(error, FrameError::EmptySize);
    }

    #[test]
    fn stride_shorter_than_a_row_is_rejected() {
        let error = Frame::from_cpu(Size::new(2, 1), FORMAT, 7, vec![0; 8], PTS).unwrap_err();

        assert_eq!(
            error,
            FrameError::StrideTooSmall {
                stride: 7,
                minimum: 8
            }
        );
    }

    #[test]
    fn a_stride_that_cuts_a_pixel_in_two_is_rejected() {
        let error = Frame::from_cpu(Size::new(1, 2), FORMAT, 6, vec![0; 12], PTS).unwrap_err();

        assert_eq!(
            error,
            FrameError::StrideSplitsPixels {
                stride: 6,
                pixel: 4
            }
        );
    }

    #[test]
    fn the_bytes_a_frame_needs_are_known_before_it_is_built() {
        let size = Size::new(3, 2);

        assert_eq!(Frame::packed_len(size, FORMAT), Ok(24));
        // One row with its padding, and one without.
        assert_eq!(Frame::len_with_stride(size, FORMAT, 16), Ok(16 + 12));
        assert_eq!(
            Frame::len_with_stride(size, FORMAT, 8),
            Err(FrameError::StrideTooSmall {
                stride: 8,
                minimum: 12
            })
        );
        assert_eq!(
            Frame::packed_len(Size::new(0, 2), FORMAT),
            Err(FrameError::EmptySize)
        );
    }

    #[test]
    fn short_buffer_is_rejected() {
        let error = Frame::from_cpu(Size::new(1, 2), FORMAT, 4, vec![0; 7], PTS).unwrap_err();

        assert_eq!(
            error,
            FrameError::BufferTooSmall {
                actual: 7,
                required: 8
            }
        );
    }

    #[test]
    fn packed_buffer_must_match_exactly() {
        let error = Frame::from_packed(Size::new(1, 1), FORMAT, vec![0; 5], PTS).unwrap_err();

        assert_eq!(
            error,
            FrameError::PackedLengthMismatch {
                actual: 5,
                expected: 4
            }
        );
    }

    #[test]
    fn pixels_after_a_header_are_wrapped_where_they_lie() {
        let buffer = vec![0xAA, 0xBB, 1, 2, 3, 4];
        let pixels = buffer.as_ptr().wrapping_add(2);
        let after_a_header = Payload::after(buffer, 2);

        let frame = Frame::from_packed_payload(Size::new(1, 1), FORMAT, after_a_header, PTS);

        let frame = frame.unwrap();
        let FrameBuffer::Cpu(buffer) = frame.buffer() else {
            panic!("packed pixels were wrapped as something else");
        };
        assert_eq!(buffer.data(), [1, 2, 3, 4]);
        assert_eq!(buffer.data().as_ptr(), pixels, "the pixels were moved");
    }

    #[test]
    fn sizes_that_overflow_are_rejected_without_allocating() {
        let size = Size::new(u32::MAX, u32::MAX);
        // The largest distance between rows that holds whole pixels.
        let stride = usize::MAX - 3;

        let error = Frame::from_cpu(size, FORMAT, stride, Vec::new(), PTS).unwrap_err();

        assert_eq!(error, FrameError::TooLarge(size));
    }
}
