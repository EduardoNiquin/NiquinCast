//! Pictures in three planes, as a decoder leaves them in memory.
//!
//! The bindings make no texture of odd width or height for them, and neither
//! does every graphics card: a sample of colour is of two by two pixels.
//! Such a picture has a texture that is a column or a row larger, which holds
//! its last one twice. The edge of the picture is then not mixed with
//! something else where the window scales it.

use std::ffi::c_int;

use cast_frame::{Size, Yuv420Buffer};
use sdl3::rect::Rect;
use sdl3::render::{FRect, Texture};
use sdl3::sys::render::SDL_UpdateYUVTexture;

use super::backend;
use crate::RenderError;

/// The size of the texture that holds such a picture of `size`.
pub(super) const fn texture_size(size: Size) -> Size {
    Size::new(
        size.width.next_multiple_of(2),
        size.height.next_multiple_of(2),
    )
}

/// The part of `texture` that shows a picture of `size`, if that is not all
/// of it.
#[allow(
    clippy::cast_precision_loss,
    reason = "pictures are some thousands of pixels a side"
)]
pub(super) fn shown_of(texture: &Texture, size: Size) -> Option<FRect> {
    let is_all = (texture.width(), texture.height()) == (size.width, size.height);
    (!is_all).then(|| FRect::new(0.0, 0.0, size.width as f32, size.height as f32))
}

/// Copies `planes`, a picture of `size`, into `texture`, one of
/// [`texture_size`].
pub(super) fn fill(
    texture: &mut Texture,
    planes: &Yuv420Buffer,
    size: Size,
) -> Result<(), RenderError> {
    let made = texture_size(size);
    if (texture.width(), texture.height()) != (made.width, made.height) {
        return Err(RenderError::Backend(
            "a picture was to be drawn into a texture of another size".into(),
        ));
    }
    let Size { width, height } = size;
    let (last_column, last_row) = (width - 1, height - 1);
    let is_wider = made.width > width;
    let is_higher = made.height > height;
    let parts = [
        (true, (0, 0), (0, 0), size),
        (is_wider, (last_column, 0), (width, 0), Size::new(1, height)),
        (is_higher, (0, last_row), (0, height), Size::new(width, 1)),
        (
            is_wider && is_higher,
            (last_column, last_row),
            (width, height),
            Size::new(1, 1),
        ),
    ];
    for (is_there, from, to, part) in parts {
        if is_there {
            copy(texture, planes, size, from, to, part)?;
        }
    }
    Ok(())
}

/// Copies the `part` that begins `from` there in `planes`, a picture of
/// `size`, `to` there in `texture`.
#[allow(
    unsafe_code,
    reason = "the bindings refuse to copy an odd number of columns or rows"
)]
fn copy(
    texture: &mut Texture,
    planes: &Yuv420Buffer,
    size: Size,
    from: (u32, u32),
    to: (u32, u32),
    part: Size,
) -> Result<(), RenderError> {
    let [x, y] = [to.0, to.1].map(|at| i32::try_from(at).unwrap_or(i32::MAX));
    let place = Rect::new(x, y, part.width, part.height);
    // Each plane holds its rows one after the other, so a row is as long as
    // the plane is wide. What is left of one ends with the plane.
    let left = |plane: &[u8], columns: u32, (x, y): (u32, u32)| {
        let start = u64::from(y) * u64::from(columns) + u64::from(x);
        let start = usize::try_from(start).unwrap_or(usize::MAX);
        plane.get(start..).map(<[u8]>::as_ptr)
    };
    let columns = planes.chroma_size().width;
    let of_colour = (from.0 / 2, from.1 / 2);
    let (Some(luma), Some(blue), Some(red)) = (
        left(planes.luma(), size.width, from),
        left(planes.chroma_blue(), columns, of_colour),
        left(planes.chroma_red(), columns, of_colour),
    ) else {
        return Err(RenderError::Backend("a picture ends too soon".into()));
    };
    let luma_pitch = c_int::try_from(size.width).map_err(backend)?;
    let chroma_pitch = c_int::try_from(columns).map_err(backend)?;
    // SAFETY: the texture is alive while it is borrowed, and the part lies in
    // it, as `fill` checked its size. SDL reads the rows of the part, a pitch
    // apart, and half as many of each colour, rounded up, half as long,
    // rounded up. The part lies in the picture, whose planes hold a sample
    // of colour for every two by two pixels, also of the last odd ones.
    let updated = unsafe {
        SDL_UpdateYUVTexture(
            texture.raw(),
            place.raw(),
            luma,
            luma_pitch,
            blue,
            chroma_pitch,
            red,
            chroma_pitch,
        )
    };
    if updated {
        Ok(())
    } else {
        Err(backend(sdl3::get_error()))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use cast_frame::Frame;

    use super::super::Sdl3Renderer;
    use super::super::tests::InMemory;
    use super::*;
    use crate::Renderer;

    /// A picture of `size` that is red all over, whose three numbers are all
    /// different.
    fn red(size: Size) -> Frame {
        let chroma = size.width.div_ceil(2) * size.height.div_ceil(2);
        let [luma, chroma] =
            [size.width * size.height, chroma].map(|len| usize::try_from(len).unwrap());
        let data = [vec![81; luma], vec![90; chroma], vec![240; chroma]].concat();
        Frame::from_yuv420(size, data, Duration::ZERO).unwrap()
    }

    /// Checks that a window of `size` is red in its corners.
    fn assert_red_in_the_corners(renderer: &InMemory, size: Size) {
        let shown = renderer.shown();
        let [right, bottom] =
            [size.width - 1, size.height - 1].map(|at| usize::try_from(at).unwrap());
        for (x, y) in [(0, 0), (right, 0), (0, bottom), (right, bottom)] {
            let [blue, green, red] = shown.at(x, y);
            assert!(
                blue < 5 && green < 5 && red > 250,
                "{:?} at {x}, {y} of {size:?}",
                [blue, green, red]
            );
        }
    }

    #[test]
    fn a_picture_of_odd_width_or_height_is_shown_to_its_last_pixel() {
        for size in [Size::new(65, 36), Size::new(64, 37), Size::new(65, 37)] {
            // Three times as large, for the edges to be scaled.
            let window = Size::new(3 * size.width, 3 * size.height);
            let mut renderer = InMemory::with_window(window);

            renderer.present(&red(size)).unwrap();

            assert_red_in_the_corners(&renderer, window);
            // What is beside the picture in its texture is as its edge.
            let Sdl3Renderer {
                canvas, picture, ..
            } = &mut *renderer;
            let texture = &picture.as_ref().unwrap().texture;
            canvas.copy(texture, None, None).unwrap();
            assert!(canvas.present());
            assert_red_in_the_corners(&renderer, window);
        }
    }

    #[test]
    fn what_is_beside_a_picture_of_odd_size_is_not_shown() {
        let shown = |size| {
            let mut renderer = InMemory::with_window(size);
            renderer.present(&red(size)).unwrap();
            let picture = renderer.picture.as_ref().unwrap();
            shown_of(&picture.texture, picture.size).map(|part| (part.w, part.h))
        };

        assert_eq!(shown(Size::new(65, 36)), Some((65.0, 36.0)));
        assert_eq!(shown(Size::new(64, 37)), Some((64.0, 37.0)));
        assert_eq!(shown(Size::new(64, 36)), None);
    }
}
