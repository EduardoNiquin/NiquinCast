//! The size the window takes from the stream: one pixel of the screen for
//! each of the picture, where the display has room for that.

use cast_frame::Size;
use sdl3::rect::Rect;
use sdl3::video::{Window, WindowFlags, WindowPos};

/// Whether the window has taken the size of the stream, which it does
/// once: from then on its size is for the user to choose.
#[derive(Debug, Default)]
pub(super) struct Fit {
    is_done: bool,
}

impl Fit {
    /// Gives `window` the size of `picture`, unless it had it before.
    ///
    /// A window that covers its display has no size of its own to give: it
    /// takes the one of the picture once it no longer does.
    pub(super) fn follow(&mut self, window: &mut Window, picture: Size) {
        let covering = WindowFlags::FULLSCREEN | WindowFlags::MAXIMIZED;
        if self.is_done || WindowFlags::from(window.window_flags()).intersects(covering) {
            return;
        }
        self.is_done = true;
        let Some(room) = room(window) else {
            tracing::warn!("the display does not say its size: the window keeps its own");
            return;
        };

        let size = size_for(
            picture,
            window.pixel_density(),
            Size::new(room.width(), room.height()),
        );
        // Moved first, so that it does not reach outside of its display on
        // the way. Where a window may not say where it goes, as on Wayland,
        // the desktop sees to that.
        window.set_position(
            WindowPos::Positioned(centered(room.x(), room.width(), size.width)),
            WindowPos::Positioned(centered(room.y(), room.height(), size.height)),
        );
        if let Err(error) = window.set_size(size.width, size.height) {
            tracing::warn!(%error, "the window cannot take the size of the stream");
        }
    }

    /// Leaves the window the size it has, for a test about another.
    #[cfg(test)]
    pub(super) const fn done() -> Self {
        Self { is_done: true }
    }
}

/// Where the display `window` is on has room for what the window shows, in
/// the units of the desktop: without the bars of the desktop, and without
/// the frame of the window where the system says how wide it is.
fn room(window: &Window) -> Option<Rect> {
    let usable = window.get_display().ok()?.get_usable_bounds().ok()?;
    let (top, left, bottom, right) = window.border_size().unwrap_or_default();
    Some(Rect::new(
        usable.x() + i32::from(left),
        usable.y() + i32::from(top),
        usable
            .width()
            .saturating_sub(u32::from(left) + u32::from(right)),
        usable
            .height()
            .saturating_sub(u32::from(top) + u32::from(bottom)),
    ))
}

/// The size, in the units of the desktop, of a window that shows `picture`
/// pixel by pixel on a screen with `density` pixels to the unit, or the
/// largest of the same shape that fits in `room`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a size within the room of a display is a small positive number"
)]
fn size_for(picture: Size, density: f32, room: Size) -> Size {
    let density = f64::from(density);
    let width = f64::from(picture.width) / density;
    let height = f64::from(picture.height) / density;
    let shrink = (f64::from(room.width) / width)
        .min(f64::from(room.height) / height)
        .min(1.0);
    let units = |length: f64| (length * shrink).round().max(1.0) as u32;
    Size::new(units(width), units(height))
}

/// Where something `length` long begins in the middle of `room` that
/// begins at `start`.
fn centered(start: i32, room: u32, length: u32) -> i32 {
    start.saturating_add_unsigned(room.saturating_sub(length) / 2)
}

#[cfg(test)]
mod tests {
    use sdl3::keyboard::Scancode;

    use super::super::Opening;
    use super::super::tests::{InMemory, PLAIN, RED, press, quarters};
    use super::*;
    use crate::Renderer;

    const FULL_HD: Size = Size::new(1920, 1080);

    #[test]
    fn a_picture_the_display_has_room_for_is_shown_pixel_by_pixel() {
        assert_eq!(size_for(FULL_HD, 1.0, Size::new(2560, 1400)), FULL_HD);
        assert_eq!(size_for(FULL_HD, 1.0, FULL_HD), FULL_HD);
    }

    #[test]
    fn a_scaled_desktop_needs_fewer_units_for_the_same_pixels() {
        let room = Size::new(1920, 1040);

        assert_eq!(size_for(FULL_HD, 1.5, room), Size::new(1280, 720));
        // 1366 pixels are 1092.8 units: the nearest whole number of them.
        let laptop = Size::new(1366, 768);
        assert_eq!(size_for(laptop, 1.25, room), Size::new(1093, 614));
    }

    #[test]
    fn a_picture_that_does_not_fit_keeps_its_shape_in_what_room_there_is() {
        // Too tall alone, too wide alone, and both on a scaled desktop.
        assert_eq!(
            size_for(FULL_HD, 1.0, Size::new(1920, 1000)),
            Size::new(1778, 1000)
        );
        assert_eq!(
            size_for(FULL_HD, 1.0, Size::new(960, 1000)),
            Size::new(960, 540)
        );
        assert_eq!(
            size_for(Size::new(3840, 2160), 1.5, Size::new(1280, 680)),
            Size::new(1209, 680)
        );
    }

    #[test]
    fn a_window_has_a_size_however_little_room_there_is() {
        assert_eq!(size_for(FULL_HD, 1.0, Size::new(0, 0)), Size::new(1, 1));
    }

    #[test]
    fn a_window_sits_in_the_middle_of_its_room() {
        assert_eq!(centered(100, 1000, 600), 300);
        assert_eq!(centered(-1920, 1920, 1920), -1920);
        assert_eq!(centered(10, 100, 200), 10);
    }

    /// Shows a picture of `size` in the window of `renderer`, and lets the
    /// window notice.
    fn show(renderer: &mut InMemory, size: Size) {
        renderer.present(&quarters(size, [RED; 4], 0)).unwrap();
        renderer.attend().unwrap();
    }

    #[test]
    fn a_window_takes_the_size_of_its_first_picture_and_of_no_other() {
        let mut renderer = InMemory::opened(Size::new(320, 200), PLAIN);
        renderer.attend().unwrap();
        assert_eq!(renderer.canvas.window().size(), (320, 200));

        show(&mut renderer, Size::new(640, 360));
        assert_eq!(renderer.canvas.window().size(), (640, 360));
        // In the middle of a display of 1024 by 768.
        assert_eq!(renderer.canvas.window().position(), (192, 204));

        show(&mut renderer, Size::new(800, 600));
        assert_eq!(renderer.canvas.window().size(), (640, 360));
        renderer.canvas.window_mut().set_size(500, 400).unwrap();
        show(&mut renderer, Size::new(640, 360));
        assert_eq!(renderer.canvas.window().size(), (500, 400));
    }

    #[test]
    fn a_window_is_no_larger_than_its_display() {
        let mut renderer = InMemory::opened(Size::new(320, 200), PLAIN);

        show(&mut renderer, Size::new(2048, 1024));

        assert_eq!(renderer.canvas.window().size(), (1024, 512));
    }

    #[test]
    fn a_window_that_opens_in_full_screen_has_the_size_of_its_picture_after_it() {
        let opening = Opening {
            full_screen: true,
            ..PLAIN
        };
        let mut renderer = InMemory::opened(Size::new(320, 200), opening);
        show(&mut renderer, Size::new(640, 360));
        assert_eq!(renderer.canvas.window().size(), (1024, 768));

        press(&mut renderer, Scancode::F, false);
        renderer.attend().unwrap();

        assert_eq!(renderer.canvas.window().size(), (640, 360));
    }
}
