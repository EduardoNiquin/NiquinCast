//! The gamepads of this machine, for the host the window controls.
//!
//! SDL knows how most gamepads there are lie in the hand, and tells all of
//! them as if they were of one kind, that of an Xbox.

use std::fmt;

use cast_frame::{Input, Pad, PadButton, PadButtons, PadSlot, Rumble, Stick};
use sdl3::GamepadSubsystem;
use sdl3::event::{Event, WindowEvent};
use sdl3::gamepad::{Axis, Button, Gamepad};
use sdl3::joystick::JoystickId;

use super::input::Doings;

/// How long a gamepad goes on rumbling, in milliseconds, unless it is told
/// again: a host that is gone tells it nothing.
const RUMBLE_LASTS: u32 = 2_000;

/// The buttons that the gamepad of a host has. SDL knows more: paddles, a
/// touchpad to press.
const BUTTONS: [(Button, PadButton); 15] = [
    (Button::South, PadButton::South),
    (Button::East, PadButton::East),
    (Button::West, PadButton::West),
    (Button::North, PadButton::North),
    (Button::Back, PadButton::Back),
    (Button::Guide, PadButton::Guide),
    (Button::Start, PadButton::Start),
    (Button::LeftStick, PadButton::LeftStick),
    (Button::RightStick, PadButton::RightStick),
    (Button::LeftShoulder, PadButton::LeftShoulder),
    (Button::RightShoulder, PadButton::RightShoulder),
    (Button::DPadUp, PadButton::Up),
    (Button::DPadDown, PadButton::Down),
    (Button::DPadLeft, PadButton::Left),
    (Button::DPadRight, PadButton::Right),
];

const AXES: [Axis; 6] = [
    Axis::LeftX,
    Axis::LeftY,
    Axis::RightX,
    Axis::RightY,
    Axis::TriggerLeft,
    Axis::TriggerRight,
];

/// The gamepads that the host knows of, while the window controls it.
pub(super) struct Pads {
    /// None where SDL has no gamepads.
    system: Option<GamepadSubsystem>,
    taken: [Option<Taken>; PadSlot::COUNT],
    /// Whether the window controls the host.
    controls: bool,
    /// Whether what is done on them is for the window: not while it has
    /// lost the focus.
    has_focus: bool,
}

/// A gamepad that has a slot.
struct Taken {
    pad: Gamepad,
    id: JoystickId,
    /// How it is held, as far as SDL has said.
    held: Pad,
}

impl Pads {
    /// Those that `system` finds.
    pub(super) fn of(system: Option<GamepadSubsystem>) -> Self {
        Self {
            system,
            taken: Default::default(),
            controls: false,
            has_focus: true,
        }
    }

    /// Takes note of whether the window `controls` its host. While it does,
    /// gamepads have slots, which `doings` tells of.
    pub(super) fn follow(&mut self, controls: bool, doings: &mut Doings) {
        self.controls = controls;
        if controls {
            self.take_in(doings);
        } else {
            self.stop_rumbling();
            self.taken = Default::default();
        }
    }

    /// Learns from `event` what the user did with their gamepads, and tells
    /// `doings`.
    pub(super) fn learn(&mut self, event: &Event, doings: &mut Doings) {
        if !self.controls {
            return;
        }
        match *event {
            Event::GamepadAdded { .. } => self.take_in(doings),
            Event::GamepadRemoved { which, .. } => {
                if let Some(slot) = self.slot_of(which) {
                    self.taken[slot.index()] = None;
                    doings.add(Input::Pad(slot, None));
                    // One that found no slot may have this one.
                    self.take_in(doings);
                }
            }
            Event::GamepadButtonDown { which, button, .. } => {
                self.press(which, button, true, doings);
            }
            Event::GamepadButtonUp { which, button, .. } => {
                self.press(which, button, false, doings);
            }
            Event::GamepadAxisMotion {
                which, axis, value, ..
            } => self.change(which, |held| moved(held, axis, value), doings),
            // The host is told that nothing is held by the window's letting
            // go.
            Event::Window {
                win_event: WindowEvent::FocusLost,
                ..
            } => {
                self.has_focus = false;
                self.stop_rumbling();
                for taken in self.taken.iter_mut().flatten() {
                    taken.held = Pad::default();
                }
            }
            Event::Window {
                win_event: WindowEvent::FocusGained,
                ..
            } => {
                self.has_focus = true;
                self.tell_what_is_held(doings);
            }
            _ => {}
        }
    }

    /// Has the gamepad at `slot` rumble, if the window has the focus: one
    /// that was put down is not to walk over the table.
    pub(super) fn rumble(&mut self, slot: PadSlot, strength: Rumble) {
        if let Some(taken) = &mut self.taken[slot.index()]
            && self.has_focus
        {
            rumble(&mut taken.pad, strength);
        }
    }

    fn stop_rumbling(&mut self) {
        for taken in self.taken.iter_mut().flatten() {
            rumble(&mut taken.pad, Rumble::default());
        }
    }

    /// Gives each gamepad that has none a slot, as long as there are any.
    fn take_in(&mut self, doings: &mut Doings) {
        let Some(system) = &self.system else {
            return;
        };
        let found = system.gamepads().unwrap_or_else(|error| {
            tracing::warn!(%error, "the gamepads of this machine are not known");
            Vec::new()
        });
        for id in found {
            if self.slot_of(id).is_some() {
                continue;
            }
            let free = |slot: &PadSlot| self.taken[slot.index()].is_none();
            let Some(slot) = PadSlot::ALL.into_iter().find(free) else {
                tracing::debug!("a gamepad is left out: the host has as many as it may");
                return;
            };
            let pad = match system.open(id) {
                Ok(pad) => pad,
                Err(error) => {
                    tracing::warn!(%error, "a gamepad cannot be used");
                    continue;
                }
            };
            tracing::info!(
                name = pad.name(),
                slot = slot.number(),
                "a gamepad is for the host"
            );
            let held = if self.has_focus {
                held(&pad)
            } else {
                Pad::default()
            };
            self.taken[slot.index()] = Some(Taken { pad, id, held });
            doings.add(Input::Pad(slot, Some(held)));
        }
    }

    /// Tells `doings` what is held already on each gamepad, on which the
    /// host was told that nothing is.
    fn tell_what_is_held(&mut self, doings: &mut Doings) {
        for slot in PadSlot::ALL {
            if let Some(taken) = &mut self.taken[slot.index()] {
                taken.held = held(&taken.pad);
                if !taken.held.is_at_rest() {
                    doings.add(Input::Pad(slot, Some(taken.held)));
                }
            }
        }
    }

    fn press(&mut self, id: JoystickId, button: Button, down: bool, doings: &mut Doings) {
        let Some(&(_, button)) = BUTTONS.iter().find(|(known, _)| *known == button) else {
            return;
        };
        let pressed = |held: Pad| Pad {
            buttons: held.buttons.with(button, down),
            ..held
        };
        self.change(id, pressed, doings);
    }

    /// Tells `doings` how the gamepad `id` is held after `change`, if it has
    /// a slot and what is done on it is for the window.
    fn change(&mut self, id: JoystickId, change: impl FnOnce(Pad) -> Pad, doings: &mut Doings) {
        let Some(slot) = self.slot_of(id).filter(|_| self.has_focus) else {
            return;
        };
        if let Some(taken) = &mut self.taken[slot.index()] {
            let held = change(taken.held);
            if held != taken.held {
                taken.held = held;
                doings.add(Input::Pad(slot, Some(held)));
            }
        }
    }

    fn slot_of(&self, id: JoystickId) -> Option<PadSlot> {
        let has_it = |slot: &PadSlot| {
            let taken = self.taken[slot.index()].as_ref();
            taken.is_some_and(|taken| taken.id == id)
        };
        PadSlot::ALL.into_iter().find(has_it)
    }
}

impl fmt::Debug for Pads {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pads")
            .field("controls", &self.controls)
            .field("has_focus", &self.has_focus)
            .finish_non_exhaustive()
    }
}

/// How `pad` is held now.
fn held(pad: &Gamepad) -> Pad {
    let pressed = BUTTONS.iter().filter(|(button, _)| pad.button(*button));
    let buttons = pressed.fold(PadButtons::default(), |buttons, (_, button)| {
        buttons.with(*button, true)
    });
    AXES.into_iter().fold(
        Pad {
            buttons,
            ..Pad::default()
        },
        |held, axis| moved(held, axis, pad.axis(axis)),
    )
}

/// `held`, with `axis` at `value`. SDL counts down and to the right as more.
fn moved(held: Pad, axis: Axis, value: i16) -> Pad {
    let Pad { left, right, .. } = held;
    match axis {
        Axis::LeftX => Pad {
            left: Stick { x: value, ..left },
            ..held
        },
        Axis::LeftY => Pad {
            left: Stick { y: value, ..left },
            ..held
        },
        Axis::RightX => Pad {
            right: Stick { x: value, ..right },
            ..held
        },
        Axis::RightY => Pad {
            right: Stick { y: value, ..right },
            ..held
        },
        Axis::TriggerLeft => Pad {
            left_trigger: pulled(value),
            ..held
        },
        Axis::TriggerRight => Pad {
            right_trigger: pulled(value),
            ..held
        },
    }
}

/// How far a trigger is pulled that SDL says is at `value`: from 0 to the
/// most the type holds.
fn pulled(value: i16) -> u8 {
    // The upper 8 of its 15 bits. Below nought there is nothing to pull.
    u8::try_from(value.max(0) >> 7).unwrap_or(u8::MAX)
}

fn rumble(pad: &mut Gamepad, Rumble { strong, weak }: Rumble) {
    // Many a gamepad has no motors, and does not say so before.
    let _ = pad.set_rumble(strong, weak, RUMBLE_LASTS);
}

#[cfg(test)]
mod tests;
