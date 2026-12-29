//! The mouse of this machine, held in the window while a program of the host
//! holds the pointer there.
//!
//! Its pointer is hidden and goes nowhere, and SDL tells how far the hand
//! moves the mouse, without end, and before the system makes a fast hand go
//! further where it tells that. SDL holds it only while the window has the
//! focus, and by itself again once that comes back.

use cast_frame::{Place, Size};
use sdl3::mouse::MouseUtil;
use sdl3::render::WindowCanvas;
use sdl3::sys::render::SDL_RenderCoordinatesToWindow;

/// Whether the window holds the mouse.
pub(super) struct HeldMouse {
    mouse: MouseUtil,
    /// Whether it is to, which a system may not let it.
    is_wanted: bool,
    is_held: bool,
}

impl HeldMouse {
    pub(super) const fn new(mouse: MouseUtil) -> Self {
        Self {
            mouse,
            is_wanted: false,
            is_held: false,
        }
    }

    /// Whether it is, so that how far it moves is what counts.
    pub(super) const fn is_held(&self) -> bool {
        self.is_held
    }

    /// Has the window of `canvas` hold it, or let go of it, by whether it is
    /// `wanted`. Says whether it was let go of just now.
    pub(super) fn follow(&mut self, wanted: bool, canvas: &WindowCanvas) -> bool {
        // Noted also when it fails: the system would say the same each time.
        if std::mem::replace(&mut self.is_wanted, wanted) == wanted {
            return false;
        }
        let window = canvas.window();
        let was_held = self.is_held;
        self.mouse.set_relative_mouse_mode(window, wanted);
        self.is_held = self.mouse.relative_mouse_mode(window);
        if self.is_held != wanted {
            tracing::warn!(
                wanted,
                error = %sdl3::get_error(),
                "the system does not let the window hold the mouse"
            );
        }
        was_held && !self.is_held
    }

    /// Has the pointer come out at `place` of a picture of `size`, which
    /// `canvas` shows, once the mouse is let go of. Says whether it will: the
    /// pointer of a user who has turned to another window is left alone.
    pub(super) fn comes_out_at(&self, place: Place, size: Size, canvas: &WindowCanvas) -> bool {
        let window = canvas.window();
        let at = window
            .has_input_focus()
            .then(|| in_window(canvas, place, size));
        let Some((x, y)) = at.flatten() else {
            return false;
        };
        // SDL only remembers it until it lets go of the mouse.
        self.mouse.warp_mouse_in_window(window, x, y);
        true
    }
}

/// Where the window of `canvas` shows `place` of a picture of `size`, in the
/// units in which windows are measured.
#[allow(
    unsafe_code,
    reason = "the bindings have no other way of asking SDL where it shows something"
)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "a picture is some thousands of pixels a side"
)]
fn in_window(canvas: &WindowCanvas, place: Place, size: Size) -> Option<(f32, f32)> {
    let (right, down) = place.within(size);
    let (mut x, mut y) = (0.0, 0.0);
    // SAFETY: the renderer lives as long as its canvas, which is borrowed,
    // and both numbers outlive the call that writes them.
    let is_known = unsafe {
        SDL_RenderCoordinatesToWindow(
            canvas.raw(),
            right as f32,
            down as f32,
            &raw mut x,
            &raw mut y,
        )
    };
    is_known.then_some((x, y))
}

#[cfg(test)]
mod tests {
    use cast_frame::{Button, Input, Motion, PointerNews, PointerShape, Switch, Wheel};
    use sdl3::event::Event;
    use sdl3::keyboard::Scancode;
    use sdl3::mouse::{MouseButton, MouseState, MouseWheelDirection};

    use super::super::tests::{InMemory, RED, point_at, press, quarters};
    use super::*;
    use crate::Renderer;

    /// The picture fills the middle of a window twice as tall, at four
    /// times its size: from 16 to 48 of its 64 rows.
    const PICTURE: Size = Size::new(16, 8);

    /// A window over which the hand is, that shows a host it controls.
    fn controlling() -> InMemory {
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        renderer.present(&quarters(PICTURE, [RED; 4], 0)).unwrap();
        renderer.controls_host(true);
        point_at(&mut renderer, 8.0, 20.0);
        told(&mut renderer);
        renderer
    }

    fn told(renderer: &mut InMemory) -> Vec<Input> {
        std::iter::from_fn(|| renderer.input()).collect()
    }

    fn at(x: f64, y: f64) -> Place {
        Place::at(x, y, PICTURE).unwrap()
    }

    fn looks() -> PointerNews {
        PointerNews::Looks(PointerShape::new(Size::new(1, 1), (0, 0), vec![255; 4]).unwrap())
    }

    /// Whether SDL holds the mouse for the window.
    fn is_held(renderer: &InMemory) -> bool {
        let held = &renderer.held_mouse;
        let by_sdl = held.mouse.relative_mouse_mode(renderer.canvas.window());
        assert_eq!(held.is_held(), by_sdl);
        by_sdl
    }

    /// Where the pointer of this machine is in the window.
    fn pointer_of(renderer: &InMemory) -> (f32, f32) {
        let state = MouseState::new(&renderer.events);
        (state.x(), state.y())
    }

    /// Lets the window notice `event`, and returns what it says the user
    /// did.
    fn learned(renderer: &mut InMemory, event: Event) -> Vec<Input> {
        let events = sdl3::init().unwrap().event().unwrap();
        events.push_event(event).unwrap();
        renderer.attend().unwrap();
        told(renderer)
    }

    /// The mouse, moved by so many counts. Where SDL says the pointer is
    /// means nothing then.
    fn moved_by(renderer: &InMemory, xrel: f32, yrel: f32) -> Event {
        Event::MouseMotion {
            timestamp: 0,
            window_id: renderer.window_id(),
            which: 0,
            mousestate: MouseState::from_sdl_state(0),
            x: 0.0,
            y: 0.0,
            xrel,
            yrel,
        }
    }

    fn button(renderer: &InMemory, is_down: bool) -> Event {
        let (timestamp, window_id) = (0, renderer.window_id());
        // Beside the picture, if it were anywhere.
        let (which, mouse_btn, clicks, x, y) = (0, MouseButton::Left, 1, 0.0, 0.0);
        if is_down {
            Event::MouseButtonDown {
                timestamp,
                window_id,
                which,
                mouse_btn,
                clicks,
                x,
                y,
            }
        } else {
            Event::MouseButtonUp {
                timestamp,
                window_id,
                which,
                mouse_btn,
                clicks,
                x,
                y,
            }
        }
    }

    const LEFT: Switch = Switch::Button(Button::Left);

    #[test]
    fn a_mouse_that_is_held_tells_how_far_it_goes_and_loses_no_part_of_it() {
        let mut renderer = controlling();
        renderer.host_pointer(PointerNews::Held);
        assert!(is_held(&renderer));

        // Four times the size of the picture is nothing to it.
        let moved = moved_by(&renderer, 3.0, -0.25);
        let far = Input::Motion(Motion {
            right: 3 * 256,
            down: -64,
        });
        assert_eq!(learned(&mut renderer, moved), [far]);

        // Less than there is a way to tell, three times over.
        let little = 0.4 / f32::from(Motion::COUNT);
        let mut all = Vec::new();
        for _ in 0..3 {
            let moved = moved_by(&renderer, little, 0.0);
            all.extend(learned(&mut renderer, moved));
        }
        let one = Input::Motion(Motion { right: 1, down: 0 });
        assert_eq!(all, [one]);
    }

    #[test]
    fn what_is_done_with_a_mouse_that_is_held_is_told_without_a_place() {
        let mut renderer = controlling();
        renderer.host_pointer(PointerNews::Held);

        let pressed = button(&renderer, true);
        assert_eq!(learned(&mut renderer, pressed), [Input::Down(LEFT)]);
        let turned = Event::MouseWheel {
            timestamp: 0,
            window_id: renderer.window_id(),
            which: 0,
            x: 0.0,
            y: -1.0,
            direction: MouseWheelDirection::Normal,
            mouse_x: 0.0,
            mouse_y: 0.0,
            integer_x: 0,
            integer_y: 0,
        };
        let notch = Input::Wheel(Wheel {
            right: 0,
            down: Wheel::NOTCH,
        });
        assert_eq!(learned(&mut renderer, turned), [notch]);

        // The pointer is shown while the button is down.
        renderer.host_pointer(looks());
        renderer.host_pointer(PointerNews::At(at(4.0, 4.0)));
        let released = button(&renderer, false);
        let told = learned(&mut renderer, released);
        assert_eq!(told.last(), Some(&Input::Up(LEFT)));
    }

    #[test]
    fn the_pointer_comes_out_where_the_host_has_its_own_and_is_that_of_the_hand() {
        let mut renderer = controlling();
        renderer.host_pointer(PointerNews::Held);
        let moved = moved_by(&renderer, 500.0, 500.0);
        learned(&mut renderer, moved);

        renderer.host_pointer(looks());
        assert!(is_held(&renderer), "it is not said where it is");
        renderer.host_pointer(PointerNews::At(at(10.0, 6.0)));

        assert!(!is_held(&renderer));
        // Four times as far as in the picture, and 16 rows further down.
        assert_eq!(pointer_of(&renderer), (40.0, 40.0));
        // Seen there at once, and only that of this machine.
        assert!(renderer.cursor.seen().1);
        assert_eq!(renderer.pointer.drawn(), None);
        renderer.attend().unwrap();
        assert_eq!(told(&mut renderer), [], "the hand has not moved");
        point_at(&mut renderer, 44.0, 40.0);
        assert_eq!(told(&mut renderer), [Input::Pointer(at(11.0, 6.0))]);
    }

    #[test]
    fn a_hand_that_has_left_the_picture_is_not_caught_until_it_is_back() {
        let mut renderer = controlling();
        point_at(&mut renderer, 8.0, 8.0);

        renderer.host_pointer(PointerNews::Held);
        assert!(!is_held(&renderer));

        point_at(&mut renderer, 8.0, 20.0);
        assert!(is_held(&renderer));
    }

    #[test]
    fn the_mouse_is_let_go_of_with_the_control_and_never_held_for_one_that_watches() {
        let mut renderer = controlling();
        renderer.host_pointer(PointerNews::Held);
        assert!(is_held(&renderer));

        renderer.controls_host(false);
        assert!(!is_held(&renderer));
        renderer.attend().unwrap();
        assert!(!is_held(&renderer));
    }

    #[test]
    fn the_mouse_goes_on_being_held_from_a_window_to_full_screen_and_back() {
        let mut renderer = controlling();
        renderer.host_pointer(PointerNews::Held);

        for _ in 0..2 {
            press(&mut renderer, Scancode::F, false);
            assert!(is_held(&renderer));
        }
    }

    #[test]
    fn the_pointer_of_a_user_who_turned_to_another_window_is_left_alone() {
        let mut renderer = controlling();
        renderer.host_pointer(PointerNews::Held);
        let before = pointer_of(&renderer);
        // One that is not to be seen has no focus either.
        assert!(renderer.canvas.window_mut().hide());
        assert!(!renderer.canvas.window().has_input_focus());

        renderer.host_pointer(looks());
        renderer.host_pointer(PointerNews::At(at(10.0, 6.0)));

        assert!(!is_held(&renderer));
        assert_eq!(pointer_of(&renderer), before);
        // It is drawn where it is until the hand is back.
        assert!(renderer.pointer.drawn().is_some());
    }
}
