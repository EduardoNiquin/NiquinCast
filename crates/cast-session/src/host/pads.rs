//! The gamepads of a client, as the machine of its host has them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_frame::{Pad, PadSlot, Rumble};
use cast_input::Gamepads;

use crate::rumbles::Rumbles;

/// The least time between two gamepads plugged in at the same place.
///
/// Each one makes the whole system look for what was plugged in. A hand
/// takes longer to pull one out and put it back.
const PLUGGING_SPACING: Duration = Duration::from_secs(1);

/// Holds gamepads of this machine as the user of a client holds theirs.
///
/// They are unplugged when this is dropped, however the stream ended.
pub(super) struct Pads {
    /// None where this machine has no gamepads to hold, or no longer.
    machine: Option<Box<dyn Gamepads>>,
    places: [Place; PadSlot::COUNT],
    /// How strongly games have them rumble.
    rumbles: Arc<Rumbles>,
}

/// Where a gamepad may be plugged in.
#[derive(Debug, Clone, Copy, Default)]
struct Place {
    /// How the one that is there is held.
    held: Option<Pad>,
    /// When the last one was plugged in.
    plugged_in: Option<Instant>,
}

impl Pads {
    /// Those of `machine`, if it has any. What games have them do is left in
    /// `rumbles`.
    pub(super) fn of(mut machine: Option<Box<dyn Gamepads>>, rumbles: Arc<Rumbles>) -> Self {
        if let Some(machine) = &mut machine {
            let rumbles = Arc::clone(&rumbles);
            machine.on_rumble(Arc::new(move |slot, rumble| rumbles.say(slot, rumble)));
        }
        Self {
            machine,
            places: [Place::default(); PadSlot::COUNT],
            rumbles,
        }
    }

    /// Those of a machine that has none.
    #[cfg(test)]
    pub(super) fn none() -> Self {
        Self::of(None, Arc::default())
    }

    /// Has the gamepad at `slot` held as the client's is at `now`, or gone
    /// as that is.
    ///
    /// A client may say anything: one that plugs them in and out without
    /// end is given a new one no more often than [`PLUGGING_SPACING`], when
    /// it says next how it is held.
    pub(super) fn hold(&mut self, slot: PadSlot, held: Option<Pad>, now: Instant) {
        let Some(pad) = held else {
            return self.unplug(slot);
        };
        let place = &mut self.places[slot.index()];
        if place.held == Some(pad) {
            return;
        }
        let Some(machine) = &mut self.machine else {
            return;
        };
        if place.held.is_none() {
            let too_soon = |last| now.saturating_duration_since(last) < PLUGGING_SPACING;
            if place.plugged_in.is_some_and(too_soon) {
                return;
            }
            place.plugged_in = Some(now);
            tracing::debug!(
                slot = slot.number(),
                "a gamepad of the client is plugged in"
            );
        }
        place.held = Some(pad);
        if let Err(error) = machine.hold(slot, pad) {
            let error = cast_core::app::chain(&error);
            tracing::warn!(error, "the client goes on without gamepads");
            self.unplug_all();
            self.machine = None;
        }
    }

    /// Lets go of all that is held on any of them, which stay plugged in.
    pub(super) fn rest(&mut self) {
        for slot in PadSlot::ALL {
            if self.is_held(slot) {
                self.hold(slot, Some(Pad::default()), Instant::now());
            }
        }
    }

    /// Whether anything is held on any of them.
    pub(super) fn are_held(&self) -> bool {
        PadSlot::ALL.into_iter().any(|slot| self.is_held(slot))
    }

    fn is_held(&self, slot: PadSlot) -> bool {
        let held = self.places[slot.index()].held;
        held.is_some_and(|pad| !pad.is_at_rest())
    }

    fn unplug(&mut self, slot: PadSlot) {
        if self.places[slot.index()].held.take().is_some()
            && let Some(machine) = &mut self.machine
        {
            machine.unplug(slot);
            // After the last a game had to say to it.
            self.rumbles.say(slot, Rumble::default());
        }
    }

    fn unplug_all(&mut self) {
        for slot in PadSlot::ALL {
            self.unplug(slot);
        }
    }
}

impl Drop for Pads {
    fn drop(&mut self) {
        self.unplug_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::PlayedPads;

    const SLOT: PadSlot = PadSlot::ALL[0];

    fn pulled(left_trigger: u8) -> Pad {
        Pad {
            left_trigger,
            ..Pad::default()
        }
    }

    fn pads_of(machine: &PlayedPads) -> Pads {
        Pads::of(Some(Box::new(machine.clone())), Arc::default())
    }

    #[test]
    fn a_pad_is_told_only_what_is_new() {
        let machine = PlayedPads::default();
        let mut pads = pads_of(&machine);
        let now = Instant::now();

        for held in [pulled(0), pulled(0), pulled(5), pulled(5)] {
            pads.hold(SLOT, Some(held), now);
        }
        // There is none there.
        pads.hold(PadSlot::ALL[1], None, now);

        let expected = [pulled(0), pulled(5)].map(|held| (SLOT, Some(held)));
        assert_eq!(machine.told(), expected);
    }

    #[test]
    fn only_what_is_held_is_let_go_of_and_the_pads_stay() {
        let machine = PlayedPads::default();
        let mut pads = pads_of(&machine);
        let now = Instant::now();
        let other = PadSlot::ALL[1];
        pads.hold(SLOT, Some(pulled(0)), now);
        pads.hold(other, Some(pulled(5)), now);

        pads.rest();
        pads.rest();

        let expected = [
            (SLOT, Some(pulled(0))),
            (other, Some(pulled(5))),
            (other, Some(pulled(0))),
        ];
        assert_eq!(machine.told(), expected);
        assert!(!pads.are_held());
    }

    #[test]
    fn pads_that_come_and_go_without_end_are_plugged_in_once_a_second() {
        let machine = PlayedPads::default();
        let mut pads = pads_of(&machine);
        let start = Instant::now();

        // A hundred times a second, for a little more than two.
        for turn in 0..210 {
            let now = start + turn * Duration::from_millis(10);
            pads.hold(SLOT, Some(pulled(0)), now);
            pads.hold(SLOT, None, now);
        }

        let plugged = machine.told();
        let plugged = plugged.iter().filter(|(_, held)| held.is_some());
        assert_eq!(plugged.count(), 3);
    }

    #[test]
    fn a_pad_that_is_gone_no_longer_rumbles() {
        let machine = PlayedPads::default();
        let rumbles = Arc::new(Rumbles::default());
        let mut pads = Pads::of(Some(Box::new(machine.clone())), Arc::clone(&rumbles));
        let rumble = Rumble { strong: 5, weak: 5 };
        pads.hold(SLOT, Some(pulled(0)), Instant::now());

        machine.rumble(SLOT, rumble);
        assert_eq!(rumbles.take(SLOT), Some(rumble));
        drop(pads);

        assert_eq!(machine.told().last(), Some(&(SLOT, None)));
        assert_eq!(rumbles.take(SLOT), Some(Rumble::default()));
    }

    #[test]
    fn a_machine_that_fails_is_left_alone_with_none_of_its_pads_plugged_in() {
        let machine = PlayedPads::that_break_after(1);
        let mut pads = pads_of(&machine);
        let mut now = Instant::now();

        // Slowly enough for each to be plugged in anew.
        for left_trigger in 0..5 {
            pads.hold(SLOT, Some(pulled(left_trigger)), now);
            now += PLUGGING_SPACING;
        }

        assert_eq!(machine.told(), [(SLOT, Some(pulled(0))), (SLOT, None)]);
        assert!(!pads.are_held());
    }
}
