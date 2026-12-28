//! The control a client has over the machine of its host.

use std::collections::BTreeSet;
use std::time::Instant;

use cast_capture::{Capturer, Region};
use cast_frame::{Input, Place, Switch};
use cast_input::{Action, Injector, InputError, Point};

use super::asked::Asked;

/// What a client controls: the pointer, over the part of the desktop that
/// the client is shown, and the keyboard.
///
/// Whatever the client holds down is let go of when this is dropped,
/// however the stream ended: no client is there to let go of it any more.
pub(super) struct Control {
    /// None once the desktop takes no more input.
    injector: Option<Box<dyn Injector>>,
    screen: Region,
    /// Where it has asked for the pointer.
    asked: Asked,
    /// What is down on the desktop because the client pressed it.
    held: BTreeSet<Switch>,
}

impl Control {
    /// Control through `injector` over what `capturer` shows, or none when
    /// that is no part of the desktop.
    pub(super) fn over(capturer: &dyn Capturer, injector: Box<dyn Injector>) -> Option<Self> {
        let Some(screen) = capturer.region() else {
            tracing::warn!(
                "it is not known which part of the desktop is shown: the client does not control it"
            );
            return None;
        };
        Some(Self {
            injector: Some(injector),
            screen,
            asked: Asked::on(screen.size),
            held: BTreeSet::new(),
        })
    }

    /// Where the client asks for the pointer from now on.
    pub(super) fn asked(&self) -> Asked {
        self.asked.clone()
    }

    /// Does on this machine what the user of the client did.
    ///
    /// A client may say anything: what is down already is not pressed
    /// again, and what is not is not let go of.
    ///
    /// # Errors
    ///
    /// Returns an [`InputError`] when the desktop takes no more input.
    /// After that nothing is done, and that is no error: the client may not
    /// have heard yet.
    pub(super) fn act(&mut self, input: Input) -> Result<(), InputError> {
        let Some(injector) = &mut self.injector else {
            return Ok(());
        };
        let done = match input {
            Input::Pointer(place) => {
                let point = on_desktop(self.screen, place);
                self.asked.add(place, Instant::now());
                injector.inject(Action::MoveTo(point)).map(drop)
            }
            Input::Motion(motion) => injector.inject(Action::MoveBy(motion)).map(drop),
            Input::Wheel(wheel) => injector.inject(Action::Scroll(wheel)).map(drop),
            Input::Down(switch) if self.held.contains(&switch) => Ok(()),
            Input::Down(switch) => injector.inject(Action::Press(switch)).map(|pressed| {
                if pressed {
                    self.held.insert(switch);
                }
            }),
            Input::Up(switch) if self.held.remove(&switch) => {
                injector.inject(Action::Release(switch)).map(drop)
            }
            Input::Up(_) => Ok(()),
            Input::LetGo => std::mem::take(&mut self.held)
                .into_iter()
                .try_for_each(|switch| injector.inject(Action::Release(switch)).map(drop)),
        };
        if done.is_err() {
            // The desktop has let go of everything by itself.
            self.injector = None;
            self.asked.forget();
            self.held.clear();
        }
        done
    }

    /// Whether the client holds anything down.
    pub(super) fn holds_something(&self) -> bool {
        !self.held.is_empty()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // A desktop that takes no more input has let go by itself.
        let _ = self.act(Input::LetGo);
    }
}

/// The point of the desktop that a picture of `screen` shows at `place`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "a desktop is far smaller than what this loses precision at"
)]
fn on_desktop(screen: Region, place: Place) -> Point {
    let (right, down) = place.within(screen.size);
    Point {
        x: (f64::from(screen.x) + right) as f32,
        y: (f64::from(screen.y) + down) as f32,
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Button, Key, Motion, Size, Wheel};

    use super::*;
    use crate::testing::PlayedDesktop;

    const LEFT: Switch = Switch::Button(Button::Left);
    const SHIFT: Switch = Switch::Key(Key(0xE1));

    /// What a desktop does for a client whose user did `inputs`, up to
    /// where the control over it is given up.
    fn done_for(inputs: &[Input]) -> Vec<Action> {
        let desktop = PlayedDesktop::default();
        let mut control = Control::over(&desktop, Box::new(desktop.clone())).unwrap();
        for &input in inputs {
            control.act(input).unwrap();
        }
        drop(control);
        desktop.done()
    }

    #[test]
    fn what_a_client_does_is_done_in_order() {
        let place = Place { x: 0x8000, y: 0 };
        let wheel = Wheel { right: 0, down: 60 };
        let motion = Motion { right: -9, down: 1 };

        let done = done_for(&[
            Input::Pointer(place),
            Input::Down(LEFT),
            Input::Motion(motion),
            Input::Up(LEFT),
            Input::Wheel(wheel),
        ]);

        let expected = [
            Action::MoveTo(Point { x: 1_280.0, y: 0.0 }),
            Action::Press(LEFT),
            Action::MoveBy(motion),
            Action::Release(LEFT),
            Action::Scroll(wheel),
        ];
        assert_eq!(done, expected);
    }

    #[test]
    fn what_is_down_is_not_pressed_again_and_what_is_not_is_not_let_go_of() {
        let done = done_for(&[
            Input::Up(LEFT),
            Input::Down(LEFT),
            Input::Down(LEFT),
            Input::Up(LEFT),
            Input::Up(LEFT),
            Input::LetGo,
        ]);

        assert_eq!(done, [Action::Press(LEFT), Action::Release(LEFT)]);
    }

    #[test]
    fn a_client_that_lets_go_or_is_gone_leaves_nothing_down() {
        let pressed = [Input::Down(SHIFT), Input::Down(LEFT)];
        let lets_go = [&pressed[..], &[Input::LetGo]].concat();

        for inputs in [&pressed[..], &lets_go] {
            let done = done_for(inputs);

            let expected = [
                Action::Press(SHIFT),
                Action::Press(LEFT),
                Action::Release(LEFT),
                Action::Release(SHIFT),
            ];
            assert_eq!(done, expected, "after {inputs:?}");
        }
    }

    /// A desktop that has no keys, and remembers what else it did.
    struct WithoutKeys(PlayedDesktop);

    impl Injector for WithoutKeys {
        fn inject(&mut self, action: Action) -> Result<bool, InputError> {
            match action {
                Action::Press(Switch::Key(_)) => Ok(false),
                action => self.0.inject(action),
            }
        }
    }

    #[test]
    fn what_was_not_pressed_is_not_held() {
        let desktop = PlayedDesktop::default();
        let injector = WithoutKeys(desktop.clone());
        let mut control = Control::over(&desktop, Box::new(injector)).unwrap();

        control.act(Input::Down(SHIFT)).unwrap();

        assert!(!control.holds_something());
        drop(control);
        assert_eq!(desktop.done(), []);
    }

    #[test]
    fn a_place_in_the_picture_is_one_on_the_display_it_shows() {
        let screen = Region {
            x: 1_080,
            y: -40,
            size: Size::new(2_560, 1_440),
        };
        // The picture is shown at half the size.
        let shown = Size::new(1_280, 720);

        for (x, y, expected) in [
            (
                0.0,
                0.0,
                Point {
                    x: 1_080.0,
                    y: -40.0,
                },
            ),
            (
                640.0,
                360.0,
                Point {
                    x: 2_360.0,
                    y: 680.0,
                },
            ),
        ] {
            let place = Place::at(x, y, shown).unwrap();
            assert_eq!(on_desktop(screen, place), expected);
        }
    }

    #[test]
    fn the_last_pixel_of_the_picture_is_the_last_of_the_display() {
        let size = Size::new(2_560, 1_440);
        let screen = Region {
            x: 1_080,
            y: 0,
            size,
        };

        let place = Place::at(2_559.0, 1_439.0, size).unwrap();
        let Point { x, y } = on_desktop(screen, place);

        assert_eq!((x.floor(), y.floor()), (3_639.0, 1_439.0));
    }
}
