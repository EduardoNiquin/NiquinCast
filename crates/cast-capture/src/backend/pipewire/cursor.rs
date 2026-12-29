//! The pointer, which a desktop can leave out of the picture and describe
//! beside it: with every buffer it says where the pointer is, and with one
//! after each change of its looks what it looks like.
//!
//! What a desktop writes there is read as bytes, with every length checked:
//! the types PipeWire has for it lead wherever they say.

use cast_frame::{Place, PointerNews, PointerShape, Size};
use pipewire::spa;
use pipewire::spa::buffer::meta::Metadata;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::video::VideoFormat;
use pipewire::spa::pod::{ChoiceValue, Object, Property, Value};
use pipewire::spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Id, SpaTypes};

use super::picture::{self, Unusable};

/// Bytes of what is said of the pointer (`spa_meta_cursor`), and of what is
/// said of its picture after that (`spa_meta_bitmap`).
const CURSOR: usize = 7 * FIELD;
const BITMAP: usize = 5 * FIELD;
const FIELD: usize = 4;

/// Bytes of a pixel, in every layout with red, green, blue and alpha.
const PIXEL: usize = 4;

/// The most pixels a side has of the picture of a pointer that is read.
/// `KWin` keeps to it, and lends exactly the room for that.
const MOST_SIDE: usize = 256;

/// The room for such a picture and all that is said of it.
const ROOM: usize = CURSOR + BITMAP + MOST_SIDE * MOST_SIDE * PIXEL;

/// The most room a desktop may lend: that for four times the side.
const MOST_ROOM: usize = CURSOR + BITMAP + 16 * MOST_SIDE * MOST_SIDE * PIXEL;

/// What a buffer says of the pointer, or the part of it that is read.
#[repr(transparent)]
pub(super) struct Said([u8; ROOM]);

impl Metadata for Said {
    const META_TYPE: u32 = spa::sys::SPA_META_Cursor;
}

/// What this side tells the desktop to have the pointer described in each
/// buffer.
pub(super) fn asked_for() -> Result<Vec<u8>, Unusable> {
    let bytes = |room: usize| i32::try_from(room).unwrap_or(i32::MAX);
    let room = Choice(
        ChoiceFlags::empty(),
        ChoiceEnum::Range {
            default: bytes(ROOM),
            min: bytes(ROOM),
            max: bytes(MOST_ROOM),
        },
    );
    picture::written(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(
                spa::sys::SPA_PARAM_META_type,
                Value::Id(Id(spa::sys::SPA_META_Cursor)),
            ),
            Property::new(
                spa::sys::SPA_PARAM_META_size,
                Value::Choice(ChoiceValue::Int(room)),
            ),
        ],
    })
}

/// The pointer of a desktop, as far as its buffers have told.
#[derive(Debug, Default)]
pub(super) struct Cursor {
    /// How it looks when it is to be seen. None for one that is blank, or
    /// that nothing was said of yet.
    shape: Option<PointerShape>,
    /// What was last made known of its look and, while it is to be seen, of
    /// its place.
    look: Option<PointerNews>,
    place: Option<Place>,
}

impl Cursor {
    /// Learns from what a buffer with a picture of `size` says, and returns
    /// what is new.
    pub(super) fn learn(&mut self, said: &Said, size: Size) -> Vec<PointerNews> {
        self.learn_from(&said.0, size)
    }

    fn learn_from(&mut self, said: &[u8], size: Size) -> Vec<PointerNews> {
        let Some(described) = Described::by(said) else {
            return Vec::new();
        };
        match described.bitmap(said) {
            Bitmap::AsBefore => {}
            Bitmap::New(shape) => {
                tracing::debug!(
                    size = ?shape.as_ref().map(PointerShape::size),
                    hotspot = ?shape.as_ref().map(PointerShape::hotspot),
                    "the pointer changed its look"
                );
                self.shape = shape;
            }
            Bitmap::Unreadable => {
                tracing::debug!(?described, "the look of the pointer cannot be read");
            }
        }

        let seen = self.shape.as_ref().filter(|_| described.is_there);
        let is_seen = seen.is_some();
        let look = seen.map_or(PointerNews::Unseen, |shape| {
            PointerNews::Looks(shape.clone())
        });
        let look = (self.look.as_ref() != Some(&look)).then_some(look);
        if let Some(look) = &look {
            self.look = Some(look.clone());
        }

        let (x, y) = described.position;
        let place = Place::nearest(x.into(), y.into(), size).filter(|_| is_seen);
        let is_new = place != self.place;
        self.place = place;
        let place = place.filter(|_| is_new).map(PointerNews::At);
        look.into_iter().chain(place).collect()
    }
}

/// What is said of the pointer before its picture.
#[derive(Debug)]
struct Described {
    /// Whether it is over the picture and to be seen. `KWin` says the same
    /// of a pointer that a program has hidden and of one on another display.
    is_there: bool,
    position: (i32, i32),
    hotspot: (i32, i32),
    /// Where its picture is described, from the start of this, or nothing
    /// when it looks as it did before.
    bitmap: u32,
}

/// What a buffer says of how the pointer looks.
enum Bitmap {
    AsBefore,
    /// It looks different, or it is blank.
    New(Option<PointerShape>),
    /// It says so in a way that is not known here.
    Unreadable,
}

impl Described {
    fn by(said: &[u8]) -> Option<Self> {
        let [id, _flags, x, y, right, down, bitmap] = fields(said, 0)?;
        let signed = u32::cast_signed;
        Some(Self {
            is_there: id != 0,
            position: (signed(x), signed(y)),
            hotspot: (signed(right), signed(down)),
            bitmap,
        })
    }

    fn bitmap(&self, said: &[u8]) -> Bitmap {
        if !self.is_there || self.bitmap == 0 {
            return Bitmap::AsBefore;
        }
        self.pixels(said)
            .map_or(Bitmap::Unreadable, |(size, pixels)| {
                if pixels
                    .as_chunks::<PIXEL>()
                    .0
                    .iter()
                    .all(|pixel| pixel[3] == 0)
                {
                    return Bitmap::New(None);
                }
                let inside = |at: i32, side: u32| u32::try_from(at).unwrap_or(0).min(side - 1);
                let hotspot = (
                    inside(self.hotspot.0, size.width),
                    inside(self.hotspot.1, size.height),
                );
                PointerShape::shrunk(size, hotspot, pixels)
                    .map_or(Bitmap::Unreadable, |shape| Bitmap::New(Some(shape)))
            })
    }

    /// The pixels of the picture, their colours not multiplied by alpha any
    /// more. None when it reaches outside of what the desktop lent, or is in
    /// a layout that is not known here.
    fn pixels(&self, said: &[u8]) -> Option<(Size, Vec<u8>)> {
        let start = usize::try_from(self.bitmap).ok()?;
        let [format, width, height, stride, offset] = fields(said, start)?;
        let size = Size::new(width, height);
        if size.is_empty() {
            return Some((size, Vec::new()));
        }
        // The one a desktop was seen to use.
        if format != VideoFormat::RGBA.as_raw() {
            return None;
        }
        let row = usize::try_from(width).ok()?.checked_mul(PIXEL)?;
        let stride = usize::try_from(stride)
            .ok()
            .filter(|&stride| stride >= row)?;
        let bitmap = said.get(start.checked_add(usize::try_from(offset).ok()?)?..)?;

        let mut pixels = Vec::new();
        for y in 0..usize::try_from(height).ok()? {
            let start = y.checked_mul(stride)?;
            let row = bitmap.get(start..start.checked_add(row)?)?;
            pixels.extend(row.as_chunks().0.iter().flat_map(|&pixel| straight(pixel)));
        }
        Some((size, pixels))
    }
}

/// The `N` numbers at `start` of `said`, if it is that long.
fn fields<const N: usize>(said: &[u8], start: usize) -> Option<[u32; N]> {
    let bytes = said.get(start..start.checked_add(N * FIELD)?)?;
    let (fields, _) = bytes.as_chunks::<FIELD>();
    let mut numbers = [0; N];
    for (number, field) in numbers.iter_mut().zip(fields) {
        *number = u32::from_ne_bytes(*field);
    }
    Some(numbers)
}

/// `pixel`, whose colours are multiplied by its alpha, as one whose colours
/// are not.
fn straight([red, green, blue, alpha]: [u8; 4]) -> [u8; 4] {
    let divided = |colour: u8| {
        let whole = u16::from(colour) * 255 + u16::from(alpha) / 2;
        let divided = whole.checked_div(u16::from(alpha)).unwrap_or(0);
        u8::try_from(divided).unwrap_or(u8::MAX)
    };
    [divided(red), divided(green), divided(blue), alpha]
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: Size = Size::new(200, 100);
    /// Half-opaque red, multiplied by its alpha as a desktop writes it, and
    /// as it is meant.
    const WRITTEN: [u8; 4] = [128, 0, 0, 128];
    const MEANT: [u8; 4] = [255, 0, 0, 128];

    /// What a buffer says of a pointer: the fields of `spa_meta_cursor`
    /// after its flags.
    fn said(id: u32, position: (i32, i32), hotspot: (i32, i32), bitmap: u32) -> Vec<u8> {
        let signed = i32::cast_unsigned;
        let fields = [
            id,
            0,
            signed(position.0),
            signed(position.1),
            signed(hotspot.0),
            signed(hotspot.1),
            bitmap,
        ];
        fields.map(u32::to_ne_bytes).concat()
    }

    /// The same with a picture of `size`, all of it `pixel`, its rows four
    /// bytes further apart than they are long.
    fn said_with(size: Size, hotspot: (i32, i32), pixel: [u8; 4]) -> Vec<u8> {
        let stride = size.width * 4 + 4;
        let bitmap = [
            VideoFormat::RGBA.as_raw(),
            size.width,
            size.height,
            stride,
            20,
        ];
        let width = usize::try_from(size.width).unwrap();
        let row = [pixel.repeat(width), vec![0xEE; 4]].concat();
        [
            said(1, (50, 40), hotspot, 28),
            bitmap.map(u32::to_ne_bytes).concat(),
            row.repeat(usize::try_from(size.height).unwrap()),
        ]
        .concat()
    }

    fn at(x: f64, y: f64) -> PointerNews {
        PointerNews::At(Place::at(x, y, PICTURE).unwrap())
    }

    /// Which of `news` there are, without what they say.
    fn kinds(news: &[PointerNews]) -> Vec<&'static str> {
        news.iter()
            .map(|news| match news {
                PointerNews::Unseen => "unseen",
                PointerNews::Held => "held",
                PointerNews::Looks(_) => "looks",
                PointerNews::At(_) => "at",
                PointerNews::Following => "following",
            })
            .collect()
    }

    #[test]
    fn a_pointer_is_told_with_the_colours_it_is_meant_to_have() {
        let mut cursor = Cursor::default();
        let size = Size::new(2, 3);

        let news = cursor.learn_from(&said_with(size, (1, 2), WRITTEN), PICTURE);

        let shape = PointerShape::new(size, (1, 2), MEANT.repeat(6)).unwrap();
        assert_eq!(news, [PointerNews::Looks(shape), at(50.0, 40.0)]);
    }

    #[test]
    fn only_what_is_new_is_told() {
        let mut cursor = Cursor::default();
        let looks = said_with(Size::new(2, 2), (0, 0), WRITTEN);
        cursor.learn_from(&looks, PICTURE);

        // A picture that changed, and the pointer has not.
        assert_eq!(
            cursor.learn_from(&said(1, (50, 40), (0, 0), 0), PICTURE),
            []
        );
        assert_eq!(cursor.learn_from(&looks, PICTURE), []);
        let moved = said(1, (51, 40), (0, 0), 0);
        assert_eq!(cursor.learn_from(&moved, PICTURE), [at(51.0, 40.0)]);
    }

    #[test]
    fn a_pointer_that_is_gone_and_back_looks_as_it_did_without_being_told_so() {
        let mut cursor = Cursor::default();
        cursor.learn_from(&said_with(Size::new(2, 2), (0, 0), WRITTEN), PICTURE);

        // What is said besides then means nothing.
        let gone = said(0, (0, 0), (0, 0), 0);
        assert_eq!(cursor.learn_from(&gone, PICTURE), [PointerNews::Unseen]);
        assert_eq!(cursor.learn_from(&gone, PICTURE), []);
        // Where it was before, too: nobody was told that it stayed there.
        let back = cursor.learn_from(&said(1, (50, 40), (0, 0), 0), PICTURE);

        assert_eq!(kinds(&back), ["looks", "at"]);
    }

    #[test]
    fn a_blank_pointer_is_one_that_is_not_seen() {
        for blank in [
            said_with(Size::new(4, 4), (0, 0), [0; 4]),
            said_with(Size::new(0, 0), (0, 0), [0; 4]),
        ] {
            let mut cursor = Cursor::default();
            cursor.learn_from(&said_with(Size::new(2, 2), (0, 0), WRITTEN), PICTURE);

            let news = cursor.learn_from(&blank, PICTURE);
            let moved = cursor.learn_from(&said(1, (51, 40), (0, 0), 0), PICTURE);

            assert_eq!(news, [PointerNews::Unseen]);
            assert_eq!(moved, []);
        }
    }

    #[test]
    fn a_pointer_that_reaches_past_an_edge_is_at_that_edge() {
        let mut cursor = Cursor::default();
        cursor.learn_from(&said_with(Size::new(2, 2), (0, 0), WRITTEN), PICTURE);

        let news = cursor.learn_from(&said(1, (-3, 100), (0, 0), 0), PICTURE);

        assert_eq!(news, [at(0.0, 99.0)]);
    }

    #[test]
    fn a_pointer_larger_than_a_shape_is_shrunk_and_points_with_a_part_of_itself() {
        let mut cursor = Cursor::default();
        let size = Size::new(256, 256);

        let news = cursor.learn_from(&said_with(size, (300, -1), WRITTEN), PICTURE);

        let Some(PointerNews::Looks(shape)) = news.first() else {
            panic!("got {news:?}");
        };
        assert_eq!(shape.size(), Size::new(128, 128));
        assert_eq!(shape.hotspot(), (127, 0));
        assert_eq!(shape.pixels()[..4], MEANT);
    }

    #[test]
    fn a_picture_that_reaches_outside_of_what_was_lent_is_not_read() {
        let whole = said_with(Size::new(2, 2), (0, 0), WRITTEN);
        let with = |field: usize, value: u32| {
            let mut said = whole.clone();
            said[field * 4..][..4].copy_from_slice(&value.to_ne_bytes());
            said
        };

        // Where the picture is described, its width, its height, how far
        // apart its rows are, and where its pixels are.
        for (field, value) in [
            (6, u32::MAX),
            (6, 1_000),
            (8, u32::MAX),
            (9, 1_000),
            (10, u32::MAX),
            (10, 4),
            (11, u32::MAX),
            (11, 500),
            // Another layout.
            (7, VideoFormat::BGRx.as_raw()),
        ] {
            let mut cursor = Cursor::default();

            let news = cursor.learn_from(&with(field, value), PICTURE);

            assert_eq!(kinds(&news), ["unseen"], "{field} is {value}");
        }
        assert_eq!(Cursor::default().learn_from(&whole[..27], PICTURE), []);
    }

    #[test]
    fn the_desktop_is_asked_for_room_for_the_largest_pointer_that_is_read() {
        // What KWin offers, by its source: `CURSOR_META_SIZE(256, 256)`.
        const KWIN: i32 = 28 + 20 + 256 * 256 * 4;
        let asked = asked_for().unwrap();

        let (_, value) =
            pipewire::spa::pod::deserialize::PodDeserializer::deserialize_any_from(&asked).unwrap();

        let Value::Object(asked) = value else {
            panic!("not an object: {value:?}");
        };
        assert_eq!(std::mem::size_of::<Said>(), usize::try_from(KWIN).unwrap());
        let room = asked
            .properties
            .iter()
            .find(|property| property.key == spa::sys::SPA_PARAM_META_size)
            .map(|property| &property.value);
        assert!(
            matches!(
                room,
                Some(Value::Choice(ChoiceValue::Int(Choice(
                    _,
                    ChoiceEnum::Range { min: KWIN, .. }
                ))))
            ),
            "got {room:?}"
        );
    }
}
