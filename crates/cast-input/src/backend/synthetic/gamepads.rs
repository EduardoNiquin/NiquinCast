//! Gamepads that no game sees, and that a test has rumble.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cast_frame::{Pad, PadSlot, Rumble};

use super::MOST_REMEMBERED;
use crate::{Gamepads, InputError, OnRumble};

/// Remembers how its gamepads are held. A clone remembers the same, so that
/// a test can keep one and give the other away.
#[derive(Clone, Default)]
pub struct SyntheticGamepads {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    told: VecDeque<(PadSlot, Option<Pad>)>,
    on_rumble: Option<OnRumble>,
}

impl SyntheticGamepads {
    /// How each gamepad was held in turn, or that it was unplugged, oldest
    /// first: the newest 1,024.
    #[must_use]
    pub fn told(&self) -> Vec<(PadSlot, Option<Pad>)> {
        self.state().told.iter().copied().collect()
    }

    /// Has the gamepad at `slot` rumble, as a game would.
    pub fn rumble(&self, slot: PadSlot, rumble: Rumble) {
        let told = self.state().on_rumble.clone();
        if let Some(told) = told {
            told(slot, rumble);
        }
    }

    fn remember(&self, slot: PadSlot, held: Option<Pad>) {
        let told = &mut self.state().told;
        if told.len() == MOST_REMEMBERED {
            told.pop_front();
        }
        told.push_back((slot, held));
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Gamepads for SyntheticGamepads {
    fn hold(&mut self, slot: PadSlot, pad: Pad) -> Result<(), InputError> {
        self.remember(slot, Some(pad));
        Ok(())
    }

    fn unplug(&mut self, slot: PadSlot) {
        self.remember(slot, None);
    }

    fn on_rumble(&mut self, told: OnRumble) {
        self.state().on_rumble = Some(told);
    }
}

impl fmt::Debug for SyntheticGamepads {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SyntheticGamepads")
            .field("told", &self.state().told)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_remembers_how_pads_were_held_and_has_them_rumble() {
        let kept = SyntheticGamepads::default();
        let mut given: Box<dyn Gamepads> = Box::new(kept.clone());
        let felt = Arc::new(Mutex::new(Vec::new()));
        let [first, second, ..] = PadSlot::ALL;
        let rumble = Rumble { strong: 1, weak: 2 };

        // Nobody listens yet.
        kept.rumble(first, rumble);
        given.on_rumble({
            let felt = Arc::clone(&felt);
            Arc::new(move |slot, rumble| felt.lock().unwrap().push((slot, rumble)))
        });
        given.hold(first, Pad::default()).unwrap();
        given.unplug(first);
        kept.rumble(second, rumble);

        assert_eq!(kept.told(), [(first, Some(Pad::default())), (first, None)]);
        assert_eq!(*felt.lock().unwrap(), [(second, rumble)]);
    }

    #[test]
    fn the_oldest_are_forgotten() {
        let mut pads = SyntheticGamepads::default();

        for _ in 0..1_030 {
            pads.unplug(PadSlot::ALL[0]);
        }

        assert_eq!(pads.told().len(), MOST_REMEMBERED);
    }
}
