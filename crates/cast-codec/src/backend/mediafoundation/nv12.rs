//! A screen in memory turned into what encoders take: NV12, brightness for
//! every pixel and then colour for every square of two by two, blue and red
//! difference side by side.
//!
//! In the colours of BT.601 and in limited range, as every stream of this
//! project (`docs/protocol.md`).

use cast_frame::{CpuBuffer, Size};

/// Bytes a picture of `size` takes, or none when encoders take no picture
/// of that size: when its width or height is odd, or it does not fit in
/// what they count with.
pub(super) fn len_of(size: Size) -> Option<u32> {
    let is_even = size.width.is_multiple_of(2) && size.height.is_multiple_of(2);
    let luma = size.width.checked_mul(size.height)?;
    is_even.then(|| luma.checked_add(luma / 2)).flatten()
}

/// Writes the picture of `size` that `pixels` hold to `out`, which is
/// [`len_of`] bytes long, its rows without padding between them.
pub(super) fn convert(pixels: &CpuBuffer, size: Size, out: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        #[allow(
            unsafe_code,
            reason = "compiled for instructions not every processor has"
        )]
        // SAFETY: this processor has them, as was just asked.
        unsafe {
            convert_by_wide_registers(pixels, size, out);
        };
        return;
    }
    convert_rows(pixels, size, out);
}

/// [`convert_rows`], compiled for registers twice as wide as every
/// processor has: less than half the time.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn convert_by_wide_registers(pixels: &CpuBuffer, size: Size, out: &mut [u8]) {
    convert_rows(pixels, size, out);
}

#[expect(
    clippy::inline_always,
    reason = "compiled for the instructions of whoever calls it"
)]
#[inline(always)]
fn convert_rows(pixels: &CpuBuffer, size: Size, out: &mut [u8]) {
    let columns = |count: u32| usize::try_from(count).unwrap_or(usize::MAX);
    let (width, height) = (columns(size.width), columns(size.height));
    let (luma, chroma) = out.split_at_mut(width.saturating_mul(height).min(out.len()));
    let mut rows = pixels.rows().map(|row| row.as_chunks::<4>().0);
    let pairs = luma
        .chunks_exact_mut(width.saturating_mul(2))
        .zip(chroma.chunks_exact_mut(width));
    for (luma, chroma) in pairs {
        let (Some(upper), Some(lower)) = (rows.next(), rows.next()) else {
            return;
        };
        let (upper_luma, lower_luma) = luma.split_at_mut(width);
        write_luma(upper, upper_luma);
        write_luma(lower, lower_luma);
        write_chroma(upper, lower, chroma);
    }
}

#[expect(
    clippy::inline_always,
    reason = "compiled for the instructions of whoever calls it"
)]
#[inline(always)]
fn write_luma(row: &[[u8; 4]], out: &mut [u8]) {
    for (out, &[blue, green, red, _]) in out.iter_mut().zip(row) {
        // In 32768ths, from 16 to 235, rounded.
        let weighted = 8_414 * u32::from(red)
            + 16_519 * u32::from(green)
            + 3_208 * u32::from(blue)
            + (16 << 15)
            + (1 << 14);
        *out = (weighted >> 15).to_le_bytes()[0];
    }
}

/// Writes the colour of two rows: that of each square of four pixels, the
/// mean of theirs.
///
/// A pixel is taken as one number, blue and red in halves of it, because the
/// compiler makes wide instructions of that and not of its four bytes.
#[expect(
    clippy::inline_always,
    reason = "compiled for the instructions of whoever calls it"
)]
#[inline(always)]
fn write_chroma(upper: &[[u8; 4]], lower: &[[u8; 4]], out: &mut [u8]) {
    let squares = upper
        .as_chunks::<2>()
        .0
        .iter()
        .zip(lower.as_chunks::<2>().0);
    for (out, (upper, lower)) in out.as_chunks_mut::<2>().0.iter_mut().zip(squares) {
        let pixels = [upper[0], upper[1], lower[0], lower[1]].map(u32::from_le_bytes);
        let blue_and_red: u32 = pixels.iter().map(|pixel| pixel & 0x00FF_00FF).sum();
        let green: u32 = pixels.iter().map(|pixel| (pixel >> 8) & 0xFF).sum();
        let (blue, green, red) = (
            (blue_and_red & 0xFFFF).cast_signed(),
            green.cast_signed(),
            (blue_and_red >> 16).cast_signed(),
        );
        // The weights are in 256ths and the sums of four, which makes
        // 1024ths; 128 is the middle.
        let within = |weighted: i32| (((weighted + 512) >> 10) + 128).to_le_bytes()[0];
        *out = [
            within(112 * blue - 74 * green - 38 * red),
            within(112 * red - 94 * green - 18 * blue),
        ];
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use cast_frame::{Frame, FrameBuffer, PixelFormat};

    use super::*;

    /// The picture of `size` whose rows, `stride` bytes apart, are `data`,
    /// as NV12.
    fn converted(size: Size, stride: usize, data: Vec<u8>) -> Vec<u8> {
        let frame =
            Frame::from_cpu(size, PixelFormat::Bgrx8, stride, data, Duration::ZERO).unwrap();
        let FrameBuffer::Cpu(pixels) = frame.buffer() else {
            unreachable!("made of packed pixels");
        };
        let mut out = vec![0; usize::try_from(len_of(size).unwrap()).unwrap()];
        convert(pixels, size, &mut out);
        out
    }

    #[test]
    fn colours_are_those_of_bt_601_in_limited_range() {
        // Blue, green, red, white, black: brightness, blue and red
        // difference, as the streams kept for the tests of decoders have
        // them.
        let known = [
            ([255, 0, 0, 0], [41, 240, 110]),
            ([0, 255, 0, 0], [145, 54, 34]),
            ([0, 0, 255, 0], [81, 90, 240]),
            ([255, 255, 255, 0], [235, 128, 128]),
            ([0, 0, 0, 0], [16, 128, 128]),
        ];
        for (pixel, [luma, blue, red]) in known {
            let made = converted(Size::new(2, 2), 8, pixel.repeat(4));

            assert_eq!(made, [luma, luma, luma, luma, blue, red], "{pixel:?}");
        }
    }

    #[test]
    fn the_byte_that_means_nothing_and_the_padding_are_not_read() {
        // Two rows of two white pixels, eight bytes of padding after each.
        let row = [
            [255, 255, 255, 7],
            [255, 255, 255, 9],
            [1, 2, 3, 4],
            [5, 6, 7, 8],
        ]
        .concat();

        let made = converted(Size::new(2, 2), 16, row.repeat(2));

        assert_eq!(made, [235, 235, 235, 235, 128, 128]);
    }

    #[test]
    fn rows_come_first_and_the_colour_of_each_square_after_them() {
        const BLACK: [u8; 4] = [0; 4];
        const WHITE: [u8; 4] = [255; 4];
        const BLUE: [u8; 4] = [255, 0, 0, 0];
        // Four by four: a row of white, then black, and blue at the bottom
        // right.
        let rows = [
            [WHITE, WHITE, WHITE, WHITE],
            [BLACK, BLACK, BLACK, BLACK],
            [BLACK, BLACK, BLUE, BLUE],
            [BLACK, BLACK, BLUE, BLUE],
        ];

        let made = converted(Size::new(4, 4), 16, rows.concat().concat());

        assert_eq!(made[..4], [235; 4]);
        assert_eq!(made[4..8], [16; 4]);
        assert_eq!(made[8..12], [16, 16, 41, 41]);
        assert_eq!(made[16..20], [128; 4]);
        assert_eq!(made[20..], [128, 128, 240, 110]);
    }

    #[test]
    fn the_colour_of_a_square_is_that_of_all_its_pixels() {
        const BLUE: [u8; 4] = [255, 0, 0, 0];
        for place in 0..4 {
            let mut square = [[0; 4]; 4];
            square[place] = BLUE;

            let made = converted(Size::new(2, 2), 8, square.concat());

            // A quarter of the way from no colour to that of blue.
            assert_eq!(made[4..], [156, 124], "blue at {place}");
        }
    }

    #[test]
    fn every_processor_writes_the_same() {
        // Wide enough for the widest registers, and for what is left over.
        let size = Size::new(70, 6);
        let data: Vec<u8> = (0..70 * 6 * 4_u32)
            .map(|index| (index * 97 + index / 7).to_le_bytes()[0])
            .collect();
        let frame =
            Frame::from_cpu(size, PixelFormat::Bgrx8, 70 * 4, data, Duration::ZERO).unwrap();
        let FrameBuffer::Cpu(pixels) = frame.buffer() else {
            unreachable!("made of packed pixels");
        };
        let mut plain = vec![0; usize::try_from(len_of(size).unwrap()).unwrap()];
        let mut chosen = plain.clone();

        convert_rows(pixels, size, &mut plain);
        convert(pixels, size, &mut chosen);

        assert_eq!(plain, chosen);
    }

    #[test]
    fn encoders_take_no_picture_of_odd_or_endless_size() {
        assert_eq!(len_of(Size::new(1920, 1080)), Some(3_110_400));
        assert_eq!(len_of(Size::new(1919, 1080)), None);
        assert_eq!(len_of(Size::new(1920, 1079)), None);
        // More pixels than are counted, and more with their colours alone.
        assert_eq!(len_of(Size::new(65_536, 65_536)), None);
        assert_eq!(len_of(Size::new(60_000, 60_000)), None);
    }
}
