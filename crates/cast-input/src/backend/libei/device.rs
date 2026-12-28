//! A device on which a desktop takes input.
//!
//! A desktop offers its pointer and its keyboard as one device or as
//! several, and each says what can be done with it.

use std::io;

use cast_frame::{Motion, Switch, Wheel};
use reis::ei;
use reis::event::{Connection, Device, DeviceCapability};
use rustix::io::Errno;
use rustix::time::{ClockId, clock_gettime};

use super::codes;
use crate::{Action, Point};

/// A device that accepts input at the moment.
#[derive(Debug)]
pub(super) struct InUse {
    connection: Connection,
    device: Device,
}

impl InUse {
    /// Takes `device` into use, for the time told apart by the number
    /// `uses`.
    pub(super) fn begun(connection: &Connection, device: Device, uses: u32) -> Self {
        device.device().start_emulating(connection.serial(), uses);
        Self {
            connection: connection.clone(),
            device,
        }
    }

    pub(super) fn is(&self, device: &Device) -> bool {
        self.device == *device
    }

    /// Whether this device is used for `capability`.
    ///
    /// KDE offers the pointer twice, as one that is told where to go and one
    /// that is told how far, and each has buttons and a wheel of its own. A
    /// button that is pressed on one and let go of on the other stays down,
    /// so only the first is used for them, whichever moves the pointer.
    pub(super) fn can(&self, capability: DeviceCapability) -> bool {
        let is_for_motion_only = self.device.has_capability(DeviceCapability::Pointer)
            && !self
                .device
                .has_capability(DeviceCapability::PointerAbsolute);
        let is_for_it = capability == DeviceCapability::Pointer || !is_for_motion_only;
        is_for_it && self.device.has_capability(capability)
    }

    /// Does `action`, if this is a device for it, and says whether it is.
    /// The desktop learns of it once it is [`sent`].
    pub(super) fn does(&self, action: Action) -> bool {
        match action {
            Action::MoveTo(Point { x, y }) => {
                self.with(|pointer: ei::PointerAbsolute| pointer.motion_absolute(x, y))
            }
            Action::MoveBy(Motion { right, down }) => self.with(|pointer: ei::Pointer| {
                pointer.motion_relative(counts(right), counts(down));
            }),
            // In parts of a notch, of which both sides count 120. The
            // desktop makes of it what it makes of a wheel of its own.
            Action::Scroll(Wheel { right, down }) => {
                self.can(DeviceCapability::Scroll)
                    && self
                        .with(|wheel: ei::Scroll| wheel.scroll_discrete(right.into(), down.into()))
            }
            Action::Press(switch) => self.turn(switch, true),
            Action::Release(switch) => self.turn(switch, false),
        }
    }

    fn turn(&self, switch: Switch, down: bool) -> bool {
        match switch {
            Switch::Button(button) => {
                let state = if down {
                    ei::button::ButtonState::Press
                } else {
                    ei::button::ButtonState::Released
                };
                self.can(DeviceCapability::Button)
                    && self
                        .with(|buttons: ei::Button| buttons.button(codes::of_button(button), state))
            }
            Switch::Key(key) => {
                let Some(code) = codes::of_key(key) else {
                    return false;
                };
                let state = if down {
                    ei::keyboard::KeyState::Press
                } else {
                    ei::keyboard::KeyState::Released
                };
                self.with(|keyboard: ei::Keyboard| keyboard.key(code, state))
            }
        }
    }

    /// Lets `act` use the part `T` of this device, if it has one, and says
    /// whether it has.
    fn with<T: ei::Interface>(&self, act: impl FnOnce(T)) -> bool {
        let Some(part) = self.device.interface() else {
            return false;
        };
        act(part);
        // Nothing is done until the frame that holds it is over.
        self.device
            .device()
            .frame(self.connection.serial(), microseconds_now());
        true
    }

    /// Sends what waits to be sent, as [`sent`] does.
    pub(super) fn sent(&self) -> io::Result<bool> {
        sent(&self.connection)
    }
}

/// The counts of a mouse that `parts` of one make.
#[allow(
    clippy::cast_precision_loss,
    reason = "no hand moves a mouse by more than this can tell in parts"
)]
fn counts(parts: i32) -> f32 {
    parts as f32 / f32::from(Motion::COUNT)
}

/// Sends what waits to be sent. Returns whether all of it went: a desktop
/// that does not read leaves no room for more.
pub(super) fn sent(connection: &Connection) -> io::Result<bool> {
    match connection.flush() {
        Ok(()) => Ok(true),
        Err(Errno::AGAIN) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// The time by the clock the protocol counts in.
fn microseconds_now() -> u64 {
    let now = clock_gettime(ClockId::Monotonic);
    let seconds = u64::try_from(now.tv_sec).unwrap_or_default();
    let microseconds = u64::try_from(now.tv_nsec / 1_000).unwrap_or_default();
    seconds * 1_000_000 + microseconds
}
