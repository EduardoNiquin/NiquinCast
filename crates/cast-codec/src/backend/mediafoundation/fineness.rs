//! Whether a picture sent again would come out finer.

use cast_frame::Size;

use super::stream::Finished;

/// The quantizer at which a picture that does not change is fine enough: the
/// eye can tell none finer, as measured on NVENC (ADR 0021).
pub(super) const FINE: u32 = 22;

/// The pixels of a macroblock, the piece of a picture that is encoded or
/// left as it was.
const MACROBLOCK: u32 = 16 * 16;

/// Whether an encoder that made `frame`, of a picture of `size`, could make
/// the same picture finer.
///
/// Not if the frame is as fine as can be seen, by the quantizer it starts
/// with. Intel's encoder starts every frame with the same one and chooses
/// anew in each macroblock, so by that alone it would never be done. It is
/// when a frame costs less than a bit for each macroblock: it left nearly
/// all of the picture as it was. While it refines, one such frame may come
/// between others, but not two.
pub(super) fn can_be_finer(frame: &Finished, size: Size) -> bool {
    let is_coarse = frame.quantizer.is_some_and(|used| used > FINE);
    let macroblocks = u64::from(size.width) * u64::from(size.height) / u64::from(MACROBLOCK);
    let bits = u64::try_from(frame.data.len())
        .unwrap_or(u64::MAX)
        .saturating_mul(8);
    is_coarse && bits >= macroblocks
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size::new(1280, 720);

    fn frame(bytes: usize, quantizer: Option<u32>) -> Finished {
        Finished {
            data: vec![0; bytes],
            keyframe: false,
            quantizer,
        }
    }

    #[test]
    fn a_coarse_frame_can_be_finer_and_one_that_is_fine_cannot() {
        assert!(can_be_finer(&frame(10_000, Some(FINE + 1)), SIZE));
        assert!(!can_be_finer(&frame(10_000, Some(FINE)), SIZE));
        // Taken for fine: sent again without end, it would never be found
        // to be.
        assert!(!can_be_finer(&frame(10_000, None), SIZE));
    }

    #[test]
    fn an_encoder_that_always_says_the_same_is_done_when_it_says_nearly_nothing() {
        // What an Iris Xe made of a desktop at 8 Mbit/s after a scene that
        // moved, in bytes, all at a quantizer of 26 by their slices.
        let made = [
            32_040, 1_489, 4_804, 12_732, 17_728, 8_228, 17_194, 9_963, 11_504, 3_719, 1_699, 817,
            455, 265, 209, 191, 156, 155,
        ];

        let refines = made.map(|bytes| can_be_finer(&frame(bytes, Some(26)), SIZE));

        assert_eq!(refines.iter().position(|&refines| !refines), Some(13));
        assert!(refines[13..].iter().all(|&refines| !refines));
    }
}
