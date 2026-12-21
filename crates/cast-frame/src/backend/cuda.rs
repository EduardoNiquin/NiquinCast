//! Pictures on the graphics card of Linux: memory of CUDA, the interface
//! through which NVENC takes them.
//!
//! A desktop hands out its screen as a DMA-BUF that belongs to the desktop
//! and goes back to it at once. A capturer copies it, without its leaving
//! the card, into memory of CUDA of its own, and that memory is the
//! picture: an encoder reads it, and a host may keep it for as long as the
//! screen stands still (ADR 0031).

use std::fmt;
use std::sync::Arc;

/// The graphics card a picture is put on for an encoder: a context of
/// CUDA, made by the encoder that takes the pictures.
///
/// An encoder hands out the context it encodes with, and a capturer that
/// copies the screen into memory of that context makes pictures the
/// encoder takes without their leaving the card.
#[derive(Clone)]
pub struct GpuDevice {
    /// The context, as the CUDA driver hands it out (`CUcontext`).
    context: usize,
    /// Keeps the context for as long as any clone of this lives.
    _owner: Arc<dyn Send + Sync>,
}

impl GpuDevice {
    /// Wraps `context`, a `CUcontext` of the CUDA driver, which stays valid
    /// for as long as `owner` lives. CUDA lets any thread use a context, so
    /// one context serves a capturer and an encoder on threads of their
    /// own.
    #[must_use]
    pub fn new(context: usize, owner: Arc<dyn Send + Sync>) -> Self {
        Self {
            context,
            _owner: owner,
        }
    }

    /// The context, as the CUDA driver hands it out (`CUcontext`).
    #[must_use]
    pub const fn context(&self) -> usize {
        self.context
    }
}

impl fmt::Debug for GpuDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuDevice")
            .field("context", &format_args!("{:#x}", self.context))
            .finish_non_exhaustive()
    }
}

/// A picture held on the graphics card: rows of pixels in memory of CUDA,
/// four bytes a pixel, red, green, blue and one that means nothing.
///
/// The rows are [`pitch`](Self::pitch) bytes apart, starting at the top,
/// and the picture is the size of its frame.
pub struct GpuPicture {
    device: GpuDevice,
    /// Where the top row starts (`CUdeviceptr`).
    address: u64,
    pitch: usize,
    /// Keeps the memory for this picture: nothing is written to it while
    /// this lives.
    _owner: Box<dyn Send + Sync>,
}

impl GpuPicture {
    /// The picture whose top row starts at `address` in memory of
    /// `device`, with rows `pitch` bytes apart, which stays there for as
    /// long as `owner` lives.
    #[must_use]
    pub fn new(device: GpuDevice, address: u64, pitch: usize, owner: Box<dyn Send + Sync>) -> Self {
        Self {
            device,
            address,
            pitch,
            _owner: owner,
        }
    }

    /// The card the picture is on.
    #[must_use]
    pub const fn device(&self) -> &GpuDevice {
        &self.device
    }

    /// Where the top row starts, in memory of the device (`CUdeviceptr`).
    #[must_use]
    pub const fn address(&self) -> u64 {
        self.address
    }

    /// Bytes from the start of one row to the start of the next.
    #[must_use]
    pub const fn pitch(&self) -> usize {
        self.pitch
    }
}

impl fmt::Debug for GpuPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuPicture")
            .field("address", &format_args!("{:#x}", self.address))
            .field("pitch", &self.pitch)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::{Frame, FrameBuffer, FrameError, Size};

    /// Says when it is dropped.
    struct Owner(Arc<AtomicBool>);

    impl Drop for Owner {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// A device whose context is a number nothing reads: these tests never
    /// reach the card.
    fn device(dropped: &Arc<AtomicBool>) -> GpuDevice {
        GpuDevice::new(0x1000, Arc::new(Owner(Arc::clone(dropped))))
    }

    #[test]
    fn a_frame_on_the_graphics_card_keeps_its_memory_until_it_is_dropped() {
        let memory_freed = Arc::new(AtomicBool::new(false));
        let context_freed = Arc::new(AtomicBool::new(false));
        let owner = Box::new(Owner(Arc::clone(&memory_freed)));
        let picture = GpuPicture::new(device(&context_freed), 0xA000, 10_240, owner);

        let frame = Frame::from_gpu(Size::new(2560, 1440), picture, Duration::ZERO).unwrap();

        let FrameBuffer::Gpu(picture) = frame.buffer() else {
            panic!("a picture on the graphics card came back as something else");
        };
        assert_eq!(picture.address(), 0xA000);
        assert_eq!(picture.pitch(), 10_240);
        assert_eq!(picture.device().context(), 0x1000);
        assert!(!memory_freed.load(Ordering::SeqCst));
        drop(frame);
        assert!(memory_freed.load(Ordering::SeqCst));
        // The picture held a clone of the device, which was the last one.
        assert!(context_freed.load(Ordering::SeqCst));
    }

    #[test]
    fn the_context_lives_while_any_clone_of_its_device_does() {
        let freed = Arc::new(AtomicBool::new(false));
        let device = device(&freed);
        let clone = device.clone();

        drop(device);
        assert!(!freed.load(Ordering::SeqCst));
        drop(clone);
        assert!(freed.load(Ordering::SeqCst));
    }

    #[test]
    fn a_frame_on_the_graphics_card_cannot_be_empty() {
        let freed = Arc::new(AtomicBool::new(false));
        let picture = GpuPicture::new(device(&freed), 0xA000, 256, Box::new(()));

        let refused = Frame::from_gpu(Size::new(64, 0), picture, Duration::ZERO);

        assert!(matches!(refused, Err(FrameError::EmptySize)));
    }
}
