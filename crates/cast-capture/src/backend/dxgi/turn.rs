//! A display that stands on its side.
//!
//! Windows hands out the picture of a turned display as the display lies,
//! not as its user sees it: a program that wants it upright turns it.

use cast_frame::Size;

/// Bytes of a pixel of a screen: blue, green, red and one that means
/// nothing.
const PIXEL: usize = 4;

/// How far a picture has to be turned clockwise to stand upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    /// It stands upright as it is.
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Turn {
    /// The size that a picture of `size` has once it stands upright.
    pub(super) const fn upright(self, size: Size) -> Size {
        match self {
            Self::None | Self::Half => size,
            Self::Quarter | Self::ThreeQuarters => Size::new(size.height, size.width),
        }
    }

    /// Copies the pixels of a picture of `size`, whose rows start `pitch`
    /// bytes apart in `rows`, so that they stand upright with no padding
    /// between rows. None when `rows` does not hold them all.
    pub(super) fn copy(self, rows: &[u8], pitch: usize, size: Size) -> Option<Vec<u8>> {
        let (columns, lines) = (length(size.width)?, length(size.height)?);
        let row_bytes = columns.checked_mul(PIXEL)?;
        if row_bytes == 0 || pitch < row_bytes || rows.len() < held(pitch, size)? {
            return None;
        }

        let mut upright = Vec::with_capacity(row_bytes.checked_mul(lines)?);
        if self == Self::None {
            for row in rows.chunks(pitch).take(lines) {
                upright.extend_from_slice(&row[..row_bytes]);
            }
            return Some(upright);
        }
        let turned = self.upright(size);
        for y in 0..length(turned.height)? {
            for x in 0..length(turned.width)? {
                let (column, line) = match self {
                    Self::None => (x, y),
                    Self::Quarter => (y, lines - 1 - x),
                    Self::Half => (columns - 1 - x, lines - 1 - y),
                    Self::ThreeQuarters => (columns - 1 - y, x),
                };
                let start = line * pitch + column * PIXEL;
                upright.extend_from_slice(&rows[start..start + PIXEL]);
            }
        }
        Some(upright)
    }
}

/// Bytes from the first pixel to the last of a picture of `size` whose rows
/// start `pitch` bytes apart. The last row has no padding after it.
pub(super) fn held(pitch: usize, size: Size) -> Option<usize> {
    let before_the_last = length(size.height)?.checked_sub(1)?.checked_mul(pitch)?;
    before_the_last.checked_add(length(size.width)?.checked_mul(PIXEL)?)
}

/// `side` pixels as a length in memory.
fn length(side: u32) -> Option<usize> {
    usize::try_from(side).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three columns and two rows, each pixel told by its number, with
    /// two pixels of padding after each row but the last:
    ///
    /// ```text
    /// 1 2 3
    /// 4 5 6
    /// ```
    const SIZE: Size = Size::new(3, 2);
    const PITCH: usize = 5 * PIXEL;

    fn rows() -> Vec<u8> {
        [1, 2, 3, 0, 0, 4, 5, 6]
            .into_iter()
            .flat_map(|pixel| [pixel; PIXEL])
            .collect()
    }

    fn copied(turn: Turn) -> Vec<u8> {
        let copied = turn.copy(&rows(), PITCH, SIZE).unwrap();
        // Pixels are moved whole.
        assert!(copied.chunks(PIXEL).all(|pixel| pixel == [pixel[0]; PIXEL]));
        copied.chunks(PIXEL).map(|pixel| pixel[0]).collect()
    }

    #[test]
    fn a_picture_that_stands_upright_loses_its_padding_alone() {
        assert_eq!(copied(Turn::None), [1, 2, 3, 4, 5, 6]);
        assert_eq!(Turn::None.upright(SIZE), SIZE);
    }

    #[test]
    fn a_turned_picture_is_turned_clockwise_until_it_stands() {
        // Two columns and three rows.
        assert_eq!(copied(Turn::Quarter), [4, 1, 5, 2, 6, 3]);
        assert_eq!(Turn::Quarter.upright(SIZE), Size::new(2, 3));
        assert_eq!(copied(Turn::ThreeQuarters), [3, 6, 2, 5, 1, 4]);
        assert_eq!(Turn::ThreeQuarters.upright(SIZE), Size::new(2, 3));
        // On its head.
        assert_eq!(copied(Turn::Half), [6, 5, 4, 3, 2, 1]);
        assert_eq!(Turn::Half.upright(SIZE), SIZE);
    }

    #[test]
    fn rows_that_do_not_hold_the_picture_give_none() {
        let rows = rows();
        assert_eq!(held(PITCH, SIZE), Some(rows.len()));

        for turn in [Turn::None, Turn::Quarter] {
            assert_eq!(turn.copy(&rows[1..], PITCH, SIZE), None);
            assert_eq!(turn.copy(&rows, 2 * PIXEL, SIZE), None);
            assert_eq!(turn.copy(&rows, PITCH, Size::new(3, 0)), None);
            assert_eq!(turn.copy(&rows, PITCH, Size::new(0, 2)), None);
        }
    }
}
