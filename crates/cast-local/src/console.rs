//! The console that a program was started in.

use cast_core::undo::{self, Changed};

use crate::backend;

/// Has clicks into the console of this program not stop it, until this is
/// dropped or the process [stops at once](cast_core::app::stop_at_once).
///
/// The shell goes on in that console, so a program begins with this only once it
/// watches for requests to stop: the system would end it with the console as it
/// is.
///
/// Whoever clicks into a console of Windows begins to select text in it, and
/// for that Windows holds up all that is written there: the next line that the
/// program logs waits until a key is pressed. A client that controls the
/// machine sees that console in its picture, and one click there would end its
/// own stream. Text is still selected from the menu of the console.
#[derive(Debug)]
#[must_use = "clicks stop this program again once it is dropped"]
pub struct ClicksIgnored {
    _console: Option<Changed>,
}

impl ClicksIgnored {
    /// Begins with that. Where there is no console, or none that a click
    /// stops, nothing changes.
    pub fn from_now_on() -> Self {
        Self {
            _console: backend::console::without_selecting()
                .map(|console| undo::at_the_end(|| console.put_back())),
        }
    }
}
