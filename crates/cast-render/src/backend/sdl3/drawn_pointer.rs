//! The pointer of the host, drawn over the picture with each frame: where
//! the host says it is, and not where the hand of the user is.

use cast_frame::{Place, PointerShape, Size};
use sdl3::pixels::PixelFormat;
use sdl3::render::{BlendMode, FRect, ScaleMode, Texture, TextureAccess, WindowCanvas};

use super::scale::Scale;
use super::{backend, columns, free};
use crate::RenderError;

/// The shape that was drawn last, as the graphics hardware holds it.
#[derive(Default)]
pub(super) struct DrawnPointer(Option<Drawn>);

struct Drawn {
    shape: PointerShape,
    /// How large it was made, and the pixel it points with then.
    size: Size,
    hotspot: (u32, u32),
    /// Made by the canvas of the renderer that holds this.
    texture: Texture,
}

impl DrawnPointer {
    /// Lets go of what `canvas` holds of it.
    pub(super) fn forget(&mut self, canvas: &WindowCanvas) {
        if let Some(drawn) = self.0.take() {
            free(drawn.texture, canvas);
        }
    }

    /// Draws `shape` where it points at `place` of a picture of `size`,
    /// which `canvas` shows and counts in the pixels of.
    pub(super) fn draw(
        &mut self,
        canvas: &mut WindowCanvas,
        shape: &PointerShape,
        place: Place,
        size: Size,
    ) -> Result<(), RenderError> {
        let scale = Scale::of(canvas.window(), size);
        let made_so = shape.scaled_size(scale.pointer());
        let drawn = match self.0.take() {
            Some(drawn) if drawn.shape == *shape && drawn.size == made_so => drawn,
            other => {
                if let Some(other) = other {
                    free(other.texture, canvas);
                }
                Drawn::of(shape, scale.pointer(), canvas)?
            }
        };
        let drawn = self.0.insert(drawn);
        canvas
            .copy(&drawn.texture, None, drawn.at(place, size, scale))
            .map_err(backend)
    }
}

impl Drawn {
    /// Has `canvas` hold `shape`, made `scale` times as large, so that each
    /// of its pixels is one of the screen.
    fn of(
        shape: &PointerShape,
        scale: f32,
        canvas: &mut WindowCanvas,
    ) -> Result<Self, RenderError> {
        let made = shape.scaled(scale);
        let size = made.size();
        let mut texture = canvas
            .create_texture(
                PixelFormat::RGBA32,
                TextureAccess::Static,
                size.width,
                size.height,
            )
            .map_err(backend)?;
        texture.set_blend_mode(BlendMode::Blend);
        texture.set_scale_mode(ScaleMode::Nearest);
        let filled = texture.update(None, made.pixels(), 4 * columns(size));
        if let Err(error) = filled {
            free(texture, canvas);
            return Err(backend(error));
        }
        Ok(Self {
            shape: shape.clone(),
            size,
            hotspot: made.hotspot(),
            texture,
        })
    }

    /// What it covers of a picture of `size` that is shown at `scale`, in
    /// the pixels of that picture, when it points at `place`.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "pictures are some thousands of pixels a side"
    )]
    fn at(&self, place: Place, size: Size, scale: Scale) -> FRect {
        let (x, y) = place.within(size);
        let length = |pixels: u32| pixels as f32 / scale.picture();
        FRect::new(
            x.floor() as f32 - length(self.hotspot.0),
            y.floor() as f32 - length(self.hotspot.1),
            length(self.size.width),
            length(self.size.height),
        )
    }
}
