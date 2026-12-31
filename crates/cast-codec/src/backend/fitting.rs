//! Pictures that are larger than the card encodes, made to fit.
//!
//! Each side of a codec has a limit of its own: most cards take no H.264 wider
//! than 4,096 pixels, and a wide screen has more. Every pixel of the smaller
//! picture is the average of those it covers, so that thin lines get softer
//! and none is left out.

use std::num::NonZeroUsize;
use std::thread;

use cast_frame::Size;

/// Bytes of a pixel.
const PIXEL: usize = 4;

/// What the shares of the pixels that make one add up to.
const WHOLE: u32 = 256;

/// The most threads a picture is divided among. On one, a screen of 5,120 by
/// 1,440 takes longer than a frame lasts.
const MOST_THREADS: usize = 4;

/// In which order the bytes of a pixel lie, the fourth aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    BlueFirst,
    RedFirst,
}

/// The largest picture that has the shape of one of `size` and is within
/// `most`, with sides that are even, as those of video are.
pub(super) fn fitting(size: Size, most: Size) -> Size {
    let (width, height) = (u64::from(size.width), u64::from(size.height));
    let (wide, high) = (u64::from(most.width), u64::from(most.height));
    // Whichever side is further beyond its limit decides.
    let (width, height) = if width * high >= height * wide {
        (wide, height * wide / width.max(1))
    } else {
        (width * high / height.max(1), high)
    };
    let even = |side: u64| u32::try_from((side & !1).max(2)).unwrap_or(u32::MAX);
    Size::new(even(width), even(height))
}

/// Makes pictures of one size smaller.
pub(super) struct Shrinker {
    from: Size,
    to: Size,
    columns: Vec<Share>,
    rows: Vec<Share>,
}

/// What one row or column of the smaller picture is made of: some that lie
/// side by side in the larger one, and how much of each.
#[derive(Debug, PartialEq, Eq)]
struct Share {
    first: usize,
    /// Add up to [`WHOLE`].
    parts: Vec<u16>,
}

impl Shrinker {
    /// For pictures of `from`, which are to be of `to`, no larger on either
    /// side.
    pub(super) fn new(from: Size, to: Size) -> Self {
        Self {
            from,
            to,
            columns: shares(from.width, to.width),
            rows: shares(from.height, to.height),
        }
    }

    #[cfg(feature = "nvenc")]
    pub(super) const fn from(&self) -> Size {
        self.from
    }

    #[cfg(feature = "nvenc")]
    pub(super) const fn to(&self) -> Size {
        self.to
    }

    /// The smaller picture, blue first and packed, of the one in `pixels`,
    /// whose rows are `stride` bytes apart and in `order`. None if there are
    /// fewer than it takes.
    pub(super) fn shrink(&self, pixels: &[u8], stride: usize, order: Order) -> Option<Vec<u8>> {
        let row_len = side(self.from.width) * PIXEL;
        let needed = stride.checked_mul(side(self.from.height).checked_sub(1)?)? + row_len;
        if stride < row_len || pixels.len() < needed {
            return None;
        }
        let made_len = side(self.to.width) * PIXEL;
        let mut made = vec![0; made_len * self.rows.len()];
        let threads = thread::available_parallelism().map_or(1, NonZeroUsize::get);
        let band = self.rows.len().div_ceil(threads.min(MOST_THREADS)).max(1);
        thread::scope(|threads| {
            for (rows, made) in self.rows.chunks(band).zip(made.chunks_mut(band * made_len)) {
                threads.spawn(move || {
                    let mut sums = vec![0; row_len];
                    for (row, made) in rows.iter().zip(made.chunks_exact_mut(made_len)) {
                        sums.fill(0);
                        for (at, part) in (row.first..).zip(&row.parts) {
                            add(&pixels[at * stride..][..row_len], *part, &mut sums);
                        }
                        self.shrink_row(&sums, order, made);
                    }
                });
            }
        });
        Some(made)
    }

    /// Makes the row `made` out of `sums`, which are [`WHOLE`] times what the
    /// rows it covers are on average.
    fn shrink_row(&self, sums: &[u16], order: Order, made: &mut [u8]) {
        for (column, made) in self.columns.iter().zip(made.as_chunks_mut::<PIXEL>().0) {
            // Rounded to the nearest.
            let mut pixel = [WHOLE * WHOLE / 2; 3];
            let (covered, _) = sums[column.first * PIXEL..].as_chunks::<PIXEL>();
            for (part, covered) in column.parts.iter().zip(covered) {
                for (sum, covered) in pixel.iter_mut().zip(covered) {
                    *sum += u32::from(*part) * u32::from(*covered);
                }
            }
            if order == Order::RedFirst {
                pixel.swap(0, 2);
            }
            for (made, sum) in made.iter_mut().zip(pixel) {
                // The highest of the three bytes of a sum.
                *made = sum.to_le_bytes()[2];
            }
        }
    }
}

/// Adds `part` of each of `bytes` to `sums`.
fn add(bytes: &[u8], part: u16, sums: &mut [u16]) {
    for (sum, byte) in sums.iter_mut().zip(bytes) {
        // The parts of a row add up to 256: 255 times that has room.
        *sum += u16::from(*byte) * part;
    }
}

/// How `from` rows or columns make `to`.
fn shares(from: u32, to: u32) -> Vec<Share> {
    let (from, to) = (u64::from(from), u64::from(to));
    let share = |made: u64| {
        // In parts of which one of `from` has `to`, and one of `to` has `from`.
        let (begins, ends) = (made * from, (made + 1) * from);
        let covered = begins / to..ends.div_ceil(to);
        let mut parts = Vec::new();
        let mut given = 0;
        for at in covered.clone() {
            // What is given up to here, so that nothing is lost by rounding.
            let upto = ((at + 1) * to).min(ends) - begins;
            let upto = (upto * u64::from(WHOLE) + from / 2) / from;
            parts.push(u16::try_from(upto - given).unwrap_or(0));
            given = upto;
        }
        Share {
            first: usize::try_from(covered.start).unwrap_or(usize::MAX),
            parts,
        }
    };
    (0..to).map(share).collect()
}

fn side(pixels: u32) -> usize {
    usize::try_from(pixels).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packed picture whose every pixel is what `pixel` says.
    fn picture(size: Size, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        (0..size.height)
            .flat_map(|y| (0..size.width).map(move |x| (x, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect()
    }

    #[test]
    fn a_picture_that_is_too_large_keeps_its_shape_and_gets_even_sides() {
        let most = Size::new(4_096, 4_096);

        assert_eq!(
            fitting(Size::new(5_120, 1_440), most),
            Size::new(4_096, 1_152)
        );
        assert_eq!(
            fitting(Size::new(7_680, 4_320), most),
            Size::new(4_096, 2_304)
        );
        assert_eq!(
            fitting(Size::new(1_440, 5_120), most),
            Size::new(1_152, 4_096)
        );
        // 1,166 and a half, and an odd limit.
        assert_eq!(
            fitting(Size::new(5_058, 1_440), most),
            Size::new(4_096, 1_166)
        );
        let odd = Size::new(4_095, 4_095);
        assert_eq!(
            fitting(Size::new(8_000, 8_000), odd),
            Size::new(4_094, 4_094)
        );
        // A line has a height all the same.
        assert_eq!(fitting(Size::new(8_192, 1), most), Size::new(4_096, 2));
    }

    #[test]
    fn what_a_pixel_is_made_of_adds_up_to_a_whole() {
        for (from, to) in [
            (5_120, 4_096),
            (7_680, 4_096),
            (9_000, 4_096),
            (3, 2),
            (5, 5),
        ] {
            let shares = shares(from, to);

            assert_eq!(shares.len(), side(to));
            for share in &shares {
                let whole: u32 = share.parts.iter().map(|part| u32::from(*part)).sum();
                assert_eq!(whole, WHOLE, "{from} to {to}: {share:?}");
                assert!(share.first + share.parts.len() <= side(from));
            }
        }
        // Two of three: the one in the middle is shared.
        let parts = |first, parts: [u16; 2]| Share {
            first,
            parts: parts.to_vec(),
        };
        assert_eq!(shares(3, 2), [parts(0, [171, 85]), parts(1, [85, 171])]);
    }

    #[test]
    fn every_pixel_is_the_average_of_those_it_covers() {
        let (from, to) = (Size::new(4, 4), Size::new(2, 2));
        let shrinker = Shrinker::new(from, to);
        // Lines of one pixel, which a picture made of every other would lose.
        let lines = picture(from, |x, y| {
            [
                if x % 2 == 0 { 200 } else { 100 },
                if y % 2 == 0 { 0 } else { 255 },
                7,
                9,
            ]
        });

        let made = shrinker.shrink(&lines, 16, Order::BlueFirst).unwrap();

        assert_eq!(made, [150, 128, 7, 0].repeat(4));
    }

    #[test]
    fn a_picture_with_red_first_and_room_between_its_rows_comes_out_blue_first() {
        let (from, to) = (Size::new(6, 3), Size::new(4, 2));
        let packed = picture(from, |_, _| [10, 20, 30, 0]);
        let padded: Vec<u8> = packed
            .chunks(24)
            .flat_map(|row| [row, &[0xEE; 8]].concat())
            .collect();
        let shrinker = Shrinker::new(from, to);

        // The last row has no padding.
        let made = shrinker.shrink(&padded[..padded.len() - 8], 32, Order::RedFirst);

        assert_eq!(made.unwrap(), [30, 20, 10, 0].repeat(8));
        assert_eq!(shrinker.shrink(&padded[..80], 32, Order::RedFirst), None);
    }

    #[test]
    fn the_brightest_picture_stays_as_bright_wherever_it_is_divided() {
        let (from, to) = (Size::new(101, 77), Size::new(64, 48));
        let white = picture(from, |_, _| [255; 4]);

        let made = Shrinker::new(from, to).shrink(&white, 404, Order::BlueFirst);

        assert_eq!(made.unwrap(), [255, 255, 255, 0].repeat(64 * 48));
    }
}
