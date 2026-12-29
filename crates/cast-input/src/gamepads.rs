//! Gamepads that a machine takes for real ones.

use std::sync::Arc;

use cast_frame::{Pad, PadSlot, Rumble};

use crate::InputError;

/// Told how strongly a gamepad is to rumble from now on, each time that
/// changes. It is called on a thread that a game may be waiting for, so it
/// takes note and returns.
pub type OnRumble = Arc<dyn Fn(PadSlot, Rumble) + Send + Sync>;

/// Plugs gamepads into a machine that nobody holds there.
///
/// It stands beside the [`Injector`](crate::Injector) and not in it: a
/// desktop has no part in gamepads. Games read them from the system
/// themselves, whatever window has the focus, so nobody is asked for them
/// and no desktop can take them back.
///
/// All of them are unplugged when this is dropped.
pub trait Gamepads: Send {
    /// Has the gamepad at `slot` held as `pad` says, and plugs one in first
    /// if there is none.
    ///
    /// # Errors
    ///
    /// Returns an [`InputError`] when the machine takes no such gamepad, or
    /// no longer.
    fn hold(&mut self, slot: PadSlot, pad: Pad) -> Result<(), InputError>;

    /// Unplugs the gamepad at `slot`, if there is one. Nothing more is told
    /// of its rumbling once this has returned.
    fn unplug(&mut self, slot: PadSlot);

    /// Has `told` learn how strongly games have the gamepads rumble that
    /// are plugged in from now on.
    fn on_rumble(&mut self, told: OnRumble);
}
