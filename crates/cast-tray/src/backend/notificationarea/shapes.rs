//! Texts and pictures in the shapes that Windows takes them in.

/// `text` in `N` units with a zero at the end, cut where it is too long.
pub(super) fn fitted<const N: usize>(text: &str) -> [u16; N] {
    let mut units = [0; N];
    let mut used = 0;
    for letter in text.chars() {
        // Half of a letter would be another one.
        if used + letter.len_utf16() >= N {
            break;
        }
        used += letter.encode_utf16(&mut units[used..]).len();
    }
    units
}

/// `text` for a menu, in which `&` is before the letter of a shortcut.
pub(super) fn without_shortcuts(text: &str) -> String {
    text.replace('&', "&&")
}

/// The two halves of an icon `size` pixels wide, from its `pixels` of red,
/// green, blue and how opaque each is.
pub(super) struct Halves {
    /// A bit for each pixel, set where what is below is seen.
    pub(super) mask: Vec<u8>,
    /// Blue, green, red and how opaque it is.
    pub(super) colours: Vec<u8>,
}

impl Halves {
    pub(super) fn of(mut pixels: Vec<u8>, size: u16) -> Self {
        let size = usize::from(size);
        // Each row begins at an even byte.
        let row = size.div_ceil(16) * 2;
        let mut mask = vec![0; row * size];
        for (at, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            pixel.swap(0, 2);
            if pixel[3] == 0 {
                let (x, y) = (at % size, at / size);
                mask[y * row + x / 8] |= 0x80 >> (x % 8);
            }
        }
        Self {
            mask,
            colours: pixels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_that_is_too_long_is_cut_between_letters() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();

        assert_eq!(fitted::<4>("ab")[..], [97, 98, 0, 0]);
        assert_eq!(fitted::<4>("abcd")[..3], units("abc"));
        assert_eq!(fitted::<4>("abcd")[3], 0);
        // The last letter takes two units, and only one is left.
        assert_eq!(fitted::<4>("ab\u{1f600}")[..], [97, 98, 0, 0]);
        assert_eq!(fitted::<5>("ab\u{1f600}")[..4], units("ab\u{1f600}"));
    }

    #[test]
    fn a_picture_is_split_into_what_covers_and_its_colours() {
        // 17 pixels wide, all of it seen but the last pixel of the first row
        // and the first of the second.
        let mut pixels = [1, 2, 3, 255].repeat(17 * 17);
        pixels[16 * 4 + 3] = 0;
        pixels[17 * 4 + 3] = 0;

        let Halves { mask, colours } = Halves::of(pixels, 17);

        assert_eq!(mask.len(), 4 * 17);
        assert_eq!(mask[..8], [0, 0, 0x80, 0, 0x80, 0, 0, 0]);
        assert!(mask[8..].iter().all(|&bits| bits == 0));
        assert_eq!(colours[..4], [3, 2, 1, 255]);
    }
}
