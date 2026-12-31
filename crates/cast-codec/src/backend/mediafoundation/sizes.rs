//! How large a picture an encoder takes.
//!
//! Media Foundation has no way to ask for a limit. What an encoder says is
//! whether it takes pictures of one size, so it is asked for one after the
//! other, the picture's own first.

use cast_frame::Size;

use crate::backend::fitting::fitting;

/// The limits encoders have, by what is known of cards: that of HEVC on most,
/// one of its display of 8K, that of H.264 on most, and those of older ones.
/// The largest first.
const LIMITS: [Size; 6] = [
    Size::new(8_192, 8_192),
    Size::new(8_192, 4_320),
    Size::new(4_096, 4_096),
    Size::new(4_096, 2_304),
    Size::new(3_840, 2_160),
    Size::new(1_920, 1_088),
];

/// The largest size with the shape of `size`, and no larger, that an encoder
/// takes as `takes` says. None if it takes none that is tried.
pub(super) fn largest(size: Size, mut takes: impl FnMut(Size) -> bool) -> Option<Size> {
    let is_beyond = |most: &Size| size.width > most.width || size.height > most.height;
    let smaller = LIMITS.into_iter().filter(is_beyond);
    let smaller = smaller.map(|most| fitting(size, most));
    [size].into_iter().chain(smaller).find(|&size| takes(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is found for a picture of `size` by an encoder that takes up to
    /// `most`, and what it was asked for.
    fn found(size: Size, most: Size) -> (Option<Size>, Vec<Size>) {
        let mut asked = Vec::new();
        let found = largest(size, |size| {
            asked.push(size);
            size.width <= most.width && size.height <= most.height
        });
        (found, asked)
    }

    #[test]
    fn a_picture_that_is_taken_is_left_as_it_is_and_nothing_else_is_asked() {
        let size = Size::new(2_560, 1_600);

        let (found, asked) = found(size, Size::new(4_096, 4_096));

        assert_eq!(found, Some(size));
        assert_eq!(asked, [size]);
    }

    #[test]
    fn a_picture_that_is_too_large_is_made_as_large_as_is_taken() {
        let wide = Size::new(5_120, 1_440);
        let fits = |size, most| found(size, most).0;

        assert_eq!(
            fits(wide, Size::new(4_096, 4_096)),
            Some(Size::new(4_096, 1_152))
        );
        assert_eq!(
            fits(wide, Size::new(1_920, 1_088)),
            Some(Size::new(1_920, 540))
        );
        // Not wider than the limit, but higher.
        assert_eq!(
            fits(Size::new(3_840, 2_400), Size::new(4_096, 2_304)),
            Some(Size::new(3_686, 2_304))
        );
        assert_eq!(fits(wide, Size::new(640, 480)), None);
    }

    #[test]
    fn no_size_is_asked_for_that_is_larger_than_the_picture() {
        let (_, asked) = found(Size::new(5_120, 1_440), Size::new(0, 0));

        assert!(asked.is_sorted_by_key(|size| std::cmp::Reverse(size.width)));
        assert_eq!(asked[0], Size::new(5_120, 1_440));
        assert!(asked[1..].iter().all(|size| size.width <= 4_096));
    }
}
