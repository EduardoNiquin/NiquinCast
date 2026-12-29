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

use std::time::{Duration, Instant};

use cast_core::ability::{Ability, Way};

use crate::{AudioError, Heard, SoundCapturer};

/// How long a capture that is tried waits for sound: an output that sleeps
/// takes a moment to wake up.
const PATIENCE: Duration = Duration::from_millis(500);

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

/// Whether what this machine plays can be captured, and through what: the
/// capture is started, waits a moment for sound, and is ended.
#[must_use]
pub fn system_sound_ability() -> Ability {
    let ways: Vec<Way> = vec![
        #[cfg(all(feature = "pipewire", target_os = "linux"))]
        listened("PipeWire", system_sound(Instant::now())),
        #[cfg(all(feature = "wasapi", target_os = "windows"))]
        listened("WASAPI", system_sound(Instant::now())),
    ];
    Ability {
        what: "capture what is played".to_owned(),
        ways,
    }
}

/// What came of listening with `capturer`, of `backend`. Hearing nothing is
/// no failure: nothing may be playing.
#[cfg(any(
    test,
    all(feature = "pipewire", target_os = "linux"),
    all(feature = "wasapi", target_os = "windows")
))]
fn listened(backend: &'static str, capturer: Result<Box<dyn SoundCapturer>, AudioError>) -> Way {
    let heard = capturer.and_then(|mut capturer| capturer.next_sound(PATIENCE));
    let how = match heard {
        Ok(Heard::Sound(_)) => "the default output was heard",
        _ => "nothing was heard: nothing plays, or there is no output",
    };
    Way::tried(backend, how, heard)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A capturer that fails once it is listened to.
    struct Broken;

    impl SoundCapturer for Broken {
        fn next_sound(&mut self, _timeout: Duration) -> Result<Heard, AudioError> {
            Err(AudioError::Backend("it broke".into()))
        }
    }

    /// One that nothing plays to.
    struct Silent;

    impl SoundCapturer for Silent {
        fn next_sound(&mut self, _timeout: Duration) -> Result<Heard, AudioError> {
            Ok(Heard::TimedOut)
        }
    }

    #[test]
    fn a_capture_works_if_it_can_be_listened_to_whether_or_not_anything_plays() {
        let outcome = |capturer| listened("test", capturer).outcome;

        assert!(outcome(Ok(Box::new(Silent))).is_ok());
        assert_eq!(
            outcome(Ok(Box::new(Broken))).unwrap_err(),
            "the audio backend failed: it broke"
        );
        assert!(outcome(Err(AudioError::Unavailable)).is_err());
    }
}
