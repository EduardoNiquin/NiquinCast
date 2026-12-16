//! Pictures in the planes video codecs work in.

use crate::{FrameError, Size};

/// A picture as a video codec decodes it, held in system memory: brightness
/// for every pixel, and colour for every square of two by two pixels.
///
/// It is three planes of 8 bits a sample, one after the other without
/// padding: luma, then the blue and the red difference of chroma. The
/// layout is known as I420. What its numbers mean as colours is given in
/// `docs/protocol.md`, with the codecs that produce it.
#[derive(Debug)]
pub struct Yuv420Buffer {
    layout: Layout,
    data: Vec<u8>,
}

impl Yuv420Buffer {
    /// Wraps the three planes of a picture of `size`.
    pub(crate) fn new(size: Size, data: Vec<u8>) -> Result<Self, FrameError> {
        let layout = Layout::of(size)?;
        let expected = layout.len();
        if data.len() != expected {
            return Err(FrameError::PackedLengthMismatch {
                actual: data.len(),
                expected,
            });
        }
        Ok(Self { layout, data })
    }

    /// Bytes the three planes of a picture of `size` take together.
    pub(crate) fn len_for(size: Size) -> Result<usize, FrameError> {
        Layout::of(size).map(Layout::len)
    }

    /// Brightness: one sample for every pixel, row after row from the top.
    #[must_use]
    pub fn luma(&self) -> &[u8] {
        self.planes().0
    }

    /// The blue difference of chroma, often called U or Cb: one sample for
    /// every square of [`chroma_size`](Self::chroma_size).
    #[must_use]
    pub fn chroma_blue(&self) -> &[u8] {
        self.planes().1
    }

    /// The red difference of chroma, often called V or Cr: one sample for
    /// every square of [`chroma_size`](Self::chroma_size).
    #[must_use]
    pub fn chroma_red(&self) -> &[u8] {
        self.planes().2
    }

    /// Columns and rows of each plane of chroma: half those of the picture,
    /// rounded up.
    #[must_use]
    pub const fn chroma_size(&self) -> Size {
        self.layout.chroma
    }

    /// Columns and rows of each plane of chroma of a picture of `size`.
    #[must_use]
    pub const fn chroma_size_of(size: Size) -> Size {
        Size::new(size.width.div_ceil(2), size.height.div_ceil(2))
    }

    /// Luma, blue chroma and red chroma. The buffer is exactly as long as
    /// the three, which was checked when it was made.
    fn planes(&self) -> (&[u8], &[u8], &[u8]) {
        let (luma, chroma) = self.data.split_at(self.layout.luma_len);
        let (blue, red) = chroma.split_at(self.layout.chroma_len);
        (luma, blue, red)
    }
}

/// Sizes of the planes of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    luma_len: usize,
    chroma: Size,
    /// Bytes of one plane of chroma.
    chroma_len: usize,
}

impl Layout {
    fn of(size: Size) -> Result<Self, FrameError> {
        if size.is_empty() {
            return Err(FrameError::EmptySize);
        }
        let chroma = Yuv420Buffer::chroma_size_of(size);
        let area = |plane: Size| {
            let columns = usize::try_from(plane.width).ok()?;
            columns.checked_mul(usize::try_from(plane.height).ok()?)
        };
        let fitting = || {
            let luma_len = area(size)?;
            let chroma_len = area(chroma)?;
            // The three together have to fit as well.
            luma_len.checked_add(chroma_len.checked_mul(2)?)?;
            Some(Self {
                luma_len,
                chroma,
                chroma_len,
            })
        };
        fitting().ok_or(FrameError::TooLarge(size))
    }

    /// Bytes of the three planes together. That they fit was checked when
    /// the layout was made.
    const fn len(self) -> usize {
        self.luma_len + 2 * self.chroma_len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_planes_are_luma_then_blue_then_red() {
        let size = Size::new(4, 2);
        let data = vec![1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 3, 3];

        let buffer = Yuv420Buffer::new(size, data).unwrap();

        assert_eq!(buffer.luma(), [1; 8]);
        assert_eq!(buffer.chroma_blue(), [2; 2]);
        assert_eq!(buffer.chroma_red(), [3; 2]);
        assert_eq!(buffer.chroma_size(), Size::new(2, 1));
    }

    #[test]
    fn a_picture_of_odd_size_has_chroma_for_its_last_column_and_row() {
        let size = Size::new(3, 3);
        // Nine of luma, and two planes of two by two.
        let data = vec![0; 9 + 4 + 4];

        let buffer = Yuv420Buffer::new(size, data).unwrap();

        assert_eq!(buffer.chroma_size(), Size::new(2, 2));
        assert_eq!(buffer.chroma_red().len(), 4);
    }

    #[test]
    fn a_buffer_of_another_length_is_rejected() {
        let size = Size::new(2, 2);
        assert_eq!(Yuv420Buffer::len_for(size), Ok(6));

        for len in [5, 7] {
            let error = Yuv420Buffer::new(size, vec![0; len]).unwrap_err();

            assert_eq!(
                error,
                FrameError::PackedLengthMismatch {
                    actual: len,
                    expected: 6
                }
            );
        }
    }

    #[test]
    fn a_picture_without_pixels_or_too_large_for_memory_is_rejected() {
        let empty = Size::new(0, 4);
        let huge = Size::new(u32::MAX, u32::MAX);

        assert_eq!(Yuv420Buffer::len_for(empty), Err(FrameError::EmptySize));
        assert_eq!(Yuv420Buffer::len_for(huge), Err(FrameError::TooLarge(huge)));
    }
}
