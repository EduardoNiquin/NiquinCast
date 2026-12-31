//! Capture implementations.

// Reached through `screen` alone: an app that named one of them would build
// on one system only.
#[cfg(all(feature = "dxgi", any(target_os = "windows", test)))]
mod dxgi;
#[cfg(all(feature = "pipewire", target_os = "linux"))]
mod pipewire;
#[cfg(any(
    all(feature = "dxgi", any(target_os = "windows", test)),
    all(feature = "pipewire", target_os = "linux")
))]
mod pointer;
pub mod synthetic;

use std::num::NonZeroU32;
use std::path::PathBuf;

use cast_core::ability::{Ability, Way};
use cast_core::displays::Displays;
use cast_frame::GpuDevice;

use crate::{CaptureError, Capturer};

/// The most frames per second a screen is asked for when it is opened, before
/// anybody has said how many are seen ([`Capturer::keep_to_rate`]). A screen
/// that changes less often gives fewer.
pub const SCREEN_FRAME_RATE: NonZeroU32 = NonZeroU32::new(60).unwrap();

/// Which screen is captured, of those a machine has.
#[derive(Debug, Clone)]
pub struct Wanted {
    /// The [id](cast_core::displays::Display::id) of a display, where a
    /// program chooses it. Without one, or while that one is not there, it is
    /// the main display.
    pub display: Option<String>,
    /// Where it is remembered what the user of this machine answered, where
    /// the desktop asks them.
    pub memory: PathBuf,
    /// Whether they are to be asked anew, whatever they answered before.
    pub asks_anew: bool,
}

/// Opens a capturer of the screen that is `wanted`, with the backend this
/// system has.
///
/// A system may ask its user before it shows its screen to a program. What
/// the backend learns from the answer it remembers, so that it need not ask
/// again.
///
/// Given the graphics card of the encoder that takes the frames
/// (`cast_codec::backend::Hardware::gpu_device`), the capturer puts its
/// pictures on that card where the system lends the screen there, so that
/// they need not pass through memory; where it does not, or a picture
/// cannot be copied there, frames are in memory as without a device.
///
/// # Errors
///
/// Returns [`CaptureError::Unavailable`] when this build has no way of
/// capturing the screen of this system, [`CaptureError::Refused`] when the
/// user does not allow it, and another [`CaptureError`] when the backend
/// fails.
pub fn screen(
    wanted: &Wanted,
    device: Option<&GpuDevice>,
) -> Result<Box<dyn Capturer>, CaptureError> {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        Ok(Box::new(pipewire::PipewireCapturer::open(wanted, device)?))
    }
    #[cfg(all(feature = "dxgi", target_os = "windows"))]
    {
        // Windows asks nobody, so there is no answer to remember.
        let display = wanted.display.clone();
        Ok(Box::new(dxgi::DxgiCapturer::open(display, device)?))
    }
    #[cfg(not(any(
        all(feature = "pipewire", target_os = "linux"),
        all(feature = "dxgi", target_os = "windows")
    )))]
    {
        let _ = (wanted, device);
        Err(CaptureError::Unavailable)
    }
}

/// The displays of this machine that [`screen`] can be told to show.
#[must_use]
pub fn displays() -> Displays {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        Displays::AskedByTheDesktop
    }
    #[cfg(all(feature = "dxgi", target_os = "windows"))]
    {
        Displays::OneOf(dxgi::displays())
    }
    #[cfg(not(any(
        all(feature = "pipewire", target_os = "linux"),
        all(feature = "dxgi", target_os = "windows")
    )))]
    {
        Displays::OneOf(Vec::new())
    }
}

/// Whether the screen of this machine can be captured, and through what.
///
/// Nobody is asked anything. So where a system asks its user before it shows
/// the screen, this says what the desktop offers, and not that its user will
/// agree. Elsewhere the capture is started, and ended at once.
#[must_use]
pub fn screen_ability() -> Ability {
    let ways: Vec<Way> = vec![
        #[cfg(all(feature = "pipewire", target_os = "linux"))]
        Way::tried(
            "PipeWire",
            "the desktop offers its screens, once its user agrees",
            pipewire::offered(),
        ),
        #[cfg(all(feature = "dxgi", target_os = "windows"))]
        Way::tried(
            "DXGI",
            "the main display was captured",
            dxgi::DxgiCapturer::open(None, None),
        ),
    ];
    Ability {
        what: "capture the screen".to_owned(),
        ways,
    }
}
