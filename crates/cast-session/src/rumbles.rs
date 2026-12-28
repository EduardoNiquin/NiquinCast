//! How strongly the gamepads of a client are to rumble, on its way from one
//! thread to another.

use std::sync::{Mutex, MutexGuard, PoisonError};

use cast_frame::{PadSlot, Rumble};

/// What was last said of each gamepad, until somebody takes it.
///
/// Only the newest counts, but for a knock that is over before it was taken:
/// that is felt all the same. The strongest that was said since the last
/// time is taken first, and the newest the next time.
#[derive(Debug, Default)]
pub(crate) struct Rumbles([Mutex<Waiting>; PadSlot::COUNT]);

#[derive(Debug, Default)]
struct Waiting {
    newest: Rumble,
    /// The strongest since the last time it was taken, if anything was
    /// said since.
    strongest: Option<Rumble>,
}

impl Rumbles {
    /// Takes note that the gamepad at `slot` is to rumble like this from now
    /// on.
    pub(crate) fn say(&self, slot: PadSlot, rumble: Rumble) {
        let mut waiting = self.at(slot);
        waiting.newest = rumble;
        let before = waiting.strongest.unwrap_or_default();
        waiting.strongest = Some(rumble.or_stronger(before));
    }

    /// Takes how the gamepad at `slot` is to rumble from now on, if there is
    /// anything new.
    pub(crate) fn take(&self, slot: PadSlot) -> Option<Rumble> {
        let mut waiting = self.at(slot);
        let taken = waiting.strongest?;
        waiting.strongest = (taken != waiting.newest).then_some(waiting.newest);
        Some(taken)
    }

    fn at(&self, slot: PadSlot) -> MutexGuard<'_, Waiting> {
        // Every change leaves it consistent, so it is usable even if a
        // thread panicked while holding it.
        self.0[slot.index()]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOT: PadSlot = PadSlot::ALL[1];

    const fn rumble(strong: u16, weak: u16) -> Rumble {
        Rumble { strong, weak }
    }

    #[test]
    fn what_was_said_is_taken_once_even_if_it_is_what_was_said_before() {
        let rumbles = Rumbles::default();
        assert_eq!(rumbles.take(SLOT), None);

        for _ in 0..2 {
            rumbles.say(SLOT, rumble(5, 0));

            assert_eq!(rumbles.take(PadSlot::ALL[0]), None);
            assert_eq!(rumbles.take(SLOT), Some(rumble(5, 0)));
            assert_eq!(rumbles.take(SLOT), None);
        }
    }

    #[test]
    fn a_knock_that_was_over_before_it_was_taken_is_felt_and_ends() {
        let rumbles = Rumbles::default();

        for said in [rumble(0, 3), rumble(9, 1), Rumble::default()] {
            rumbles.say(SLOT, said);
        }

        assert_eq!(rumbles.take(SLOT), Some(rumble(9, 3)));
        assert_eq!(rumbles.take(SLOT), Some(Rumble::default()));
        assert_eq!(rumbles.take(SLOT), None);
    }
}
