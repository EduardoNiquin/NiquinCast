//! The window over the whole of its display, and the keys of the system
//! that it takes for the host there.

use sdl3::video::{Window, WindowFlags};

/// Whether SDL closes a window on Windows when its user presses Alt+F4, which
/// it does unless told otherwise.
const CLOSES_ON_ALT_F4: &str = "SDL_WINDOWS_CLOSE_ON_ALT_F4";

/// Has `window` cover its display, or no longer, as it was before.
///
/// It is a window without a frame, as large as the display, and never
/// another mode of it: nothing but the size of the window changes, and what
/// the system says of its frames goes on.
pub(super) fn switch(window: &mut Window) {
    let covers = !is_covering(window);
    if let Err(error) = window.set_fullscreen(covers) {
        // The stream goes on in the window as it is.
        tracing::warn!(%error, covers, "the window cannot change to or from full screen");
    }
}

/// Whether `window` covers its display.
fn is_covering(window: &Window) -> bool {
    WindowFlags::from(window.window_flags()).contains(WindowFlags::FULLSCREEN)
}

/// The keys the system keeps for itself, as Alt+Tab and the Windows key,
/// and whether the window takes them.
///
/// It takes them for a host that it controls, and only while it covers the
/// display: in a window beside others they are how the user leaves it. The
/// system gives them only to a window that has the focus, which SDL sees
/// to.
#[derive(Debug, Default)]
pub(super) struct SystemKeys {
    /// Whether the window controls its host.
    controls: bool,
    are_taken: bool,
}

impl SystemKeys {
    /// Takes note of whether what the user does in the window reaches the
    /// host.
    pub(super) fn reach_the_host(&mut self, controls: bool) {
        self.controls = controls;
    }

    /// Has `window` take the keys, or give them back, by how it is now.
    pub(super) fn follow(&mut self, window: &mut Window) {
        let take = self.controls && is_covering(window);
        if take == self.are_taken {
            return;
        }
        // Noted also when it fails: asked again, the system would say the
        // same every time the window is attended to.
        self.are_taken = take;
        // Alt+F4 comes to the window as a key anyway, and SDL closes the
        // window for it besides: here it is meant for one on the host.
        sdl3::hint::set(CLOSES_ON_ALT_F4, if take { "0" } else { "1" });
        if !window.set_keyboard_grab(take) {
            tracing::warn!(take, "the system keeps its own keys to itself");
        }
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Input, Place, Size};
    use sdl3::keyboard::Scancode;

    use super::super::tests::{InMemory, RED, point_at, press, quarters};
    use super::CLOSES_ON_ALT_F4;
    use crate::Renderer;

    /// The display that the driver which keeps windows in memory has.
    const DISPLAY: (u32, u32) = (1024, 768);

    #[test]
    fn a_window_covers_its_display_and_is_as_it_was_after() {
        let mut renderer = InMemory::with_window(Size::new(320, 200));
        let place = |renderer: &InMemory| {
            let window = renderer.canvas.window();
            (window.position(), window.size())
        };
        let before = place(&renderer);

        press(&mut renderer, Scancode::F, false);
        assert_eq!(place(&renderer), ((0, 0), DISPLAY));
        // A key held down gives its command once.
        press(&mut renderer, Scancode::F, true);
        assert_eq!(place(&renderer), ((0, 0), DISPLAY));

        press(&mut renderer, Scancode::F, false);
        assert_eq!(place(&renderer), before);
    }

    #[test]
    fn the_keys_of_the_system_are_taken_in_full_screen_for_a_host_it_controls() {
        let mut renderer = InMemory::with_window(Size::new(320, 200));
        let mut takes_them = |change: &dyn Fn(&mut InMemory)| {
            change(&mut renderer);
            renderer.attend().unwrap();
            let taken = renderer.canvas.window().keyboard_grab();
            let closes = sdl3::hint::get(CLOSES_ON_ALT_F4).is_none_or(|hint| hint != "0");
            assert_ne!(taken, closes, "Alt+F4 is one of them");
            taken
        };
        let switch = |renderer: &mut InMemory| press(renderer, Scancode::F, false);

        assert!(!takes_them(&switch), "it only watches");
        assert!(takes_them(&|renderer| renderer.controls_host(true)));
        assert!(!takes_them(&switch), "it is beside other windows");
        assert!(takes_them(&switch));
        assert!(!takes_them(&|renderer| renderer.controls_host(false)));
    }

    #[test]
    fn the_pointer_is_right_in_full_screen_with_black_above_the_picture() {
        let mut renderer = InMemory::with_window(Size::new(64, 64));
        // Shown at 64 times its size, with 128 rows of black above it.
        let size = Size::new(16, 8);
        renderer.present(&quarters(size, [RED; 4], 0)).unwrap();
        press(&mut renderer, Scancode::F, false);

        point_at(&mut renderer, 96.0, 160.0);
        let place = Place::at(1.5, 0.5, size).map(Input::Pointer);
        assert_eq!(renderer.input(), place);
        point_at(&mut renderer, 96.0, 100.0);
        assert_eq!(renderer.input(), None, "it is above the picture");
    }
}
