//! Pictures on an NVIDIA card of Linux, for SDL's renderer that draws with
//! OpenGL: the one it picks there (ADR 0060).
//!
//! A decoder decodes in a context of CUDA that this window makes on the card
//! it draws with. A picture is copied from there into the textures of the
//! window, which the card does without the processor.
//!
//! A picture that cannot be copied so is read back and handed to SDL from
//! memory: slower, but the stream goes on.

mod driver;

use std::ffi::{c_int, c_uint};
use std::ptr;

use cast_frame::{GpuDevice, GpuLayout, GpuPicture, Size};
use sdl3::render::{Texture, WindowCanvas};
use sdl3::sys::properties::SDL_GetNumberProperty;
use sdl3::sys::render::{
    SDL_GetTextureProperties, SDL_PROP_TEXTURE_OPENGL_TEXTURE_NUMBER,
    SDL_PROP_TEXTURE_OPENGL_TEXTURE_UV_NUMBER, SDL_UpdateNVTexture,
};

use self::driver::{CudaError, Rows, Textures};
use super::{backend, columns};
use crate::RenderError;

/// SDL's name for its renderer that draws with OpenGL.
const OPENGL: &str = "opengl";

/// A context of CUDA on the card the window draws with. None when SDL draws
/// with something else than OpenGL, or on a card that is not NVIDIA's.
pub(super) fn device(canvas: &WindowCanvas) -> Option<GpuDevice> {
    if canvas.renderer_name != OPENGL {
        tracing::info!(
            renderer = canvas.renderer_name,
            "the window shares no graphics card with a decoder: it does not draw with OpenGL"
        );
        return None;
    }
    // SDL made its context of OpenGL current on this thread, the only one
    // that draws, and leaves it so.
    driver::device_of_opengl()
        .inspect_err(|failure| {
            tracing::info!(%failure, "the window shares no graphics card with a decoder");
        })
        .ok()
}

/// How pictures get from the card into one texture of the window. It has to
/// go before the texture does.
pub(super) struct Link(Way);

impl Link {
    /// For a texture that no picture went to yet.
    pub(super) const fn new() -> Self {
        Self(Way::Unused)
    }
}

/// The way they take.
enum Way {
    /// None came yet.
    Unused,
    /// The card copies them: brightness, and chroma.
    OnCard(Textures<2>),
    /// Through this memory, because the card could not.
    ThroughMemory(Vec<u8>),
}

/// Copies the picture of `size` that `picture` holds into `texture`, an NV12
/// texture, by `link`, which was made for that texture.
pub(super) fn copy(
    picture: &GpuPicture,
    size: Size,
    texture: &Texture,
    Link(way): &mut Link,
) -> Result<(), RenderError> {
    let planes = planes_of(picture, size).ok_or(Refusal::Layout)?;
    if let Way::Unused = way {
        *way = numbers_of(texture)
            .ok_or(Refusal::NotOpenGl)
            .and_then(|numbers| Ok(Textures::register(picture.device(), numbers)?))
            .map_or_else(|failure| through_memory(&failure), Way::OnCard);
    }
    if let Way::OnCard(textures) = way {
        match textures.fill(picture.device(), &planes) {
            Ok(()) => return Ok(()),
            Err(failure) => *way = through_memory(&failure.into()),
        }
    }
    if let Way::ThroughMemory(memory) = way {
        by_memory(picture.device(), &planes, texture, memory)?;
    }
    Ok(())
}

/// The way through memory, which `failure` leaves.
fn through_memory(failure: &Refusal) -> Way {
    tracing::warn!(%failure, "the card cannot copy its pictures into the window: they go through memory");
    Way::ThroughMemory(Vec::new())
}

/// Reads `planes` back into `memory`, and hands them to SDL from there.
#[allow(
    unsafe_code,
    reason = "the bindings hand SDL two planes only through an unsafe call"
)]
fn by_memory(
    device: &GpuDevice,
    planes: &[Rows; 2],
    texture: &Texture,
    memory: &mut Vec<u8>,
) -> Result<(), RenderError> {
    let [luma, chroma] = planes;
    let luma_len = luma.len * luma.count;
    memory.resize(luma_len + chroma.len * chroma.count, 0);
    let (luma_to, chroma_to) = memory.split_at_mut(luma_len);
    driver::read(device, luma, luma_to).map_err(backend)?;
    driver::read(device, chroma, chroma_to).map_err(backend)?;
    let pitch = |rows: &Rows| c_int::try_from(rows.len).map_err(backend);
    // SAFETY: the texture is alive while it is borrowed, and is NV12 of the
    // size of the picture, all of which is replaced: SDL reads as many rows
    // of each plane as the two parts of the memory hold, one after another.
    let updated = unsafe {
        SDL_UpdateNVTexture(
            texture.raw(),
            ptr::null(),
            luma_to.as_ptr(),
            pitch(luma)?,
            chroma_to.as_ptr(),
            pitch(chroma)?,
        )
    };
    if updated {
        Ok(())
    } else {
        Err(backend(sdl3::get_error()))
    }
}

/// The rows of brightness and those of chroma of `picture`, of `size`. None
/// for one that no decoder made.
fn planes_of(picture: &GpuPicture, size: Size) -> Option<[Rows; 2]> {
    let chroma = match picture.layout() {
        GpuLayout::Nv12 { chroma } => chroma,
        // A screen that a capturer copied for an encoder.
        GpuLayout::Rgbx => return None,
    };
    let pitch = picture.pitch();
    // Of chroma there is a pair of samples for every two columns, and a row
    // for every two.
    let pairs = columns(Size::new(size.width.div_ceil(2), 1));
    Some([
        Rows {
            address: picture.address(),
            pitch,
            len: columns(size),
            count: usize::try_from(size.height).ok()?,
        },
        Rows {
            address: chroma,
            pitch,
            len: pairs * 2,
            count: usize::try_from(size.height.div_ceil(2)).ok()?,
        },
    ])
}

/// The numbers by which OpenGL knows the two planes of `texture`. None when
/// SDL does not draw with OpenGL.
#[allow(
    unsafe_code,
    reason = "SDL says what its texture is made of only through unsafe calls"
)]
fn numbers_of(texture: &Texture) -> Option<[c_uint; 2]> {
    // SAFETY: the texture is alive while it is borrowed. Its properties are
    // SDL's to keep.
    let properties = unsafe { SDL_GetTextureProperties(texture.raw()) };
    let number = |name| {
        // SAFETY: reads a property by its name, which ends with a zero. A
        // texture of another renderer has none: zero, which is no texture.
        let number = unsafe { SDL_GetNumberProperty(properties, name, 0) };
        c_uint::try_from(number).ok().filter(|&number| number != 0)
    };
    Some([
        number(SDL_PROP_TEXTURE_OPENGL_TEXTURE_NUMBER)?,
        number(SDL_PROP_TEXTURE_OPENGL_TEXTURE_UV_NUMBER)?,
    ])
}

/// Why a picture cannot be copied into the window on the card, or not shown
/// at all.
#[derive(Debug, thiserror::Error)]
enum Refusal {
    #[error("the window does not draw with OpenGL")]
    NotOpenGl,
    #[error("the picture is not one a decoder made")]
    Layout,
    #[error(transparent)]
    Cuda(#[from] CudaError),
}

impl From<Refusal> for RenderError {
    fn from(refusal: Refusal) -> Self {
        backend(refusal)
    }
}

#[cfg(test)]
mod tests;
