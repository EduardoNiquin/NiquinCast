//! What the user does to the picture in the window.

use std::collections::{BTreeSet, HashSet, VecDeque};

use cast_frame::{Button, Input, Key, Motion, Place, Size, Switch, Wheel};
use sdl3::event::{Event, WindowEvent};
use sdl3::keyboard::Scancode;
use sdl3::mouse::MouseButton;
use sdl3::render::WindowCanvas;

use super::command;

/// What the user did to the picture, until somebody asks for it.
#[derive(Debug, Default)]
pub(super) struct Doings {
    done: VecDeque<Input>,
    /// The buttons that were pressed over the picture and are still down.
    held: BTreeSet<Button>,
    /// The keys whose press the client kept for itself, and which are still
    /// down.
    kept: HashSet<Scancode>,
    /// How far the wheel was turned beyond what was told, and how far the
    /// mouse was moved.
    turned: Untold,
    moved: Untold,
}

impl Doings {
    /// Forgets what nobody asked for.
    pub(super) fn forget(&mut self) {
        self.done.clear();
    }

    /// Adds what the user did elsewhere than on the picture.
    pub(super) fn add(&mut self, input: Input) {
        self.done.push_back(input);
    }

    /// What the user did next, if that was not handed out yet.
    pub(super) fn next(&mut self) -> Option<Input> {
        self.done.pop_front()
    }

    /// Learns from `event` what the user did, to a picture of `size` that
    /// `canvas` shows: before the first one there is nothing to point at.
    /// While the mouse `is_held` in the window, it is moved and points at
    /// nothing. Says whether the pointer is over the picture now, if it
    /// moved or something was done with it there.
    pub(super) fn learn(
        &mut self,
        event: &Event,
        canvas: &WindowCanvas,
        size: Option<Size>,
        is_held: bool,
    ) -> Option<bool> {
        match *event {
            Event::KeyDown {
                scancode: Some(key),
                keymod,
                repeat: false,
                ..
            } => {
                if command::is_kept(key, keymod) {
                    self.kept.insert(key);
                } else {
                    self.done.extend(switch(key).map(Input::Down));
                }
            }
            // By then the keys it was pressed with may be up.
            Event::KeyUp {
                scancode: Some(key),
                ..
            } => {
                if !self.kept.remove(&key) {
                    self.done.extend(switch(key).map(Input::Up));
                }
            }
            // SDL lets go of the keys by itself then, and not of the
            // buttons.
            Event::Window {
                win_event: WindowEvent::FocusLost,
                ..
            } => {
                self.held.clear();
                self.done.push_back(Input::LetGo);
            }
            // By what the mouse counts, whatever size the picture has here.
            Event::MouseMotion { xrel, yrel, .. } if is_held => self.motion(xrel, yrel),
            _ if event.is_mouse() && is_held => return self.mouse(event, None),
            _ if event.is_mouse() => {
                // In the pixels of the picture, which SDL knows how it has
                // scaled and moved.
                return self.mouse(&event.get_converted_coords(canvas)?, Some(size?));
            }
            _ => {}
        }
        None
    }

    /// Learns from an `event` of the mouse, whose places are in pixels of a
    /// picture of `size`, or mean nothing where there is none.
    fn mouse(&mut self, event: &Event, size: Option<Size>) -> Option<bool> {
        let is_beside =
            |x: f32, y: f32| size.is_some_and(|size| Place::at(x.into(), y.into(), size).is_none());
        match *event {
            Event::MouseMotion { x, y, .. } => {
                self.point(x, y, size);
                return Some(!is_beside(x, y));
            }
            Event::MouseButtonDown {
                mouse_btn, x, y, ..
            } => {
                // A click beside the picture is not for it.
                if is_beside(x, y) {
                    return None;
                }
                let button = button(mouse_btn)?;
                self.point(x, y, size);
                self.held.insert(button);
                self.done.push_back(Input::Down(Switch::Button(button)));
                return Some(true);
            }
            Event::MouseButtonUp {
                mouse_btn, x, y, ..
            } => {
                let button = button(mouse_btn)?;
                if self.held.contains(&button) {
                    self.point(x, y, size);
                    self.held.remove(&button);
                    self.done.push_back(Input::Up(Switch::Button(button)));
                }
            }
            Event::MouseWheel {
                x,
                y,
                mouse_x,
                mouse_y,
                ..
            } => {
                if is_beside(mouse_x, mouse_y) {
                    return None;
                }
                // As the system of this machine means it, which is how its
                // user wants their wheel. For one who has it the other way
                // around, SDL says that this is flipped, and the numbers
                // are so already. SDL counts up as positive.
                let (right, down) = self.turned.with(x, -y, Wheel::NOTCH);
                if (right, down) != (0.0, 0.0) {
                    self.point(mouse_x, mouse_y, size);
                    self.done.push_back(Input::Wheel(wheel(right, down)));
                    return Some(true);
                }
            }
            _ => {}
        }
        None
    }

    /// Takes note that the pointer is at `x`, `y` in a picture of `size`.
    /// Outside of it, it points at nothing, unless a button is held: what is
    /// dragged past an edge goes along that edge, as at that of a screen.
    fn point(&mut self, x: f32, y: f32, size: Option<Size>) {
        let Some(size) = size else { return };
        let (x, y) = (x.into(), y.into());
        let place = if self.held.is_empty() {
            Place::at(x, y, size)
        } else {
            Place::nearest(x, y, size)
        };
        self.done.extend(place.map(Input::Pointer));
    }

    /// Takes note that the mouse was moved by so many counts.
    fn motion(&mut self, right: f32, down: f32) {
        let (right, down) = self.moved.with(right, down, Motion::COUNT);
        if (right, down) != (0.0, 0.0) {
            self.done.push_back(Input::Motion(motion(right, down)));
        }
    }
}

/// How far something went that was too little to be told, to the right and
/// down, in the parts it is told in: it counts with what comes next. A
/// touchpad, and a mouse of high resolution, go by less than one of what
/// SDL counts in at a time.
#[derive(Debug, Default)]
struct Untold {
    right: f64,
    down: f64,
}

impl Untold {
    /// How far that is with `right` and `down` more, of which each is so many
    /// `parts`: in whole ones, which are told now.
    fn with(&mut self, right: f32, down: f32, parts: i16) -> (f64, f64) {
        let add = |untold: &mut f64, more: f32| {
            let all = *untold + f64::from(more) * f64::from(parts);
            let told = all.round();
            *untold = all - told;
            told
        };
        (add(&mut self.right, right), add(&mut self.down, down))
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "what is cast is a whole number, and one no hand can turn a wheel by is cut off"
)]
const fn wheel(right: f64, down: f64) -> Wheel {
    Wheel {
        right: right as i16,
        down: down as i16,
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "what is cast is a whole number, and one no hand can move a mouse by is cut off"
)]
const fn motion(right: f64, down: f64) -> Motion {
    Motion {
        right: right as i32,
        down: down as i32,
    }
}

/// What SDL calls `key`, unless it is one that hosts do not know.
///
/// SDL's numbers are those of the USB HID usages of a keyboard. It has some
/// of its own beyond them, for keys that are on another page there, such as
/// those of a media player.
fn switch(key: Scancode) -> Option<Switch> {
    let usage = u8::try_from(key.to_i32()).ok()?;
    Some(Switch::Key(Key(usage)))
}

/// The button that SDL calls `button`, unless it is one more than hosts
/// know.
const fn button(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Right => Some(Button::Right),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::X1 => Some(Button::Back),
        MouseButton::X2 => Some(Button::Forward),
        MouseButton::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use sdl3::keyboard::{Keycode, Mod};
    use sdl3::mouse::{MouseState, MouseWheelDirection};

    use super::super::tests::{InMemory, quarters};
    use super::*;
    use crate::Renderer;

    /// The picture fills the middle of a window twice as tall, at four
    /// times its size: from 16 to 48 of its 64 rows.
    const PICTURE: Size = Size::new(16, 8);

    fn window_with_a_picture() -> InMemory {
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        renderer
            .present(&quarters(PICTURE, [[0; 3]; 4], 0))
            .unwrap();
        // What the window learned as it opened is not the user's doing.
        renderer.attend().unwrap();
        renderer
    }

    /// Lets the window notice `events`, and returns what it says the user
    /// did.
    fn learned(renderer: &mut InMemory, events: &[fn(u32) -> Event]) -> Vec<Input> {
        let queue = sdl3::init().unwrap().event().unwrap();
        for event in events {
            queue.push_event(event(renderer.window_id())).unwrap();
        }
        renderer.attend().unwrap();
        std::iter::from_fn(|| renderer.input()).collect()
    }

    fn moved(window_id: u32, x: f32, y: f32) -> Event {
        Event::MouseMotion {
            timestamp: 0,
            window_id,
            which: 0,
            mousestate: MouseState::from_sdl_state(0),
            x,
            y,
            xrel: 0.0,
            yrel: 0.0,
        }
    }

    fn pressed(window_id: u32, mouse_btn: MouseButton, x: f32, y: f32) -> Event {
        Event::MouseButtonDown {
            timestamp: 0,
            window_id,
            which: 0,
            mouse_btn,
            clicks: 1,
            x,
            y,
        }
    }

    fn released(window_id: u32, mouse_btn: MouseButton, x: f32, y: f32) -> Event {
        Event::MouseButtonUp {
            timestamp: 0,
            window_id,
            which: 0,
            mouse_btn,
            clicks: 1,
            x,
            y,
        }
    }

    /// The wheel turned over the middle of the picture.
    fn turned(window_id: u32, x: f32, y: f32, direction: MouseWheelDirection) -> Event {
        Event::MouseWheel {
            timestamp: 0,
            window_id,
            which: 0,
            x,
            y,
            direction,
            mouse_x: 32.0,
            mouse_y: 32.0,
            integer_x: 0,
            integer_y: 0,
        }
    }

    fn key_down(window_id: u32, scancode: Scancode, repeat: bool) -> Event {
        Event::KeyDown {
            timestamp: 0,
            window_id,
            // What it writes here, which nobody should go by.
            keycode: Some(Keycode::Q),
            scancode: Some(scancode),
            keymod: Mod::empty(),
            repeat,
            which: 0,
            raw: 0,
        }
    }

    fn key_up(window_id: u32, scancode: Scancode) -> Event {
        Event::KeyUp {
            timestamp: 0,
            window_id,
            keycode: Some(Keycode::Q),
            scancode: Some(scancode),
            keymod: Mod::empty(),
            repeat: false,
            which: 0,
            raw: 0,
        }
    }

    fn focus_lost(window_id: u32) -> Event {
        Event::Window {
            timestamp: 0,
            window_id,
            win_event: WindowEvent::FocusLost,
        }
    }

    /// The place in the picture at pixel `x`, `y` of it.
    fn at(x: f64, y: f64) -> Input {
        Input::Pointer(Place::at(x, y, PICTURE).unwrap())
    }

    const LEFT: Switch = Switch::Button(Button::Left);

    #[test]
    fn a_click_is_told_in_order_with_the_places_around_it() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| moved(id, 8.0, 20.0),
                |id| pressed(id, MouseButton::Left, 12.0, 20.0),
                |id| moved(id, 32.0, 32.0),
                |id| released(id, MouseButton::Left, 36.0, 32.0),
            ],
        );

        let expected = [
            at(2.0, 1.0),
            at(3.0, 1.0),
            Input::Down(LEFT),
            at(8.0, 4.0),
            at(9.0, 4.0),
            Input::Up(LEFT),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn every_button_is_told_as_what_it_is() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| pressed(id, MouseButton::Left, 32.0, 32.0),
                |id| pressed(id, MouseButton::Right, 32.0, 32.0),
                |id| pressed(id, MouseButton::Middle, 32.0, 32.0),
                |id| pressed(id, MouseButton::X1, 32.0, 32.0),
                |id| pressed(id, MouseButton::X2, 32.0, 32.0),
            ],
        );

        let down = |button| Input::Down(Switch::Button(button));
        let told: Vec<_> = told
            .into_iter()
            .filter(|input| !matches!(input, Input::Pointer(_)))
            .collect();
        let expected = [
            Button::Left,
            Button::Right,
            Button::Middle,
            Button::Back,
            Button::Forward,
        ];
        assert_eq!(told, expected.map(down));
    }

    #[test]
    fn what_is_done_beside_the_picture_is_not_told() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| moved(id, 32.0, 8.0),
                |id| pressed(id, MouseButton::Left, 32.0, 8.0),
                // Let go of over the picture, it was still pressed outside.
                |id| released(id, MouseButton::Left, 32.0, 32.0),
            ],
        );

        assert_eq!(told, []);
    }

    #[test]
    fn what_is_dragged_past_an_edge_goes_along_it() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| pressed(id, MouseButton::Left, 32.0, 32.0),
                |id| moved(id, 40.0, 60.0),
                |id| released(id, MouseButton::Left, 44.0, 2.0),
                |id| moved(id, 48.0, 2.0),
            ],
        );

        let expected = [
            at(8.0, 4.0),
            Input::Down(LEFT),
            at(10.0, 7.0),
            at(11.0, 0.0),
            Input::Up(LEFT),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn nothing_is_pointed_at_before_there_is_a_picture_but_keys_are_told() {
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        renderer.attend().unwrap();

        let told = learned(
            &mut renderer,
            &[
                |id| moved(id, 32.0, 32.0),
                |id| pressed(id, MouseButton::Left, 32.0, 32.0),
                |id| turned(id, 0.0, 1.0, MouseWheelDirection::Normal),
                |id| key_down(id, Scancode::A, false),
            ],
        );

        assert_eq!(told, [Input::Down(Switch::Key(Key(0x04)))]);
    }

    /// The turns of the wheel in `told`.
    fn turns(told: Vec<Input>) -> Vec<(i16, i16)> {
        told.into_iter()
            .filter_map(|input| match input {
                Input::Wheel(Wheel { right, down }) => Some((right, down)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_notch_is_a_notch_in_the_direction_its_system_gives_it() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                // Towards the user: they want to see what is further down.
                |id| turned(id, 0.0, -1.0, MouseWheelDirection::Normal),
                |id| turned(id, 1.0, 0.0, MouseWheelDirection::Normal),
                // The same number means the same, however the hand moved.
                |id| turned(id, 0.0, -1.0, MouseWheelDirection::Flipped),
            ],
        );

        assert_eq!(turns(told), [(0, 120), (120, 0), (0, 120)]);
    }

    #[test]
    fn parts_of_a_notch_add_up() {
        let mut renderer = window_with_a_picture();

        // A 300th of a notch is less than can be told.
        let a_little: fn(u32) -> Event =
            |id| turned(id, 0.0, 1.0 / 300.0, MouseWheelDirection::Normal);
        let told = learned(&mut renderer, &[a_little; 300]);

        let turns = turns(told);
        assert!(turns.len() < 300);
        assert_eq!(turns.iter().map(|(_, down)| down).sum::<i16>(), -120);
    }

    #[test]
    fn a_key_is_told_by_its_place_and_not_again_when_it_repeats() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| key_down(id, Scancode::RShift, false),
                |id| key_down(id, Scancode::Z, false),
                |id| key_down(id, Scancode::Z, true),
                |id| key_down(id, Scancode::Z, true),
                |id| key_up(id, Scancode::Z),
                |id| key_up(id, Scancode::RShift),
            ],
        );

        let (shift, z) = (Switch::Key(Key(0xE5)), Switch::Key(Key(0x1D)));
        let expected = [
            Input::Down(shift),
            Input::Down(z),
            Input::Up(z),
            Input::Up(shift),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn a_key_that_no_keyboard_has_by_number_is_not_told() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[|id| key_down(id, Scancode::MediaPlay, false)],
        );

        assert_eq!(told, []);
    }

    /// Like [`key_down`], with Ctrl, Alt and Shift held.
    fn chord_down(window_id: u32, key: Scancode) -> Event {
        Event::KeyDown {
            timestamp: 0,
            window_id,
            keycode: Some(Keycode::Q),
            scancode: Some(key),
            keymod: Mod::LCTRLMOD | Mod::LALTMOD | Mod::LSHIFTMOD,
            repeat: false,
            which: 0,
            raw: 0,
        }
    }

    #[test]
    fn a_key_pressed_in_a_chord_is_not_told_nor_is_its_release() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| key_down(id, Scancode::X, false),
                // The last of the three goes to the host as the others do.
                |id| chord_down(id, Scancode::LShift),
                // One that asks for something, and one that does not.
                |id| chord_down(id, Scancode::S),
                |id| chord_down(id, Scancode::A),
                |id| key_up(id, Scancode::LShift),
                // Pressed before the chord, it still comes up.
                |id| key_up(id, Scancode::X),
                |id| key_up(id, Scancode::S),
                |id| key_up(id, Scancode::A),
                // The next time it is a key like any other.
                |id| key_down(id, Scancode::A, false),
                |id| key_up(id, Scancode::A),
            ],
        );

        let [x, shift, a] = [0x1B, 0xE1, 0x04].map(|usage| Switch::Key(Key(usage)));
        let expected = [
            Input::Down(x),
            Input::Down(shift),
            Input::Up(shift),
            Input::Up(x),
            Input::Down(a),
            Input::Up(a),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn the_keys_of_the_system_are_told_as_any_other() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| key_down(id, Scancode::LGui, false),
                |id| key_down(id, Scancode::LAlt, false),
                |id| key_down(id, Scancode::Tab, false),
            ],
        );

        let expected = [0xE3, 0xE2, 0x2B].map(|usage| Input::Down(Switch::Key(Key(usage))));
        assert_eq!(told, expected);
    }

    #[test]
    fn a_window_that_loses_the_focus_lets_go() {
        let mut renderer = window_with_a_picture();

        let told = learned(
            &mut renderer,
            &[
                |id| pressed(id, MouseButton::Left, 32.0, 32.0),
                |id| key_down(id, Scancode::LCtrl, false),
                focus_lost,
                // It comes up elsewhere, or is not for the picture any more.
                |id| released(id, MouseButton::Left, 32.0, 32.0),
            ],
        );

        let expected = [
            at(8.0, 4.0),
            Input::Down(LEFT),
            Input::Down(Switch::Key(Key(0xE0))),
            Input::LetGo,
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn what_nobody_asked_for_is_forgotten() {
        let mut renderer = window_with_a_picture();
        let queue = sdl3::init().unwrap().event().unwrap();
        let key = key_down(renderer.window_id(), Scancode::A, false);
        queue.push_event(key).unwrap();
        renderer.attend().unwrap();

        assert_eq!(learned(&mut renderer, &[]), []);
    }
}
