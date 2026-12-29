//! Gamepads that SDL makes up, in a window that is in memory only.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cast_frame::Size;
use sdl3::sys::joystick::{
    SDL_AttachVirtualJoystick, SDL_CloseJoystick, SDL_DetachVirtualJoystick,
    SDL_JOYSTICK_TYPE_GAMEPAD, SDL_Joystick, SDL_JoystickID, SDL_OpenJoystick,
    SDL_SetJoystickVirtualAxis, SDL_SetJoystickVirtualButton, SDL_VirtualJoystickDesc,
};

use super::super::tests::{InMemory, MADE_UP_PAD};
use super::*;
use crate::Renderer;

/// Longer than anything here takes: a test that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(10);

/// How strongly a gamepad was told to rumble, each time.
type Felt = Arc<Mutex<Vec<(u16, u16)>>>;

/// A gamepad that SDL makes up, for as long as this is there. It has to go
/// before the window whose events tell of it.
struct MadeUp {
    id: SDL_JoystickID,
    joystick: *mut SDL_Joystick,
    felt: Felt,
}

impl MadeUp {
    #[allow(unsafe_code, reason = "the bindings have no gamepads of SDL's making")]
    fn plugged_in() -> Self {
        let felt = Felt::default();
        let (vendor, product) = MADE_UP_PAD;
        let about = SDL_VirtualJoystickDesc {
            r#type: u16::try_from(SDL_JOYSTICK_TYPE_GAMEPAD.0).unwrap(),
            vendor_id: vendor,
            product_id: product,
            naxes: 6,
            nbuttons: 15,
            userdata: Arc::as_ptr(&felt).cast_mut().cast(),
            Rumble: Some(rumbles),
            ..Default::default()
        };
        // SAFETY: SDL copies what `about` says. What it points to is kept
        // until the gamepad is gone.
        let id = unsafe { SDL_AttachVirtualJoystick(&raw const about) };
        assert_ne!(id.0, 0, "{}", sdl3::get_error());
        // SAFETY: it was made above.
        let joystick = unsafe { SDL_OpenJoystick(id) };
        assert!(!joystick.is_null(), "{}", sdl3::get_error());
        Self { id, joystick, felt }
    }

    #[allow(unsafe_code, reason = "the bindings have no gamepads of SDL's making")]
    fn press(&self, button: Button, down: bool) {
        // SAFETY: it is open for as long as `self` is there.
        assert!(unsafe { SDL_SetJoystickVirtualButton(self.joystick, button as i32, down) });
    }

    #[allow(unsafe_code, reason = "the bindings have no gamepads of SDL's making")]
    fn push(&self, axis: Axis, value: i16) {
        // SAFETY: it is open for as long as `self` is there.
        assert!(unsafe { SDL_SetJoystickVirtualAxis(self.joystick, axis as i32, value) });
    }

    fn felt(&self) -> Vec<(u16, u16)> {
        self.felt.lock().unwrap().clone()
    }
}

impl Drop for MadeUp {
    #[allow(unsafe_code, reason = "the bindings have no gamepads of SDL's making")]
    fn drop(&mut self) {
        // SAFETY: both are of the gamepad made for `self`, and nothing uses
        // them any more.
        unsafe {
            SDL_CloseJoystick(self.joystick);
            SDL_DetachVirtualJoystick(self.id);
        }
    }
}

/// Keeps how strongly a gamepad is to rumble in the [`Felt`] at `userdata`.
#[allow(unsafe_code, reason = "SDL calls it")]
unsafe extern "C" fn rumbles(userdata: *mut c_void, strong: u16, weak: u16) -> bool {
    // SAFETY: it is what the gamepad was made with, which outlives it.
    let felt = unsafe { &*userdata.cast::<Mutex<Vec<(u16, u16)>>>() };
    felt.lock().unwrap().push((strong, weak));
    true
}

/// A window that controls its host.
fn controlling() -> InMemory {
    let mut window = InMemory::with_window(Size::new(64, 64));
    window.attend().unwrap();
    window.controls_host(true);
    window
}

/// What the window says the user did, having looked.
fn told(window: &mut InMemory) -> Vec<Input> {
    window.attend().unwrap();
    std::iter::from_fn(|| window.input()).collect()
}

/// Lets the window notice that it has the focus or lost it, and returns
/// what it says the user did.
fn told_of_focus(window: &mut InMemory, win_event: WindowEvent) -> Vec<Input> {
    let event = Event::Window {
        timestamp: 0,
        window_id: window.window_id(),
        win_event,
    };
    let queue = sdl3::init().unwrap().event().unwrap();
    queue.push_event(event).unwrap();
    told(window)
}

const FIRST: PadSlot = PadSlot::ALL[0];

/// The first gamepad is held with `buttons` down.
fn pressed(buttons: &[PadButton]) -> Input {
    let buttons = buttons
        .iter()
        .fold(PadButtons::default(), |all, &button| all.with(button, true));
    Input::Pad(
        FIRST,
        Some(Pad {
            buttons,
            ..Pad::default()
        }),
    )
}

#[test]
fn a_pad_is_told_once_the_window_controls_its_host() {
    let mut window = InMemory::with_window(Size::new(64, 64));
    let pad = MadeUp::plugged_in();
    pad.press(Button::South, true);
    assert_eq!(told(&mut window), []);

    window.controls_host(true);

    // As it is held by then.
    assert_eq!(window.input(), Some(pressed(&[PadButton::South])));
    // SDL says now that it is there, which is nothing new.
    assert_eq!(told(&mut window), []);
}

#[test]
fn every_button_is_told_as_it_goes_down_and_up() {
    let mut window = controlling();
    let pad = MadeUp::plugged_in();
    assert_eq!(told(&mut window), [pressed(&[])]);

    for (button, expected) in BUTTONS {
        pad.press(button, true);
        assert_eq!(told(&mut window), [pressed(&[expected])]);
        pad.press(button, false);
        // SDL has the one in the middle down for a quarter of a second at
        // the least.
        let started = Instant::now();
        let mut released = told(&mut window);
        while released.is_empty() && started.elapsed() < PATIENCE {
            released = told(&mut window);
        }
        assert_eq!(released, [pressed(&[])], "{button:?}");
    }
}

#[test]
fn a_button_has_the_same_number_here_and_on_its_way() {
    for (place, (button, told)) in (0..).zip(BUTTONS) {
        assert_eq!((button as i32, told as i32), (place, place));
    }
}

#[test]
fn sticks_and_triggers_are_told_over_their_whole_range() {
    let mut window = controlling();
    let pad = MadeUp::plugged_in();
    told(&mut window);

    pad.push(Axis::LeftX, i16::MIN);
    pad.push(Axis::LeftY, i16::MAX);
    pad.push(Axis::RightX, 12_345);
    pad.push(Axis::RightY, -12_345);
    // Of a gamepad it makes up, SDL takes a trigger at 0 for half pulled.
    pad.push(Axis::TriggerLeft, i16::MAX);
    pad.push(Axis::TriggerRight, 0);

    let held = Pad {
        left: Stick {
            x: i16::MIN,
            y: i16::MAX,
        },
        right: Stick {
            x: 12_345,
            y: -12_345,
        },
        left_trigger: u8::MAX,
        right_trigger: 127,
        ..Pad::default()
    };
    let told = told(&mut window);
    assert_eq!(told.last(), Some(&Input::Pad(FIRST, Some(held))));
}

#[test]
fn as_many_pads_as_there_are_slots_are_told_and_one_that_leaves_makes_room() {
    let mut window = controlling();
    let mut pads: Vec<_> = (0..5).map(|_| MadeUp::plugged_in()).collect();
    let rests = |slot| Input::Pad(slot, Some(Pad::default()));
    assert_eq!(told(&mut window), PadSlot::ALL.map(rests));

    let second = PadSlot::ALL[1];
    drop(pads.remove(1));

    assert_eq!(told(&mut window), [Input::Pad(second, None), rests(second)]);
    pads[3].press(Button::Start, true);
    let held = Pad {
        buttons: PadButtons::default().with(PadButton::Start, true),
        ..Pad::default()
    };
    assert_eq!(told(&mut window), [Input::Pad(second, Some(held))]);
}

#[test]
fn a_pad_rests_while_the_window_has_no_focus_and_is_told_as_it_is_after() {
    let mut window = controlling();
    let pad = MadeUp::plugged_in();
    pad.press(Button::South, true);
    told(&mut window);

    // The host is told once, of all that is held.
    let lost = told_of_focus(&mut window, WindowEvent::FocusLost);
    assert_eq!(lost, [Input::LetGo]);
    pad.press(Button::East, true);
    assert_eq!(told(&mut window), []);
    let gained = told_of_focus(&mut window, WindowEvent::FocusGained);

    let both = pressed(&[PadButton::South, PadButton::East]);
    assert_eq!(gained, [both]);
}

#[test]
fn a_window_knows_of_its_focus_while_it_controls_nothing() {
    let mut window = controlling();
    let pad = MadeUp::plugged_in();
    told_of_focus(&mut window, WindowEvent::FocusLost);
    window.controls_host(false);
    told_of_focus(&mut window, WindowEvent::FocusGained);

    window.controls_host(true);
    told(&mut window);
    pad.press(Button::South, true);

    assert_eq!(told(&mut window), [pressed(&[PadButton::South])]);
}

#[test]
fn a_pad_rumbles_in_the_hands_of_a_user_who_looks_at_the_window() {
    let mut window = controlling();
    let pad = MadeUp::plugged_in();
    told(&mut window);
    let rumble = Rumble { strong: 7, weak: 9 };

    window.rumble(FIRST, rumble);
    window.rumble(PadSlot::ALL[1], rumble);
    assert_eq!(pad.felt(), [(7, 9)]);
    told_of_focus(&mut window, WindowEvent::FocusLost);
    window.rumble(FIRST, rumble);
    assert_eq!(pad.felt(), [(7, 9), (0, 0)]);
    told_of_focus(&mut window, WindowEvent::FocusGained);
    window.rumble(FIRST, rumble);
    window.controls_host(false);

    assert_eq!(pad.felt(), [(7, 9), (0, 0), (7, 9), (0, 0)]);
}

#[test]
fn a_pad_that_is_not_told_again_stops_rumbling_by_itself() {
    let mut window = controlling();
    let pad = MadeUp::plugged_in();
    told(&mut window);
    let started = Instant::now();

    window.rumble(FIRST, Rumble { strong: 7, weak: 9 });
    while pad.felt().len() < 2 && started.elapsed() < PATIENCE {
        std::thread::sleep(Duration::from_millis(10));
        window.attend().unwrap();
    }

    let lasted = started.elapsed();
    assert_eq!(pad.felt(), [(7, 9), (0, 0)]);
    // SDL counts whole milliseconds on a clock of its own, so that it may
    // end a little early by this one.
    assert!(lasted >= Duration::from_millis(1_980), "{lasted:?}");
}
