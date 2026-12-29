//! The calls of Windows that take input, and that say how its desktop and
//! its user have it.

use cast_frame::{Button, Place, Size};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    SendInput, VK_PAUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED, SYSTEM_METRICS_INDEX,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    XBUTTON1, XBUTTON2,
};
use windows::core::Error;

use super::desktop::WholeDesktop;
use super::event::{Contact, Event, Stroke};
use super::hand::{Refused, Windows};
use super::repeat::Rhythm;

/// How a keyboard repeats that nobody has set, by the settings of Windows.
const USUAL_DELAY: u32 = 1;
const USUAL_SPEED: u32 = 31;

/// The input of the Windows this program runs on.
#[derive(Debug)]
pub(super) struct User32;

impl User32 {
    /// How fast the user has their keyboard repeat a key.
    pub(super) fn rhythm() -> Rhythm {
        Rhythm::of(
            setting(SPI_GETKEYBOARDDELAY).unwrap_or(USUAL_DELAY),
            setting(SPI_GETKEYBOARDSPEED).unwrap_or(USUAL_SPEED),
        )
    }
}

impl Windows for User32 {
    fn desktop(&self) -> WholeDesktop {
        let _in_pixels = InPixels::from_now_on();
        // Below zero, it would be no size.
        let side = |index| u32::try_from(metric(index)).unwrap_or_default();
        WholeDesktop {
            x: metric(SM_XVIRTUALSCREEN),
            y: metric(SM_YVIRTUALSCREEN),
            size: Size::new(side(SM_CXVIRTUALSCREEN), side(SM_CYVIRTUALSCREEN)),
        }
    }

    fn has_swapped_buttons(&self) -> bool {
        metric(SM_SWAPBUTTON) != 0
    }

    #[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
    fn take(&mut self, event: Event) -> Result<(), Refused> {
        let _in_pixels = InPixels::from_now_on();
        let size = i32::try_from(size_of::<INPUT>()).expect("an event has few bytes");
        // SAFETY: the events live through the call, each with the side of
        // its union that its type says, and the size is that of one.
        let taken = unsafe { SendInput(&[input_of(event)], size) };
        if taken == 0 {
            // Said at once, before another call says something else.
            return Err(Refused(Error::from_thread().to_string()));
        }
        Ok(())
    }
}

/// Has Windows count in the pixels of each display on this thread, for as
/// long as this lives.
///
/// To a program that does not say that it knows of scaled displays, Windows
/// tells a desktop as large as it would be without the scale, and one of
/// several scales has another shape then. It is said for each call and not
/// for the whole program, whose other parts have windows and libraries that
/// say it themselves, or do not know.
struct InPixels(DPI_AWARENESS_CONTEXT);

impl InPixels {
    #[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
    fn from_now_on() -> Self {
        // SAFETY: the call is given one of the values it names.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for InPixels {
    #[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
    fn drop(&mut self) {
        // SAFETY: the call is given what it answered on this thread, which
        // is where this is dropped, as it cannot be sent to another. It
        // turns down the null of a call that failed.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

#[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
fn metric(index: SYSTEM_METRICS_INDEX) -> i32 {
    // SAFETY: the call takes a number, and answers with one.
    unsafe { GetSystemMetrics(index) }
}

/// What the user has set for `which`, a setting that is a number.
#[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
fn setting(which: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut value = 0_u32;
    // SAFETY: the settings that are asked for here are written as 32 bits,
    // where the call is told to.
    let told = unsafe {
        SystemParametersInfoW(
            which,
            0,
            Some((&raw mut value).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    told.is_ok().then_some(value)
}

/// `event` as Windows takes it.
fn input_of(event: Event) -> INPUT {
    match event {
        Event::Place(Place { x, y }) => mouse(MOUSEINPUT {
            dx: x.into(),
            dy: y.into(),
            dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            ..MOUSEINPUT::default()
        }),
        Event::Motion { right, down } => mouse(MOUSEINPUT {
            dx: right,
            dy: down,
            dwFlags: MOUSEEVENTF_MOVE,
            ..MOUSEINPUT::default()
        }),
        Event::WheelUp(turned) => mouse(MOUSEINPUT {
            mouseData: turned.cast_unsigned(),
            dwFlags: MOUSEEVENTF_WHEEL,
            ..MOUSEINPUT::default()
        }),
        Event::WheelRight(turned) => mouse(MOUSEINPUT {
            mouseData: turned.cast_unsigned(),
            dwFlags: MOUSEEVENTF_HWHEEL,
            ..MOUSEINPUT::default()
        }),
        Event::Down(Contact::Button(button)) => button_input(button, true),
        Event::Up(Contact::Button(button)) => button_input(button, false),
        Event::Down(Contact::Key(stroke)) => key_input(stroke, KEYBD_EVENT_FLAGS(0)),
        Event::Up(Contact::Key(stroke)) => key_input(stroke, KEYEVENTF_KEYUP),
    }
}

fn button_input(button: Button, is_down: bool) -> INPUT {
    let (down, up, which) = match button {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        Button::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
        Button::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
    };
    mouse(MOUSEINPUT {
        mouseData: which.into(),
        dwFlags: if is_down { down } else { up },
        ..MOUSEINPUT::default()
    })
}

fn key_input(stroke: Stroke, up: KEYBD_EVENT_FLAGS) -> INPUT {
    let key = match stroke {
        Stroke::Scan { code, extended } => KEYBDINPUT {
            wScan: code.into(),
            dwFlags: if extended {
                KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | up
            } else {
                KEYEVENTF_SCANCODE | up
            },
            ..KEYBDINPUT::default()
        },
        Stroke::Pause => KEYBDINPUT {
            wVk: VK_PAUSE,
            // What the message about it says, as that of a real one does.
            wScan: 0x45,
            dwFlags: up,
            ..KEYBDINPUT::default()
        },
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: key },
    }
}

fn mouse(event: MOUSEINPUT) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: event },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(unsafe_code, reason = "a union is read only in unsafe code")]
    fn mouse_of(event: Event) -> MOUSEINPUT {
        let input = input_of(event);
        assert_eq!(input.r#type, INPUT_MOUSE);
        // SAFETY: the type says that it is this side of the union.
        unsafe { input.Anonymous.mi }
    }

    #[allow(unsafe_code, reason = "a union is read only in unsafe code")]
    fn key_of(event: Event) -> KEYBDINPUT {
        let input = input_of(event);
        assert_eq!(input.r#type, INPUT_KEYBOARD);
        // SAFETY: the type says that it is this side of the union.
        unsafe { input.Anonymous.ki }
    }

    #[test]
    fn a_place_is_one_on_the_whole_desktop_and_motion_is_not() {
        let place = mouse_of(Event::Place(Place { x: 1, y: 65_535 }));
        assert_eq!((place.dx, place.dy), (1, 65_535));
        // By the numbers in the documentation of MOUSEINPUT.
        assert_eq!(place.dwFlags.0, 0x0001 | 0x4000 | 0x8000);

        let motion = mouse_of(Event::Motion { right: -3, down: 4 });
        assert_eq!((motion.dx, motion.dy), (-3, 4));
        assert_eq!(motion.dwFlags.0, 0x0001);
    }

    #[test]
    fn wheels_and_buttons_have_the_flags_and_data_of_windows() {
        for (event, flags, data) in [
            (Event::WheelUp(-120), 0x0800, (-120_i32).cast_unsigned()),
            (Event::WheelRight(7), 0x1000, 7),
            (Event::Down(Contact::Button(Button::Left)), 0x0002, 0),
            (Event::Up(Contact::Button(Button::Left)), 0x0004, 0),
            (Event::Down(Contact::Button(Button::Right)), 0x0008, 0),
            (Event::Up(Contact::Button(Button::Right)), 0x0010, 0),
            (Event::Down(Contact::Button(Button::Middle)), 0x0020, 0),
            (Event::Up(Contact::Button(Button::Middle)), 0x0040, 0),
            (Event::Down(Contact::Button(Button::Back)), 0x0080, 1),
            (Event::Up(Contact::Button(Button::Forward)), 0x0100, 2),
        ] {
            let mouse = mouse_of(event);
            assert_eq!(
                (mouse.dwFlags.0, mouse.mouseData),
                (flags, data),
                "{event:?}"
            );
        }
    }

    #[test]
    fn keys_are_told_by_their_scan_code_and_pause_by_its_name() {
        let up_arrow = Contact::Key(Stroke::Scan {
            code: 0x48,
            extended: true,
        });
        let eight = Contact::Key(Stroke::Scan {
            code: 0x48,
            extended: false,
        });
        let pause = Contact::Key(Stroke::Pause);

        for (event, name, code, flags) in [
            (Event::Down(up_arrow), 0, 0x48, 0x0008 | 0x0001),
            (Event::Up(up_arrow), 0, 0x48, 0x0008 | 0x0001 | 0x0002),
            (Event::Down(eight), 0, 0x48, 0x0008),
            (Event::Down(pause), 0x13, 0x45, 0),
            (Event::Up(pause), 0x13, 0x45, 0x0002),
        ] {
            let key = key_of(event);
            let told = (key.wVk.0, key.wScan, key.dwFlags.0);
            assert_eq!(told, (name, code, flags), "{event:?}");
        }
    }
}
