//! Audio implementations.

#[cfg(any(
    all(feature = "pipewire", target_os = "linux"),
    all(feature = "wasapi", any(target_os = "windows", test))
))]
mod capture;
pub mod null;
#[cfg(feature = "opus")]
pub mod opus;
// This one and `wasapi` are reached through `system_sound` alone: an app
// that named one of them would build on one system only.
#[cfg(all(feature = "pipewire", target_os = "linux"))]
mod pipewire;
pub mod raw;
#[cfg(feature = "sdl3")]
pub mod sdl3;
pub mod synthetic;
#[cfg(all(feature = "wasapi", any(target_os = "windows", test)))]
mod wasapi;

use std::time::Instant;

use crate::{AudioError, SoundCapturer};

/// Opens a capturer of what this machine plays, with the backend this
/// system has. Its timestamps count from `epoch`, which is that of the
/// pictures the sound belongs to.
///
/// It follows the output that the user of the machine has chosen, also when
/// they choose another, and asks them nothing.
///
/// # Errors
///
/// Returns [`AudioError::Unavailable`] when this build has no way of
/// capturing the sound of this system, and another [`AudioError`] when the
/// backend fails.
pub fn system_sound(epoch: Instant) -> Result<Box<dyn SoundCapturer>, AudioError> {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        Ok(Box::new(pipewire::PipewireCapturer::open(epoch)?))
    }
    #[cfg(all(feature = "wasapi", target_os = "windows"))]
    {
        Ok(Box::new(wasapi::WasapiCapturer::open(epoch)?))
    }
    #[cfg(not(any(
        all(feature = "pipewire", target_os = "linux"),
        all(feature = "wasapi", target_os = "windows")
    )))]
    {
        let _ = epoch;
        Err(AudioError::Unavailable)
    }
}
