//! The three ways in which Windows draws its pointer, made into pixels that
//! can be laid over a picture.
//!
//! Two of them can invert what is under the pointer, as the beam over a text
//! does. No pixel that is laid over a picture can: such a part is shown
//! black with a white edge, which is seen over anything.

use cast_frame::Size;

/// Bytes of a pixel, on both sides.
const PIXEL: u32 = 4;

/// Red, green, blue and alpha.
const CLEAR: [u8; 4] = [0; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255; 4];

/// How the bytes of a drawing are meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Two masks of a bit for each pixel, one below the other: what is under
    /// the pointer is kept where the first one says so and black elsewhere,
    /// and is then inverted where the second one says so.
    Monochrome,
    /// Blue, green, red and alpha, the colours not multiplied by alpha.
    Colour,
    /// Blue, green, red and a mask: the colour takes the place of what is
    /// under the pointer where the mask is zero, and elsewhere inverts the
    /// bits of it that the colour has.
    MaskedColour,
}

/// A pointer as Windows draws it.
#[derive(Debug, Clone)]
pub(super) struct Drawing {
    pub(super) kind: Kind,
    /// As Windows says it: in monochrome, the height is that of both masks.
    pub(super) size: Size,
    /// How many bytes apart its rows start.
    pub(super) pitch: u32,
    /// The pixel it points with, from its left and top edges.
    pub(super) hotspot: (i32, i32),
    pub(super) bytes: Vec<u8>,
}

/// What a pixel of a pointer does to what is under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dot {
    /// It covers it, as far as it is opaque.
    Covers([u8; 4]),
    Inverts,
}

impl Drawing {
    /// How large the pointer is.
    pub(super) const fn shown(&self) -> Size {
        match self.kind {
            Kind::Monochrome => Size::new(self.size.width, self.size.height / 2),
            Kind::Colour | Kind::MaskedColour => self.size,
        }
    }

    /// Its pixels, as a [`PointerShape`](cast_frame::PointerShape) of the
    /// size [`shown`](Self::shown) has them. None when its bytes are fewer
    /// than it says.
    pub(super) fn pixels(&self) -> Option<Vec<u8>> {
        let size = self.shown();
        let mut dots = Vec::new();
        // The first that is missing ends this, before a size that is wrong
        // makes it long.
        for y in 0..size.height {
            for x in 0..size.width {
                dots.push(self.dot(x, y)?);
            }
        }

        let columns = usize::try_from(size.width).ok()?;
        let pixels = dots.iter().enumerate().map(|(index, dot)| match dot {
            Dot::Inverts => BLACK,
            Dot::Covers(CLEAR) if is_beside_inverting(&dots, columns, index) => WHITE,
            Dot::Covers(pixel) => *pixel,
        });
        Some(pixels.flatten().collect())
    }

    /// What its pixel at `x` and `y` does, if there are bytes for it.
    fn dot(&self, x: u32, y: u32) -> Option<Dot> {
        if self.kind == Kind::Monochrome {
            let keeps = self.bit(x, y)?;
            let inverts = self.bit(x, y.checked_add(self.shown().height)?)?;
            return Some(match (keeps, inverts) {
                (false, false) => Dot::Covers(BLACK),
                (false, true) => Dot::Covers(WHITE),
                (true, false) => Dot::Covers(CLEAR),
                (true, true) => Dot::Inverts,
            });
        }
        let start = self.start_of(y, x.checked_mul(PIXEL)?)?;
        let &[blue, green, red, last] = self.bytes.get(start..)?.first_chunk()?;
        Some(match (self.kind, last) {
            (Kind::MaskedColour, 0) => Dot::Covers([red, green, blue, 255]),
            (Kind::MaskedColour, _) if [red, green, blue] == [0; 3] => Dot::Covers(CLEAR),
            (Kind::MaskedColour, _) => Dot::Inverts,
            (_, 0) => Dot::Covers(CLEAR),
            (_, alpha) => Dot::Covers([red, green, blue, alpha]),
        })
    }

    /// The bit at `x` in the row `y` of the masks, the first one of a byte
    /// being its highest.
    fn bit(&self, x: u32, y: u32) -> Option<bool> {
        let byte = self.bytes.get(self.start_of(y, x / 8)?)?;
        Some(byte & (0x80 >> (x % 8)) != 0)
    }

    /// Where the byte `offset` of the row `y` is. None when the row has no
    /// such byte.
    fn start_of(&self, y: u32, offset: u32) -> Option<usize> {
        if offset >= self.pitch {
            return None;
        }
        let start = u64::from(y) * u64::from(self.pitch) + u64::from(offset);
        usize::try_from(start).ok()
    }
}

/// Whether one of the eight dots around that at `index` inverts what is
/// under it, in rows of `columns`.
fn is_beside_inverting(dots: &[Dot], columns: usize, index: usize) -> bool {
    let (x, y) = (index % columns, index / columns);
    let around = |at: usize| at.saturating_sub(1)..=at + 1;
    around(y).any(|y| {
        around(x)
            .filter(|x| *x < columns)
            .any(|x| dots.get(y * columns + x) == Some(&Dot::Inverts))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];

    /// The pixels of `drawing`, one letter each: black, white, red, half a
    /// red, or nothing.
    fn picture(drawing: &Drawing) -> Vec<String> {
        let width = usize::try_from(drawing.shown().width).unwrap();
        let pixels = drawing.pixels().unwrap();
        let letters: Vec<char> = pixels
            .as_chunks()
            .0
            .iter()
            .map(|pixel| match *pixel {
                CLEAR => '.',
                BLACK => 'B',
                WHITE => 'W',
                RED => 'R',
                [255, 0, 0, 128] => 'r',
                other => panic!("{other:?}"),
            })
            .collect();
        letters.chunks(width).map(String::from_iter).collect()
    }

    /// A pointer in monochrome of as many pixels a row as `width`: the rows
    /// of its first mask and then of its second, two bytes each.
    fn monochrome(width: u32, rows: &[u16]) -> Drawing {
        Drawing {
            kind: Kind::Monochrome,
            size: Size::new(width, u32::try_from(rows.len()).unwrap()),
            pitch: 2,
            hotspot: (0, 0),
            bytes: rows.iter().flat_map(|row| row.to_be_bytes()).collect(),
        }
    }

    /// A pointer of three pixels a row with four bytes each, and four bytes
    /// more between two rows.
    fn coloured(kind: Kind, rows: &[[[u8; 4]; 3]]) -> Drawing {
        let bytes = rows
            .iter()
            .flat_map(|row| [row.as_flattened(), &[0xEE; 4]].concat())
            .collect();
        Drawing {
            kind,
            size: Size::new(3, u32::try_from(rows.len()).unwrap()),
            pitch: 16,
            hotspot: (0, 0),
            bytes,
        }
    }

    #[test]
    fn two_masks_make_black_white_and_nothing() {
        // Nine wide, so that a row goes on in its second byte.
        let arrow = monochrome(
            9,
            &[
                0b0011_1111_0000_0000,
                0b0001_1111_1000_0000,
                0b0100_0000_1000_0000,
                0b0000_0000_0000_0000,
            ],
        );

        assert_eq!(arrow.shown(), Size::new(9, 2));
        assert_eq!(picture(&arrow), ["BW......W", "BBB......"]);
    }

    #[test]
    fn what_inverts_is_black_with_a_white_edge() {
        // A beam of two pixels in height, whose masks keep all there is.
        let beam = monochrome(6, &[0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0, 0x2000, 0x2000, 0]);

        assert_eq!(picture(&beam), [".WWW..", ".WBW..", ".WBW..", ".WWW.."]);
    }

    #[test]
    fn an_edge_stays_in_its_row_and_covers_no_colour() {
        // One that inverts at the right end of the first row, and a black
        // one beside it.
        let pointer = monochrome(3, &[0b1010_0000 << 8, 0xFFFF, 0x2000, 0]);

        assert_eq!(picture(&pointer), [".BB", ".WW"]);
        // One at the left end of the last row, which in memory comes right
        // after the end of the one before.
        let pointer = monochrome(3, &[0xFFFF, 0xFFFF, 0xFFFF, 0, 0, 0x8000]);
        assert_eq!(picture(&pointer), ["...", "WW.", "BW."]);
    }

    #[test]
    fn a_pointer_in_colour_keeps_its_alpha() {
        let (red, half) = ([0, 0, 255, 255], [0, 0, 255, 128]);
        // What has no alpha is not seen, whatever its colour.
        let rows = [[red, half, [9, 9, 9, 0]], [CLEAR, CLEAR, red]];

        let pointer = coloured(Kind::Colour, &rows);

        assert_eq!(picture(&pointer), ["Rr.", "..R"]);
    }

    #[test]
    fn a_mask_says_whether_a_colour_covers_or_inverts() {
        let (red, keeps, inverts) = ([0, 0, 255, 0], [0, 0, 0, 255], [255; 4]);
        let rows = [
            [red, [0; 4], keeps],
            [keeps, keeps, keeps],
            [keeps, keeps, inverts],
        ];

        let pointer = coloured(Kind::MaskedColour, &rows);

        assert_eq!(picture(&pointer), ["RB.", ".WW", ".WB"]);
    }

    #[test]
    fn a_drawing_with_fewer_bytes_than_it_says_is_none() {
        let whole = coloured(Kind::Colour, &[[WHITE; 3]; 2]);
        let masks = monochrome(9, &[0; 4]);
        assert!(whole.pixels().is_some() && masks.pixels().is_some());
        let cut = |drawing: &Drawing, bytes: usize| {
            let mut cut = drawing.clone();
            cut.bytes.truncate(bytes);
            cut
        };
        let sized = |drawing: &Drawing, width, height, pitch| Drawing {
            size: Size::new(width, height),
            pitch,
            ..drawing.clone()
        };

        for (short, what) in [
            (cut(&whole, 27), "its last pixel is cut"),
            (cut(&masks, 7), "the last row of its second mask is cut"),
            (sized(&whole, 3, 2, 8), "its rows run into each other"),
            (sized(&masks, 9, 4, 1), "its masks run into each other"),
            (sized(&whole, u32::MAX, u32::MAX, u32::MAX), "it is huge"),
            (sized(&masks, 9, u32::MAX, 2), "its masks are huge"),
        ] {
            assert_eq!(short.pixels(), None, "{what}");
        }
        for nothing in [(0, 4), (3, 0)] {
            let nothing = sized(&whole, nothing.0, nothing.1, 16);
            assert_eq!(nothing.pixels(), Some(vec![]));
        }
    }
}
