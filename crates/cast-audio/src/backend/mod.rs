//! Audio implementations.

#[cfg(all(feature = "pipewire", target_os = "linux"))]
mod capture;
pub mod null;
#[cfg(feature = "opus")]
pub mod opus;
// Reached through `system_sound` alone: an app that named it would build on
// one system only.
#[cfg(all(feature = "pipewire", target_os = "linux"))]
mod pipewire;
pub mod raw;
#[cfg(feature = "sdl3")]
pub mod sdl3;
pub mod synthetic;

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
    #[cfg(not(all(feature = "pipewire", target_os = "linux")))]
    {
        let _ = epoch;
        Err(AudioError::Unavailable)
    }
}
