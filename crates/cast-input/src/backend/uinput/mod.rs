//! Gamepads of a Linux machine, through its kernel's uinput.
//!
//! A program that may write to `/dev/uinput` makes up devices, which the
//! rest of the system takes for real ones. The gamepads made here look like
//! wired ones of the Xbox 360, which every game and every library of
//! gamepads knows. The kernel takes them away when they are closed, and so
//! also when this program ends in any way.
//!
//! # Threads
//!
//! Whoever holds a gamepad writes to it on their own thread. Each gamepad
//! has a second one that answers the games that have it rumble: a game waits
//! in the kernel until it is answered, so that thread waits for nothing else.

mod device;
mod effects;
mod xbox;

use std::fs::OpenOptions;
use std::sync::Arc;

use cast_frame::{Pad, PadSlot};

use self::device::Device;
use crate::{Gamepads, InputError, OnRumble};

/// Where the kernel makes up devices.
const UINPUT: &str = "/dev/uinput";

/// The gamepads this program has made.
pub(super) struct UinputGamepads {
    plugged: [Option<Device>; PadSlot::COUNT],
    on_rumble: OnRumble,
}

impl UinputGamepads {
    /// Finds out whether this program may make gamepads, and makes none yet.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::GamepadsForbidden`] when it may not.
    pub(super) fn open() -> Result<Self, InputError> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(UINPUT)
            .map_err(InputError::GamepadsForbidden)?;
        Ok(Self {
            plugged: Default::default(),
            on_rumble: Arc::new(|_, _| {}),
        })
    }
}

impl Gamepads for UinputGamepads {
    fn hold(&mut self, slot: PadSlot, pad: Pad) -> Result<(), InputError> {
        let plugged = &mut self.plugged[slot.index()];
        let device = match plugged {
            Some(device) => device,
            none => {
                let on_rumble = Arc::clone(&self.on_rumble);
                let device = Device::plugged_in(move |rumble| on_rumble(slot, rumble));
                none.insert(device.map_err(|error| InputError::Backend(Box::new(error)))?)
            }
        };
        device
            .hold(pad)
            .map_err(|error| InputError::Backend(Box::new(error)))
    }

    fn unplug(&mut self, slot: PadSlot) {
        self.plugged[slot.index()] = None;
    }

    fn on_rumble(&mut self, told: OnRumble) {
        self.on_rumble = told;
    }
}
