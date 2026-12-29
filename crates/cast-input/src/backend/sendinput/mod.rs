//! The pointer and the keyboard of a Windows desktop, through `SendInput`.
//!
//! Nobody is asked. Windows takes what a program puts into its input as it
//! takes what a mouse and a keyboard say, but for the windows of a program
//! with more rights than this one, the questions for an administrator and
//! the lock screen, which take nothing from it (ADR 0061).
//!
//! # Threads
//!
//! Whoever acts does so on their own thread. A second one repeats the key
//! that is held, which is for the keyboard to do on Windows, and lets go of
//! what Windows would not let go of when it was told to.
//!
//! # Units
//!
//! A point of the desktop is in pixels, whatever the scale of its display,
//! counted from the top left corner of the primary one: what a source of
//! pictures says of the display it shows. Windows is asked how its displays
//! are arranged for every place, so that it is never one of a desktop that
//! has changed.

// What needs nothing of Windows is built for the tests of any system. The
// rest is Windows' alone.
mod codes;
mod desktop;
mod event;
mod hand;
mod injector;
mod repeat;
#[cfg(test)]
mod testing;
#[cfg(target_os = "windows")]
mod user32;

/// Acts on the desktop of this machine.
///
/// # Errors
///
/// Returns [`InputError::Backend`](crate::InputError::Backend) when there is
/// no thread to be had.
#[cfg(target_os = "windows")]
pub(super) fn injector() -> Result<Box<dyn crate::Injector>, crate::InputError> {
    use self::injector::TendedHand;
    use self::user32::User32;

    Ok(Box::new(TendedHand::on(User32, User32::rhythm())?))
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use std::thread;
    use std::time::Duration;

    use cast_frame::{Button, Key, Switch, Wheel};

    use crate::{Action, Point};

    /// Goes to the place in `CAST_POINTER_TO`, such as `100,200`, clicks
    /// there, turns the wheel by a notch and back, and holds the key of `a`
    /// for a second: into whatever is there.
    #[test]
    #[ignore = "clicks, scrolls and types on this desktop, at the place named by CAST_POINTER_TO"]
    fn this_desktop_is_clicked_and_typed_on() {
        let place = std::env::var("CAST_POINTER_TO").unwrap();
        let (x, y) = place.split_once(',').unwrap();
        let place = Point {
            x: x.parse().unwrap(),
            y: y.parse().unwrap(),
        };
        let button = Switch::Button(Button::Left);
        let key = Switch::Key(Key(0x04));
        let turned = |down| Action::Scroll(Wheel { right: 0, down });

        let mut injector = super::injector().unwrap();
        for action in [
            Action::MoveTo(place),
            Action::Press(button),
            Action::Release(button),
            turned(Wheel::NOTCH),
            turned(-Wheel::NOTCH),
            Action::Press(key),
        ] {
            assert!(injector.inject(action).unwrap(), "{action:?} was left out");
            // Slowly enough to be seen.
            thread::sleep(Duration::from_millis(200));
        }
        thread::sleep(Duration::from_secs(1));
        assert!(injector.inject(Action::Release(key)).unwrap());
    }
}
