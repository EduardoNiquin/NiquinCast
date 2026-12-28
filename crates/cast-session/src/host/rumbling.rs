//! What a client is told of how its gamepads are to rumble.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_frame::{PadSlot, Rumble};

use crate::rumbles::Rumbles;

/// How often a client is told again that a gamepad goes on rumbling.
///
/// A client that is not told again lets it rest, so that a gamepad does not
/// go on by itself when its host is gone.
const REMINDER: Duration = Duration::from_secs(1);

/// Says when a client is to be told how a gamepad rumbles.
pub(super) struct Rumbling {
    rumbles: Arc<Rumbles>,
    /// What the client was told last of each that rumbles, and when.
    going_on: [Option<(Rumble, Instant)>; PadSlot::COUNT],
}

impl Rumbling {
    /// Says so of what games leave in `rumbles`.
    pub(super) fn of(rumbles: Arc<Rumbles>) -> Self {
        Self {
            rumbles,
            going_on: [None; PadSlot::COUNT],
        }
    }

    /// How strongly the gamepad at `slot` rumbles, if the client is to be
    /// told so at `now`. It counts as told then.
    pub(super) fn due(&mut self, slot: PadSlot, now: Instant) -> Option<Rumble> {
        let going_on = &mut self.going_on[slot.index()];
        let again = going_on
            .filter(|(_, told)| now.saturating_duration_since(*told) >= REMINDER)
            .map(|(rumble, _)| rumble);
        let due = self.rumbles.take(slot).or(again)?;
        *going_on = (!due.is_still()).then_some((due, now));
        Some(due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOT: PadSlot = PadSlot::ALL[2];
    const RUMBLE: Rumble = Rumble { strong: 7, weak: 0 };

    #[test]
    fn a_client_is_told_what_is_new_and_reminded_of_what_goes_on() {
        let start = Instant::now();
        let rumbles = Arc::new(Rumbles::default());
        let mut rumbling = Rumbling::of(Arc::clone(&rumbles));
        assert_eq!(rumbling.due(SLOT, start), None);

        rumbles.say(SLOT, RUMBLE);

        assert_eq!(rumbling.due(SLOT, start), Some(RUMBLE));
        assert_eq!(rumbling.due(SLOT, start + REMINDER / 2), None);
        assert_eq!(rumbling.due(SLOT, start + REMINDER), Some(RUMBLE));
        assert_eq!(rumbling.due(SLOT, start + REMINDER * 3 / 2), None);
    }

    #[test]
    fn a_client_is_told_once_that_a_gamepad_rests() {
        let start = Instant::now();
        let rumbles = Arc::new(Rumbles::default());
        let mut rumbling = Rumbling::of(Arc::clone(&rumbles));
        rumbles.say(SLOT, RUMBLE);
        rumbling.due(SLOT, start);

        rumbles.say(SLOT, Rumble::default());

        assert_eq!(rumbling.due(SLOT, start), Some(Rumble::default()));
        assert_eq!(rumbling.due(SLOT, start + 10 * REMINDER), None);
    }

    #[test]
    fn the_reminder_is_the_one_the_protocol_document_gives() {
        assert_eq!(REMINDER, Duration::from_secs(1));
    }
}
