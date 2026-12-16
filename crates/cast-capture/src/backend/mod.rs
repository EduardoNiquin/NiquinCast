//! Capture implementations.

// Reached through `screen` alone: an app that named it would build on one
// system only.
#[cfg(all(feature = "pipewire", target_os = "linux"))]
mod pipewire;
pub mod synthetic;

use std::num::NonZeroU32;
use std::path::Path;

use crate::{CaptureError, Capturer};

/// The most frames per second a screen is asked for. A screen that changes
/// less often gives fewer.
pub const SCREEN_FRAME_RATE: NonZeroU32 = NonZeroU32::new(60).unwrap();

/// Opens a capturer of this machine's screen, with the backend this system
/// has.
///
/// A system may ask its user before it shows its screen to a program. What
/// the backend learns from the answer it keeps in the file `memory`, so
/// that it need not ask again.
///
/// # Errors
///
/// Returns [`CaptureError::Unavailable`] when this build has no way of
/// capturing the screen of this system, [`CaptureError::Refused`] when the
/// user does not allow it, and another [`CaptureError`] when the backend
/// fails.
pub fn screen(memory: &Path) -> Result<Box<dyn Capturer>, CaptureError> {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        Ok(Box::new(pipewire::PipewireCapturer::open(memory)?))
    }
    #[cfg(not(all(feature = "pipewire", target_os = "linux")))]
    {
        let _ = memory;
        Err(CaptureError::Unavailable)
    }
}
