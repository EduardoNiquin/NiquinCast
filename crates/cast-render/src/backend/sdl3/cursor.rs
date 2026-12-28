//! The pointer the system of this machine draws over the window. It follows
//! the hand by itself, and costs the window no frame.

use cast_frame::{PointerShape, Size};
use sdl3::mouse::{self, MouseUtil};
use sdl3::pixels::PixelFormat;
use sdl3::surface::Surface;

use super::pointer::Own;
use super::scale::Scale;

/// What the system draws where the pointer of this machine is.
pub(super) struct Cursor {
    mouse: MouseUtil,
    is_shown: bool,
    /// The looks it was given, while it has others than those of a window.
    shaped: Option<Shaped>,
}

/// A pointer with the looks of that of a host.
struct Shaped {
    shape: PointerShape,
    /// How large it was made.
    size: Size,
    /// What SDL made of it, or none if it could not. SDL goes back to the
    /// pointer of a window when this goes.
    made: Option<mouse::Cursor>,
}

impl Cursor {
    pub(super) const fn new(mouse: MouseUtil) -> Self {
        Self {
            mouse,
            is_shown: true,
            shaped: None,
        }
    }

    /// Has the system draw it as `own` says, over a picture shown at `scale`.
    pub(super) fn follow(&mut self, own: &Own<'_>, scale: Scale) {
        match own {
            Own::Plain => self.shaped = None,
            Own::Hidden => {}
            Own::Shape(shape) => {
                let scale = scale.cursor();
                let is_so = |shaped: &Shaped| shaped.is(shape, scale);
                if !self.shaped.as_ref().is_some_and(is_so) {
                    let shaped = Shaped::of(shape, scale);
                    if let Some(made) = &shaped.made {
                        made.set();
                    }
                    self.shaped = Some(shaped);
                }
            }
        }
        let is_shown = *own != Own::Hidden;
        if is_shown != self.is_shown {
            self.is_shown = is_shown;
            self.mouse.show_cursor(is_shown);
        }
    }

    /// The size it was made in, while it has other looks than those of a
    /// window, and whether it is shown at all.
    #[cfg(test)]
    pub(super) fn seen(&self) -> (Option<Size>, bool) {
        let made = self.shaped.as_ref().filter(|shaped| shaped.made.is_some());
        (made.map(|made| made.size), self.mouse.is_cursor_showing())
    }
}

impl Shaped {
    /// A pointer with the looks of `shape`, `scale` times as large.
    fn of(shape: &PointerShape, scale: f32) -> Self {
        let made = made_of(&shape.scaled(scale)).inspect_err(|error| {
            tracing::warn!(%error, "the pointer cannot take the looks of that of the host");
        });
        Self {
            shape: shape.clone(),
            size: shape.scaled_size(scale),
            made: made.ok(),
        }
    }

    /// Whether it is `shape`, `scale` times as large.
    fn is(&self, shape: &PointerShape, scale: f32) -> bool {
        self.shape == *shape && self.size == shape.scaled_size(scale)
    }
}

/// What SDL makes of `shape`. It takes any size up to 256 pixels a side on
/// Windows, and a shape has no more than half of that.
fn made_of(shape: &PointerShape) -> Result<mouse::Cursor, sdl3::Error> {
    const _: () = assert!(PointerShape::MOST_SIDE <= 256);
    let (size, hotspot) = (shape.size(), shape.hotspot());
    let mut pixels = shape.pixels().to_vec();
    let surface = Surface::from_data(
        &mut pixels,
        size.width,
        size.height,
        4 * size.width,
        PixelFormat::RGBA32,
    )?;
    mouse::Cursor::from_surface(&surface, hotspot.0.cast_signed(), hotspot.1.cast_signed())
}
