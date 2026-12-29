//! Input implementations.

// Reached through `injector` and `gamepads` alone: an app that named it would build on one
// system only.
#[cfg(all(feature = "libei", target_os = "linux"))]
mod libei;
#[cfg(all(feature = "sendinput", any(target_os = "windows", test)))]
mod sendinput;
pub mod synthetic;
#[cfg(all(feature = "uinput", target_os = "linux"))]
mod uinput;

use std::path::Path;

use cast_core::ability::{Ability, Way};

use crate::{Gamepads, Injector, InputError};

/// Takes hold of this machine's pointer and keyboard, with the backend this
/// system has.
///
/// A system may ask its user before it lets a program use them, and this
/// call then waits for the answer. What the backend learns from the answer
/// it keeps in the file `memory`, so that it need not ask again.
///
/// # Errors
///
/// Returns [`InputError::Unavailable`] when this build has no way of acting
/// on this system, [`InputError::Refused`] when the user does not allow it,
/// and another [`InputError`] when the backend fails.
pub fn injector(memory: &Path) -> Result<Box<dyn Injector>, InputError> {
    #[cfg(all(feature = "libei", target_os = "linux"))]
    {
        Ok(Box::new(libei::LibeiInjector::open(memory)?))
    }
    #[cfg(all(feature = "sendinput", target_os = "windows"))]
    {
        // Windows asks nobody, so there is no answer to remember.
        let _ = memory;
        sendinput::injector()
    }
    #[cfg(not(any(
        all(feature = "libei", target_os = "linux"),
        all(feature = "sendinput", target_os = "windows")
    )))]
    {
        let _ = memory;
        Err(InputError::Unavailable)
    }
}

/// Gamepads that games on this machine take for real ones, with the backend
/// this system has. There is none until one is held.
///
/// # Errors
///
/// Returns [`InputError::NoGamepads`] when this build cannot make any on
/// this system, and [`InputError::GamepadsForbidden`] when its user may not.
pub fn gamepads() -> Result<Box<dyn Gamepads>, InputError> {
    #[cfg(all(feature = "uinput", target_os = "linux"))]
    {
        Ok(Box::new(uinput::UinputGamepads::open()?))
    }
    #[cfg(not(all(feature = "uinput", target_os = "linux")))]
    {
        Err(InputError::NoGamepads)
    }
}

/// Whether this machine can be controlled, and through what: its pointer and
/// keyboard, and its gamepads.
///
/// Nobody is asked anything. So where a system asks its user before it hands
/// them over, this says what the desktop offers, and not that its user will
/// agree. Nothing is moved, pressed or plugged in.
#[must_use]
pub fn control_abilities() -> [Ability; 2] {
    let pointer_and_keyboard: Vec<Way> = vec![
        #[cfg(all(feature = "libei", target_os = "linux"))]
        Way::tried(
            "libei",
            "the desktop offers both, once its user agrees",
            libei::offered(),
        ),
        #[cfg(all(feature = "sendinput", target_os = "windows"))]
        Way::tried("SendInput", "without asking", sendinput::injector()),
    ];
    let gamepads: Vec<Way> = vec![
        #[cfg(all(feature = "uinput", target_os = "linux"))]
        Way::tried(
            "uinput",
            "this user may make them up",
            uinput::UinputGamepads::open(),
        ),
    ];
    [
        Ability {
            what: "use the pointer and the keyboard".to_owned(),
            ways: pointer_and_keyboard,
        },
        Ability {
            what: "plug in gamepads".to_owned(),
            ways: gamepads,
        },
    ]
}
