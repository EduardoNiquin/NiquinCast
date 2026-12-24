//! The pointer of a Linux desktop, through its portal and the protocol of
//! libei.
//!
//! On Wayland a program cannot move the pointer unless the desktop lets it.
//! This injector asks the portal for remote control, which makes the
//! desktop ask its user the first time. The desktop then hands out a socket
//! on which it takes input from this program alone, and offers a pointer
//! that goes where it is told, on any display.
//!
//! # Threads
//!
//! Whoever moves the pointer writes to the desktop on their own thread. A
//! second thread reads what the desktop says, to know whether there is a
//! pointer to move at the moment. A third carries the few messages
//! exchanged with the portal.

mod desk;
mod portal;

use std::path::Path;

use self::desk::Desk;
use self::portal::Allowed;
use crate::{Injector, InputError, Point};

/// Moves the pointer of a desktop whose user agreed to it.
#[derive(Debug)]
pub(super) struct LibeiInjector {
    // Declared in the order they have to end: first the connection, then
    // the session it belongs to.
    desk: Desk,
    _allowed: Allowed,
}

impl LibeiInjector {
    /// Asks the desktop for its pointer.
    ///
    /// The desktop asks its user, and this call waits for the answer. The
    /// answer is remembered in the file `memory`, so that the pointer is
    /// handed over the next time without a question.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Refused`] when the user says no, and another
    /// [`InputError`] when the portal cannot be reached or offers no
    /// pointer.
    pub(super) fn open(memory: &Path) -> Result<Self, InputError> {
        let (allowed, socket) = Allowed::ask(memory)?;
        Ok(Self {
            desk: Desk::reached_through(socket)?,
            _allowed: allowed,
        })
    }
}

impl Injector for LibeiInjector {
    fn move_pointer(&mut self, place: Point) -> Result<(), InputError> {
        self.desk.move_pointer(place)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    #[ignore = "moves the pointer of this desktop, to the place named by CAST_POINTER_TO"]
    fn the_pointer_of_this_desktop_is_moved() {
        let memory = PathBuf::from(std::env::var_os("CAST_POINTER_MEMORY").unwrap());
        let place = std::env::var("CAST_POINTER_TO").unwrap();
        let (x, y) = place.split_once(',').unwrap();
        let place = Point {
            x: x.parse().unwrap(),
            y: y.parse().unwrap(),
        };

        let mut injector = LibeiInjector::open(&memory).unwrap();
        injector.move_pointer(place).unwrap();

        // Gone at once, it might take the move with it.
        thread::sleep(Duration::from_millis(50));
    }
}
