//! What a PipeWire buffer holds, and how it becomes a frame.

use std::time::Duration;

use cast_frame::{Frame, FrameError, PixelFormat, Size};
use pipewire::spa::buffer::DataType;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::param::format_utils::parse_format;
use pipewire::spa::param::video::{VideoFormat, VideoInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{self, ChoiceValue, Object, Property, Value};
use pipewire::spa::sys::SPA_PARAM_BUFFERS_dataType;
use pipewire::spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle, SpaTypes};

use crate::backend::SCREEN_FRAME_RATE;

/// The pixel layouts a desktop is asked for, the most wanted first, with
/// the name each has here. Both are what a desktop draws its screen in, so
/// no pixel has to be converted on the way.
const LAYOUTS: [(VideoFormat, PixelFormat); 2] = [
    (VideoFormat::BGRx, PixelFormat::Bgrx8),
    (VideoFormat::BGRA, PixelFormat::Bgra8),
];

/// Why something a stream says or sends cannot be used.
#[derive(Debug, thiserror::Error)]
pub(super) enum Unusable {
    /// The stream described itself in a way that could not be read.
    #[error("the stream describes its format in a way that cannot be read: {0}")]
    Unreadable(String),
    /// The stream carries something else than raw video.
    #[error("the stream carries {0}, not raw video")]
    NotRawVideo(String),
    /// The desktop settled on a pixel layout that was not among the offer.
    #[error("the desktop chose the pixel layout {0}, which was not offered")]
    NotOffered(String),
    /// A buffer says its picture lies outside the memory it came with.
    #[error("a buffer holds less than the picture it announces")]
    Outside,
    /// A buffer stores its rows from the bottom up.
    #[error("a buffer stores its rows upside down")]
    UpsideDown,
    /// A buffer came in memory this process cannot read.
    #[error("a buffer came in memory that cannot be read")]
    NotMapped,
    /// What a buffer holds does not make a frame of the announced layout.
    #[error("a buffer does not hold a picture of the announced layout")]
    Frame(#[from] FrameError),
    /// A description for the desktop could not be written.
    #[error("a description for the desktop could not be written: {0}")]
    Unwritable(String),
}

/// The size and pixel layout of the pictures of a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Layout {
    pub(super) size: Size,
    pub(super) format: PixelFormat,
}

/// The part of a buffer that holds a picture, as PipeWire describes it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Chunk {
    /// Bytes of the buffer before the picture.
    pub(super) offset: u32,
    /// Bytes of the picture.
    pub(super) size: u32,
    /// Bytes from the start of a row to the start of the next. PipeWire
    /// counts it with a sign.
    pub(super) stride: i32,
}

/// What this side tells the desktop it can take: raw video in one of
/// [`LAYOUTS`], of any size, and no more than [`SCREEN_FRAME_RATE`] pictures
/// a second.
///
/// A desktop sends a picture when its screen changes, and says so with a
/// rate of nothing. How often at most is a property of its own, which the
/// desktop keeps to: a screen that refreshes faster is otherwise followed
/// at its own rate, and every picture beyond what the encoder was told of
/// costs a copy and the bits of a frame.
pub(super) fn offer() -> Result<Vec<u8>, Unusable> {
    let [(preferred, _), ..] = LAYOUTS;
    let layouts = Choice(
        ChoiceFlags::empty(),
        ChoiceEnum::Enum {
            default: Id(preferred.as_raw()),
            alternatives: LAYOUTS
                .iter()
                .map(|(layout, _)| Id(layout.as_raw()))
                .collect(),
        },
    );
    let any_size = pod::property!(
        FormatProperties::VideoSize,
        Choice,
        Range,
        Rectangle,
        Rectangle {
            width: 1920,
            height: 1080
        },
        Rectangle {
            width: 1,
            height: 1
        },
        Rectangle {
            width: 16384,
            height: 16384
        }
    );
    let any_rate = pod::property!(
        FormatProperties::VideoFramerate,
        Choice,
        Range,
        Fraction,
        Fraction {
            num: SCREEN_FRAME_RATE.get(),
            denom: 1
        },
        Fraction { num: 0, denom: 1 },
        Fraction {
            num: 1000,
            denom: 1
        }
    );
    let at_most = Fraction {
        num: SCREEN_FRAME_RATE.get(),
        denom: 1,
    };
    let no_faster = pod::property!(
        FormatProperties::VideoMaxFramerate,
        Choice,
        Range,
        Fraction,
        at_most,
        Fraction { num: 0, denom: 1 },
        at_most
    );
    let offer = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        Property::new(
            FormatProperties::VideoFormat.as_raw(),
            Value::Choice(ChoiceValue::Id(layouts))
        ),
        any_size,
        any_rate,
        no_faster,
    );
    written(offer)
}

/// What this side tells the desktop about the buffers it can read: memory
/// of this process or memory that can be mapped into it, and not buffers of
/// the graphics card.
pub(super) fn readable_buffers() -> Result<Vec<u8>, Unusable> {
    let readable = (1 << DataType::MemPtr.as_raw()) | (1 << DataType::MemFd.as_raw());
    let kinds = Choice(
        ChoiceFlags::empty(),
        ChoiceEnum::Flags {
            default: readable,
            flags: vec![readable],
        },
    );
    written(Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ParamType::Buffers.as_raw(),
        properties: vec![Property::new(
            SPA_PARAM_BUFFERS_dataType,
            Value::Choice(ChoiceValue::Int(kinds)),
        )],
    })
}

/// The bytes PipeWire reads `description` from.
fn written(description: Object) -> Result<Vec<u8>, Unusable> {
    let bytes = std::io::Cursor::new(Vec::new());
    let (bytes, _) = PodSerializer::serialize(bytes, &Value::Object(description))
        .map_err(|error| Unusable::Unwritable(error.to_string()))?;
    Ok(bytes.into_inner())
}

/// What a stream announces with `format`: the layout of its pictures, and
/// how many of them it sends a second at most.
///
/// # Errors
///
/// Says why when the stream announces anything but one of [`LAYOUTS`].
pub(super) fn announced(format: &pod::Pod) -> Result<(Layout, Fraction), Unusable> {
    let (media, kind) =
        parse_format(format).map_err(|error| Unusable::Unreadable(error.to_string()))?;
    if media != MediaType::Video || kind != MediaSubtype::Raw {
        return Err(Unusable::NotRawVideo(format!("{media:?} {kind:?}")));
    }

    let mut video = VideoInfoRaw::new();
    video
        .parse(format)
        .map_err(|error| Unusable::Unreadable(error.to_string()))?;
    Ok((layout(video.format(), video.size())?, video.max_framerate()))
}

fn layout(format: VideoFormat, size: Rectangle) -> Result<Layout, Unusable> {
    let (_, format) = LAYOUTS
        .into_iter()
        .find(|(theirs, _)| *theirs == format)
        .ok_or_else(|| Unusable::NotOffered(format!("{format:?}")))?;
    Ok(Layout {
        size: Size::new(size.width, size.height),
        format,
    })
}

/// Copies the picture that `chunk` describes out of `memory`, which
/// PipeWire lends only for a moment, into a frame laid out as `layout`
/// says. Nothing is copied unless the whole picture is there.
///
/// # Errors
///
/// Says why when the chunk does not describe a picture of that layout
/// inside the memory.
pub(super) fn frame(
    layout: Layout,
    chunk: Chunk,
    memory: &[u8],
    pts: Duration,
) -> Result<Frame, Unusable> {
    let offset = usize::try_from(chunk.offset).map_err(|_| Unusable::Outside)?;
    let size = usize::try_from(chunk.size).map_err(|_| Unusable::Outside)?;
    // A negative stride would mean rows stored from the bottom up, which no
    // desktop does with its screen.
    let stride = usize::try_from(chunk.stride).map_err(|_| Unusable::UpsideDown)?;

    let chunk = memory
        .get(offset..)
        .and_then(|rest| rest.get(..size))
        .ok_or(Unusable::Outside)?;
    let needed = Frame::len_with_stride(layout.size, layout.format, stride)?;
    let picture = chunk.get(..needed).ok_or(FrameError::BufferTooSmall {
        actual: chunk.len(),
        required: needed,
    })?;
    Ok(Frame::from_cpu(
        layout.size,
        layout.format,
        stride,
        picture.to_vec(),
        pts,
    )?)
}

#[cfg(test)]
mod tests {
    use cast_frame::FrameBuffer;
    use pipewire::spa::pod::Pod;
    use pipewire::spa::pod::deserialize::PodDeserializer;

    use super::*;

    const PTS: Duration = Duration::from_millis(40);
    const TWO_BY_TWO: Layout = Layout {
        size: Size::new(2, 2),
        format: PixelFormat::Bgrx8,
    };

    /// Two rows of two pixels, twelve bytes apart, after three bytes that
    /// are not part of the picture and before two more.
    fn memory() -> Vec<u8> {
        let mut memory = vec![0xAA; 3];
        memory.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 0xEE, 0xEE, 0xEE, 0xEE]);
        memory.extend_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16, 0xEE, 0xEE, 0xEE, 0xEE]);
        memory.extend_from_slice(&[0xBB; 2]);
        memory
    }

    const CHUNK: Chunk = Chunk {
        offset: 3,
        size: 24,
        stride: 12,
    };

    #[test]
    fn a_picture_is_copied_from_where_its_chunk_says() {
        let frame = frame(TWO_BY_TWO, CHUNK, &memory(), PTS).unwrap();

        assert_eq!(frame.size(), TWO_BY_TWO.size);

        assert_eq!(frame.pts(), PTS);
        let FrameBuffer::Cpu(pixels) = frame.buffer() else {
            panic!("a screen was captured as something other than packed pixels");
        };
        assert_eq!(pixels.format(), PixelFormat::Bgrx8);
        let rows: Vec<&[u8]> = pixels.rows().collect();
        assert_eq!(
            rows,
            [[1, 2, 3, 4, 5, 6, 7, 8], [9, 10, 11, 12, 13, 14, 15, 16]]
        );
    }

    #[test]
    fn a_chunk_that_reaches_outside_its_buffer_is_refused() {
        let beyond_the_end = Chunk { size: 27, ..CHUNK };
        let starts_after_the_end = Chunk {
            offset: 100,
            ..CHUNK
        };

        for chunk in [beyond_the_end, starts_after_the_end] {
            let refused = frame(TWO_BY_TWO, chunk, &memory(), PTS).unwrap_err();

            assert!(
                matches!(refused, Unusable::Outside),
                "{chunk:?} gave {refused:?}"
            );
        }
    }

    #[test]
    fn a_chunk_too_small_for_the_picture_is_refused() {
        // One row and a half.
        let short = Chunk { size: 16, ..CHUNK };

        let refused = frame(TWO_BY_TWO, short, &memory(), PTS).unwrap_err();

        assert!(
            matches!(
                refused,
                Unusable::Frame(FrameError::BufferTooSmall {
                    actual: 16,
                    required: 20
                })
            ),
            "got {refused:?}"
        );
    }

    #[test]
    fn rows_stored_upside_down_are_refused() {
        let upside_down = Chunk {
            stride: -12,
            ..CHUNK
        };

        let refused = frame(TWO_BY_TWO, upside_down, &memory(), PTS).unwrap_err();

        assert!(matches!(refused, Unusable::UpsideDown), "got {refused:?}");
    }

    #[test]
    fn each_layout_of_the_desktop_has_its_name_here() {
        let size = Rectangle {
            width: 1920,
            height: 1080,
        };

        // Spelled out, not read from the table: a pixel with the wrong name
        // shows the wrong colors, or takes its padding for transparency.
        for (theirs, ours) in [
            (VideoFormat::BGRx, PixelFormat::Bgrx8),
            (VideoFormat::BGRA, PixelFormat::Bgra8),
        ] {
            let layout = layout(theirs, size).unwrap();

            assert_eq!(layout.format, ours, "{theirs:?}");
            assert_eq!(layout.size, Size::new(1920, 1080));
        }
    }

    #[test]
    fn a_layout_that_was_not_offered_is_refused() {
        let size = Rectangle {
            width: 1,
            height: 1,
        };

        let refused = layout(VideoFormat::NV12, size).unwrap_err();

        assert!(
            matches!(refused, Unusable::NotOffered(_)),
            "got {refused:?}"
        );
    }

    /// The value that `description` gives to the property `key`.
    fn property(description: &[u8], key: u32) -> Value {
        let (_, value) = PodDeserializer::deserialize_any_from(description).unwrap();
        let Value::Object(object) = value else {
            panic!("not an object: {value:?}");
        };
        let property = object.properties.into_iter().find(|p| p.key == key);
        property.expect("the property is missing").value
    }

    #[test]
    fn the_offer_is_a_description_pipewire_can_read() {
        let offer = offer().unwrap();

        let described = Pod::from_bytes(&offer).expect("the offer is not a pod");

        // What is offered is a choice among formats, which reads as raw
        // video like the one format a stream then settles on.
        let (media, kind) = parse_format(described).unwrap();
        assert_eq!((media, kind), (MediaType::Video, MediaSubtype::Raw));
    }

    #[test]
    fn the_offer_asks_for_no_more_pictures_than_the_encoder_is_told_of() {
        let offer = offer().unwrap();

        let rate = property(&offer, FormatProperties::VideoMaxFramerate.as_raw());

        let Value::Choice(ChoiceValue::Fraction(Choice(
            _,
            ChoiceEnum::Range { default, min, max },
        ))) = rate
        else {
            panic!("the most pictures a second are not offered as a range: {rate:?}");
        };
        let at_most = Fraction {
            num: SCREEN_FRAME_RATE.get(),
            denom: 1,
        };
        assert_eq!((default, max), (at_most, at_most));
        // A desktop that names no rate at all still fits.
        assert_eq!(min, Fraction { num: 0, denom: 1 });
    }

    #[test]
    fn a_stream_says_how_many_pictures_a_second_it_sends_at_most() {
        let size = Rectangle {
            width: 64,
            height: 36,
        };
        let rate = Fraction { num: 60, denom: 1 };
        let format = pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::Format,
            pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            pod::property!(FormatProperties::VideoFormat, Id, VideoFormat::BGRx),
            pod::property!(FormatProperties::VideoSize, Rectangle, size),
            pod::property!(FormatProperties::VideoMaxFramerate, Fraction, rate),
        );
        let bytes = written(format).unwrap();

        let (layout, at_most) = announced(Pod::from_bytes(&bytes).unwrap()).unwrap();

        assert_eq!(layout.size, Size::new(64, 36));
        assert_eq!(layout.format, PixelFormat::Bgrx8);
        assert_eq!(at_most, rate);
    }

    #[test]
    fn the_offer_names_the_layouts_that_have_a_name_here_and_no_other() {
        let offer = offer().unwrap();

        let offered = property(&offer, FormatProperties::VideoFormat.as_raw());

        let Value::Choice(ChoiceValue::Id(Choice(
            _,
            ChoiceEnum::Enum {
                default,
                alternatives,
            },
        ))) = offered
        else {
            panic!("the layouts are not offered as a list: {offered:?}");
        };
        let known: Vec<Id> = LAYOUTS
            .iter()
            .map(|(layout, _)| Id(layout.as_raw()))
            .collect();
        assert_eq!(alternatives, known);
        // The most wanted one is what the desktop is asked for first.
        assert_eq!(default, known[0]);
    }

    #[test]
    fn only_memory_that_can_be_read_is_asked_for() {
        let buffers = readable_buffers().unwrap();

        let kinds = property(&buffers, SPA_PARAM_BUFFERS_dataType);

        let Value::Choice(ChoiceValue::Int(Choice(_, ChoiceEnum::Flags { default, .. }))) = kinds
        else {
            panic!("the kinds of buffer are not a set of flags: {kinds:?}");
        };
        let asked = |kind: DataType| default & (1 << kind.as_raw()) != 0;
        assert!(asked(DataType::MemPtr) && asked(DataType::MemFd));
        assert!(!asked(DataType::DmaBuf), "buffers of the graphics card");
    }
}
