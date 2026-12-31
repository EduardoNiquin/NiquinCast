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

/// Whether `made` is what a picture of `size` becomes under some limit: one of
/// its sides is the limit's, and the other the largest even one that keeps the
/// shape. Which side that is cannot be told from `made` alone. As the other is
/// rounded down, a picture made to fit in `made` would come out smaller still.
#[cfg(test)]
pub(super) fn is_made_from(made: Size, size: Size) -> bool {
    let is_no_larger = made.width <= size.width && made.height <= size.height;
    let by_width = fitting(size, Size::new(made.width, u32::MAX));
    let by_height = fitting(size, Size::new(u32::MAX, made.height));
    is_no_larger && [by_width, by_height].contains(&made)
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
    fn every_size_that_is_asked_for_has_the_shape_of_the_picture_and_no_other_has() {
        // Wide, high, and one whose sides never come out even.
        for size in [
            Size::new(17_920, 640),
            Size::new(1_600, 9_000),
            Size::new(9_998, 8_334),
        ] {
            let (_, asked) = found(size, Size::new(0, 0));
            assert!(asked.len() > 3, "{asked:?}");
            for made in asked {
                assert!(is_made_from(made, size), "{made:?} of {size:?}");
            }
        }

        let wide = Size::new(17_920, 640);
        // 292 and a half, rounded down.
        assert!(is_made_from(Size::new(8_192, 292), wide));
        for other in [(8_192, 290), (8_192, 294), (8_190, 294), (17_920, 1_280)] {
            let other = Size::new(other.0, other.1);
            assert!(!is_made_from(other, wide), "{other:?}");
        }
    }

    #[test]
    fn no_size_is_asked_for_that_is_larger_than_the_picture() {
        let (_, asked) = found(Size::new(5_120, 1_440), Size::new(0, 0));

        assert!(asked.is_sorted_by_key(|size| std::cmp::Reverse(size.width)));
        assert_eq!(asked[0], Size::new(5_120, 1_440));
        assert!(asked[1..].iter().all(|size| size.width <= 4_096));
    }
}
