//! Copying a screen on the graphics card, into the memory of the encoder
//! that takes it (ADR 0031).
//!
//! A desktop that draws on an NVIDIA card can lend its screen as a
//! DMA-BUF: memory of the card, laid out in tiles the driver names with a
//! modifier. CUDA, which NVENC takes pictures through, cannot read one,
//! and OpenGL can: the buffer is read as a texture through EGL, drawn into
//! a texture of this capturer's own, and that one is copied by CUDA into
//! memory of the encoder's context. The buffer goes back to the desktop at
//! once, and the picture, all the while on the card, is the capturer's.
//!
//! EGL, OpenGL and CUDA are loaded when a capturer starts, from the
//! libraries of the card's driver, so that a host builds and runs where
//! they are missing: it captures in memory there.

mod cuda;
mod gl;

use std::os::fd::RawFd;

use cast_frame::{GpuDevice, GpuPicture};

use self::cuda::{Cuda, Registered};
use self::gl::{Gl, Target};

/// A picture the desktop lends on the card, as PipeWire describes it.
#[derive(Debug, Clone, Copy)]
pub(super) struct DmaBuf {
    /// The buffer, lent for as long as the call that is given it runs.
    pub(super) fd: RawFd,
    /// Bytes of the buffer before the picture.
    pub(super) offset: u32,
    /// Bytes from one row to the next, as the layout counts them.
    pub(super) stride: u32,
    /// The layout of the pixels, as DRM names it.
    pub(super) fourcc: u32,
    /// How the pixels are laid out in tiles, as DRM names it.
    pub(super) modifier: u64,
    /// Pixels of a row.
    pub(super) width: u32,
    /// Rows.
    pub(super) height: u32,
}

/// Why a picture could not be copied on the card.
#[derive(Debug, thiserror::Error)]
pub(super) enum CardError {
    /// A library of the card's driver is not there.
    #[error("{library} could not be loaded")]
    Load {
        library: &'static str,
        #[source]
        source: libloading::Error,
    },
    /// A library lacks a function.
    #[error("the driver has no {0}")]
    Missing(&'static str),
    /// EGL has no display on the card of the encoder.
    #[error("EGL does not reach the card the encoder works on")]
    NoDisplay,
    /// A call of EGL failed.
    #[error("{doing} failed: EGL error {code:#x}")]
    Egl { doing: &'static str, code: i32 },
    /// A call of OpenGL failed.
    #[error("{doing} failed: OpenGL error {code:#x}")]
    Gl { doing: &'static str, code: u32 },
    /// A call of CUDA failed.
    #[error("{doing} failed: CUDA error {code} {name}")]
    Cuda {
        doing: &'static str,
        code: i32,
        name: String,
    },
    /// A size beyond what the interfaces count.
    #[error("the picture is too large for the card's interfaces")]
    TooLarge,
}

/// Copies pictures the desktop lends on the card into memory of an
/// encoder's context. It works on the thread that made it, which its
/// context of OpenGL is current on.
pub(super) struct Copier {
    // Declared in the order they go: CUDA lets go of the texture before
    // the texture goes, and both before the context of OpenGL.
    target: Option<(Registered, Target)>,
    cuda: Cuda,
    gl: Gl,
}

impl Copier {
    /// A copier onto `device`, the card of the encoder.
    ///
    /// # Errors
    ///
    /// Says why when the libraries of the driver are missing or EGL does
    /// not reach that card.
    pub(super) fn onto(device: &GpuDevice) -> Result<Self, CardError> {
        let cuda = Cuda::on(device)?;
        let gl = Gl::on(cuda.ordinal()?)?;
        Ok(Self {
            target: None,
            cuda,
            gl,
        })
    }

    /// The modifiers of the layout `fourcc` that this copier reads.
    ///
    /// # Errors
    ///
    /// Says why when EGL cannot list them.
    pub(super) fn modifiers(&self, fourcc: u32) -> Result<Vec<u64>, CardError> {
        self.gl.modifiers(fourcc)
    }

    /// Copies the picture of `buffer` into memory of the encoder's context.
    ///
    /// # Errors
    ///
    /// Says why when the card cannot read the buffer or copy it.
    pub(super) fn copy(&mut self, buffer: &DmaBuf) -> Result<GpuPicture, CardError> {
        let (width, height) = (buffer.width, buffer.height);
        if self
            .target
            .as_ref()
            .is_some_and(|(_, target)| !target.is(width, height))
        {
            // The old one goes first: CUDA lets go of it, then OpenGL.
            self.target = None;
        }
        let (registered, target) = match &mut self.target {
            Some(made) => &*made,
            vacant => {
                let target = self.gl.target(width, height)?;
                let registered = self.cuda.register(target.texture())?;
                &*vacant.insert((registered, target))
            }
        };
        self.gl.draw(buffer, target)?;
        self.cuda.copy(registered, width, height)
    }
}

#[cfg(test)]
pub(super) mod tests;
