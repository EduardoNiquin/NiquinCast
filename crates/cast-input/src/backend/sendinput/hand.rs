//! What the hand of a user does, told to Windows, and what it holds down
//! there.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use cast_frame::{Button, Motion, Switch, Wheel};

use super::codes::{self, BREAK, CONTROL};
use super::desktop::WholeDesktop;
use super::event::{Contact, Event, Stroke};
use super::repeat::{Repeat, Rhythm};
use crate::Action;

/// How long after Windows refused to let go of something it is asked again.
/// It does not say when it would agree.
const RETRY_AFTER: Duration = Duration::from_millis(100);

/// The input of Windows, and what has to be known of it.
pub(super) trait Windows {
    /// All displays together, as they are now.
    fn desktop(&self) -> WholeDesktop;

    /// Whether the user has swapped the left and the right button of the
    /// mouse.
    fn has_swapped_buttons(&self) -> bool;

    /// Puts `event` into the input, as if it came from a mouse or a
    /// keyboard.
    fn take(&mut self, event: Event) -> Result<(), Refused>;
}

/// Windows did not take an event.
#[derive(Debug, thiserror::Error)]
#[error("Windows took no input: {0}")]
pub(super) struct Refused(pub(super) String);

/// A hand on the mouse and the keyboard of a Windows machine.
#[derive(Debug)]
pub(super) struct Hand<W> {
    windows: W,
    rhythm: Rhythm,
    /// What is down for Windows because this hand has pressed it.
    down: BTreeMap<Switch, Down>,
    repeat: Option<Repeat>,
    /// What was moved of a count and not told yet: Windows takes whole ones.
    rest: Motion,
    /// Whether it was said that Windows refuses input.
    has_complained: bool,
}

/// Something that is down for Windows.
#[derive(Debug, Clone, Copy)]
struct Down {
    /// What was pressed for it. That comes up again, whatever would be
    /// pressed for it by now.
    contact: Contact,
    /// Whether the hand has let go of it, and Windows did not take that.
    is_owed: bool,
}

impl<W: Windows> Hand<W> {
    /// A hand that holds nothing, and whose keys repeat by `rhythm`.
    pub(super) const fn on(windows: W, rhythm: Rhythm) -> Self {
        Self {
            windows,
            rhythm,
            down: BTreeMap::new(),
            repeat: None,
            rest: Motion { right: 0, down: 0 },
            has_complained: false,
        }
    }

    /// Does `action` at `now`, and says whether Windows took it.
    pub(super) fn act(&mut self, action: Action, now: Instant) -> bool {
        self.make_good();
        match action {
            Action::MoveTo(point) => {
                let place = self.windows.desktop().place_of(point);
                place.is_some_and(|place| self.tell(Event::Place(place)))
            }
            Action::MoveBy(motion) => self.move_by(motion),
            Action::Scroll(wheel) => self.scroll(wheel),
            Action::Press(switch) => self.press(switch, now),
            Action::Release(switch) => self.release(switch),
        }
    }

    /// Does what is due at `now` without anybody asking for it: repeats the
    /// key that is held, and lets go of what Windows still has down.
    pub(super) fn tend(&mut self, now: Instant) {
        self.make_good();
        let due = self.repeat.as_mut();
        if let Some(contact) = due.and_then(|repeat| repeat.take(self.rhythm, now))
            && !self.tell(Event::Down(contact))
        {
            // It goes on when the key is pressed again, as something else is
            // shown now than what it was pressed for.
            self.repeat = None;
        }
    }

    /// When there is something to do again, seen from `now`, if nobody asks
    /// for anything before.
    pub(super) fn due(&self, now: Instant) -> Option<Instant> {
        let retry = self.down.values().any(|down| down.is_owed);
        let retry = retry.then(|| now + RETRY_AFTER);
        let repeat = self.repeat.as_ref().map(Repeat::due);
        [retry, repeat].into_iter().flatten().min()
    }

    /// Lets go of everything.
    pub(super) fn let_go(&mut self) {
        let held: Vec<Switch> = self.down.keys().copied().collect();
        for switch in held {
            self.release(switch);
        }
    }

    fn move_by(&mut self, motion: Motion) -> bool {
        const COUNT: i32 = Motion::COUNT as i32;
        let Motion { right, down } = self.rest.and(motion);
        self.rest = Motion {
            right: right % COUNT,
            down: down % COUNT,
        };
        let (right, down) = (right / COUNT, down / COUNT);
        (right, down) == (0, 0) || self.tell(Event::Motion { right, down })
    }

    /// Tells how far the wheel was turned in parts of a notch, as a wheel of
    /// high resolution does: a program adds them up, or leaves them out.
    fn scroll(&mut self, Wheel { right, down }: Wheel) -> bool {
        let up = down == 0 || self.tell(Event::WheelUp(-i32::from(down)));
        let right = right == 0 || self.tell(Event::WheelRight(right.into()));
        up && right
    }

    fn press(&mut self, switch: Switch, now: Instant) -> bool {
        let Some(contact) = self.contact_for(switch) else {
            return false;
        };
        let pressed = self.tell(Event::Down(contact));
        if pressed {
            let is_owed = false;
            self.down.insert(switch, Down { contact, is_owed });
            if matches!(switch, Switch::Key(_)) {
                self.repeat = Repeat::of(switch, contact, self.rhythm, now);
            }
        }
        pressed
    }

    fn release(&mut self, switch: Switch) -> bool {
        self.repeat = self.repeat.take().filter(|repeat| !repeat.is_of(switch));
        let Some(&Down { contact, .. }) = self.down.get(&switch) else {
            return false;
        };
        let released = self.tell(Event::Up(contact));
        if released {
            self.down.remove(&switch);
        } else {
            let is_owed = true;
            self.down.insert(switch, Down { contact, is_owed });
        }
        released
    }

    /// Lets go of what Windows would not let go of before.
    fn make_good(&mut self) {
        let windows = &mut self.windows;
        self.down
            .retain(|_, down| !(down.is_owed && windows.take(Event::Up(down.contact)).is_ok()));
    }

    /// What to press for `switch`, or none if Windows has no such key.
    fn contact_for(&self, switch: Switch) -> Option<Contact> {
        Some(match switch {
            Switch::Button(button) => Contact::Button(self.place_of(button)),
            Switch::Key(key) => match codes::of_key(key)? {
                Stroke::Pause if self.holds_control() => Contact::Key(BREAK),
                stroke => Contact::Key(stroke),
            },
        })
    }

    /// Which button of the mouse does what `button` is for.
    fn place_of(&self, button: Button) -> Button {
        match button {
            Button::Left if self.windows.has_swapped_buttons() => Button::Right,
            Button::Right if self.windows.has_swapped_buttons() => Button::Left,
            other => other,
        }
    }

    fn holds_control(&self) -> bool {
        let mut keys = CONTROL.into_iter().map(Switch::Key);
        keys.any(|key| self.down.contains_key(&key))
    }

    /// Tells Windows of `event`, and says whether it took it. The first
    /// refusal is said, and no other: there may be one for each thing that
    /// the user does.
    fn tell(&mut self, event: Event) -> bool {
        let Err(refused) = self.windows.take(event) else {
            return true;
        };
        if !std::mem::replace(&mut self.has_complained, true) {
            tracing::warn!(
                %refused,
                "what the client does is left out while Windows shows a window of a program with \
                 more rights than this one, a question for an administrator or the lock screen"
            );
        }
        false
    }
}

#[cfg(test)]
mod tests;
