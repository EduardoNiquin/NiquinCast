//! The pointer and the keyboard of a Linux desktop, through its portal and
//! the protocol of libei.
//!
//! On Wayland a program cannot act as the user unless the desktop lets it.
//! This injector asks the portal for remote control, which makes the
//! desktop ask its user the first time. The desktop then hands out a socket
//! on which it takes input from this program alone, and offers a pointer
//! that goes where it is told, on any display, one that goes as far as it is
//! told, and a keyboard.
//!
//! # Threads
//!
//! Whoever acts writes to the desktop on their own thread. A second thread
//! reads what the desktop says, to know what it accepts input from at the
//! moment. A third carries the few messages exchanged with the portal.

mod codes;
mod desk;
mod device;
mod offer;
mod portal;

use std::path::Path;

use self::desk::Desk;
pub(super) use self::offer::offered;
use self::portal::Allowed;
use crate::{Action, Injector, InputError};

/// Acts on a desktop whose user agreed to it.
#[derive(Debug)]
pub(super) struct LibeiInjector {
    // Declared in the order they have to end: first the connection, then
    // the session it belongs to.
    desk: Desk,
    _allowed: Allowed,
}

impl LibeiInjector {
    /// Asks the desktop for its pointer and its keyboard.
    ///
    /// The desktop asks its user, and this call waits for the answer. The
    /// answer is remembered in the file `memory`, so that both are handed
    /// over the next time without a question.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Refused`] when the user says no to either, and
    /// another [`InputError`] when the portal cannot be reached or does not
    /// offer both.
    pub(super) fn open(memory: &Path) -> Result<Self, InputError> {
        let (allowed, socket) = Allowed::ask(memory)?;
        Ok(Self {
            desk: Desk::reached_through(socket)?,
            _allowed: allowed,
        })
    }
}

impl Injector for LibeiInjector {
    fn inject(&mut self, action: Action) -> Result<bool, InputError> {
        self.desk.inject(action)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::thread;
    use std::time::Duration;

    use cast_frame::{Button, Key, Switch, Wheel};

    use super::*;
    use crate::Point;

    /// Goes to the place in `CAST_POINTER_TO`, such as `100,200`, clicks
    /// there, turns the wheel by a notch and back, and types an `a`, or what
    /// the layout has in its place: into whatever is there.
    #[test]
    #[ignore = "clicks, scrolls and types on this desktop, at the place named by CAST_POINTER_TO"]
    fn this_desktop_is_clicked_and_typed_on() {
        let memory = PathBuf::from(std::env::var_os("CAST_POINTER_MEMORY").unwrap());
        let place = std::env::var("CAST_POINTER_TO").unwrap();
        let (x, y) = place.split_once(',').unwrap();
        let place = Point {
            x: x.parse().unwrap(),
            y: y.parse().unwrap(),
        };
        let button = Switch::Button(Button::Left);
        let key = Switch::Key(Key(0x04));
        let turned = |down| Action::Scroll(Wheel { right: 0, down });

        let mut injector = LibeiInjector::open(&memory).unwrap();
        for action in [
            Action::MoveTo(place),
            Action::Press(button),
            Action::Release(button),
            turned(Wheel::NOTCH),
            turned(-Wheel::NOTCH),
            Action::Press(key),
            Action::Release(key),
        ] {
            assert!(injector.inject(action).unwrap(), "{action:?} was left out");
            // Slowly enough to be seen. Gone at once at the end, it might
            // take the last with it.
            thread::sleep(Duration::from_millis(200));
        }
    }
}
