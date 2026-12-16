//! What a PipeWire buffer holds, and how it becomes a frame.

use std::time::Duration;

use cast_frame::{Frame, PixelFormat, Size};
use pipewire::spa::param::ParamType;
use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::param::format_utils::parse_format;
use pipewire::spa::param::video::{VideoFormat, VideoInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{self, Value};
use pipewire::spa::utils::{Fraction, Rectangle, SpaTypes};

use crate::CaptureError;

/// The pixel layouts a desktop is asked for, the most wanted first, with
/// the name each has here. Both are what a desktop draws its screen in, so
/// no pixel has to be converted on the way.
///
/// [`offer`] has to name the same ones.
const LAYOUTS: [(VideoFormat, PixelFormat); 2] = [
    (VideoFormat::BGRx, PixelFormat::Bgrx8),
    (VideoFormat::BGRA, PixelFormat::Bgra8),
];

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
/// [`LAYOUTS`], of any size and at any rate, in memory this process can
/// read.
///
/// Nothing is said about buffers of the graphics card, which is how a
/// desktop knows to hand out none.
pub(super) fn offer() -> Result<Vec<u8>, CaptureError> {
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
        Fraction { num: 60, denom: 1 },
        Fraction { num: 0, denom: 1 },
        Fraction {
            num: 1000,
            denom: 1
        }
    );
    let offer = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        // The first one is the default, and is named again among the
        // choices.
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA
        ),
        any_size,
        any_rate,
    );

    let bytes = std::io::Cursor::new(Vec::new());
    let (bytes, _) = PodSerializer::serialize(bytes, &Value::Object(offer))
        .map_err(|error| CaptureError::Backend(error.to_string().into()))?;
    Ok(bytes.into_inner())
}

/// The layout that a stream announces with `format`.
///
/// # Errors
///
/// Says why when the stream announces anything but one of [`LAYOUTS`].
pub(super) fn layout_of(format: &pod::Pod) -> Result<Layout, String> {
    let (media, kind) =
        parse_format(format).map_err(|error| format!("unreadable stream format: {error}"))?;
    if media != MediaType::Video || kind != MediaSubtype::Raw {
        return Err(format!(
            "the stream carries {media:?} {kind:?}, not raw video"
        ));
    }

    let mut video = VideoInfoRaw::new();
    video
        .parse(format)
        .map_err(|error| format!("unreadable video format: {error}"))?;
    layout(video.format(), video.size())
}

fn layout(format: VideoFormat, size: Rectangle) -> Result<Layout, String> {
    let (_, format) = LAYOUTS
        .into_iter()
        .find(|(theirs, _)| *theirs == format)
        .ok_or_else(|| {
            format!("the desktop chose the pixel layout {format:?}, which was not offered")
        })?;
    Ok(Layout {
        size: Size::new(size.width, size.height),
        format,
    })
}

/// Copies the picture that `chunk` describes out of `memory`, which
/// PipeWire lends only for a moment, into a frame laid out as `layout`
/// says.
///
/// # Errors
///
/// Returns a [`CaptureError`] when the chunk does not describe a picture of
/// that layout inside the memory.
pub(super) fn frame(
    layout: Layout,
    chunk: Chunk,
    memory: &[u8],
    pts: Duration,
) -> Result<Frame, CaptureError> {
    let outside =
        || CaptureError::Backend("a buffer holds less than the picture it announces".into());
    let offset = usize::try_from(chunk.offset).map_err(|_| outside())?;
    let size = usize::try_from(chunk.size).map_err(|_| outside())?;
    // A negative stride would mean rows stored from the bottom up, which no
    // desktop does with its screen.
    let stride = usize::try_from(chunk.stride)
        .map_err(|_| CaptureError::Backend("a buffer stores its rows upside down".into()))?;

    let picture = memory
        .get(offset..)
        .and_then(|rest| rest.get(..size))
        .ok_or_else(outside)?;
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
    use cast_frame::{FrameBuffer, FrameError};
    use pipewire::spa::pod::Pod;

    use super::*;

    const PTS: Duration = Duration::from_millis(40);
    const TWO_BY_TWO: Layout = Layout {
        size: Size::new(2, 2),
        format: PixelFormat::Bgrx8,
    };

    /// Two rows of two pixels, ten bytes apart, after three bytes that are
    /// not part of the picture and before two more.
    fn memory() -> Vec<u8> {
        let mut memory = vec![0xAA; 3];
        memory.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 0xEE, 0xEE]);
        memory.extend_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16, 0xEE, 0xEE]);
        memory.extend_from_slice(&[0xBB; 2]);
        memory
    }

    const CHUNK: Chunk = Chunk {
        offset: 3,
        size: 20,
        stride: 10,
    };

    #[test]
    fn a_picture_is_copied_from_where_its_chunk_says() {
        let frame = frame(TWO_BY_TWO, CHUNK, &memory(), PTS).unwrap();

        assert_eq!(frame.size(), TWO_BY_TWO.size);
        assert_eq!(frame.format(), PixelFormat::Bgrx8);
        assert_eq!(frame.pts(), PTS);
        let FrameBuffer::Cpu(pixels) = frame.buffer();
        let rows: Vec<&[u8]> = pixels.rows().collect();
        assert_eq!(
            rows,
            [[1, 2, 3, 4, 5, 6, 7, 8], [9, 10, 11, 12, 13, 14, 15, 16]]
        );
    }

    #[test]
    fn a_chunk_that_reaches_outside_its_buffer_is_refused() {
        let beyond_the_end = Chunk { size: 23, ..CHUNK };
        let starts_after_the_end = Chunk {
            offset: 100,
            ..CHUNK
        };

        for chunk in [beyond_the_end, starts_after_the_end] {
            let refused = frame(TWO_BY_TWO, chunk, &memory(), PTS).unwrap_err();

            assert!(
                matches!(&refused, CaptureError::Backend(reason) if reason.to_string().contains("holds less")),
                "{chunk:?} gave {refused:?}"
            );
        }
    }

    #[test]
    fn a_chunk_too_small_for_the_picture_is_refused() {
        // One row and a half.
        let short = Chunk { size: 15, ..CHUNK };

        let refused = frame(TWO_BY_TWO, short, &memory(), PTS).unwrap_err();

        assert!(
            matches!(
                refused,
                CaptureError::Frame(FrameError::BufferTooSmall { .. })
            ),
            "got {refused:?}"
        );
    }

    #[test]
    fn rows_stored_upside_down_are_refused() {
        let upside_down = Chunk {
            stride: -10,
            ..CHUNK
        };

        let refused = frame(TWO_BY_TWO, upside_down, &memory(), PTS).unwrap_err();

        assert!(
            matches!(&refused, CaptureError::Backend(reason) if reason.to_string().contains("upside down")),
            "got {refused:?}"
        );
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

        assert!(refused.contains("not offered"), "got {refused}");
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
}
