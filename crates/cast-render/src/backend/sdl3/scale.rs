//! How large the window shows the picture, and a pointer over it.

use cast_frame::Size;
use sdl3::video::Window;

/// The least a pointer is shown at, of the size it has on the host. In a
/// small window over a large desktop it would otherwise be a speck.
const LEAST: f32 = 0.5;

/// How large a picture is shown in a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Scale {
    /// Pixels of the screen to one of the picture.
    picture: f32,
    /// Pixels of the screen to a unit of the desktop.
    density: f32,
}

impl Scale {
    /// How large `window` shows a picture of `size`: as large as it fits.
    pub(super) fn of(window: &Window, size: Size) -> Self {
        let density = window.pixel_density();
        Self {
            picture: fitting(size, window.size_in_pixels()),
            // Zero for a window that is gone.
            density: if density > 0.0 { density } else { 1.0 },
        }
    }

    /// Pixels of the screen to one of the picture.
    pub(super) const fn picture(self) -> f32 {
        self.picture
    }

    /// Pixels of the screen to one of a pointer: as many as of the picture,
    /// so that it is as large over it as on the host, down to half its size.
    pub(super) const fn pointer(self) -> f32 {
        self.picture.max(LEAST)
    }

    /// The same for a pointer that the system draws, which takes its size in
    /// units of the desktop. On Windows such a unit is a pixel.
    pub(super) fn cursor(self) -> f32 {
        self.pointer() / self.density
    }
}

/// How many times as large as it is a picture of `size` fits in a window of
/// `width` by `height`.
#[allow(
    clippy::cast_precision_loss,
    reason = "windows and pictures are some thousands of pixels a side"
)]
fn fitting(size: Size, (width, height): (u32, u32)) -> f32 {
    let wide = width as f32 / size.width as f32;
    let high = height as f32 / size.height as f32;
    wide.min(high)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(size: Size, window: (u32, u32), density: f32) -> Scale {
        Scale {
            picture: fitting(size, window),
            density,
        }
    }

    #[test]
    fn a_pointer_is_as_large_over_the_picture_as_it_is_on_the_host() {
        let desktop = Size::new(2_560, 1_440);

        let laptop = shown(desktop, (1_920, 1_080), 1.0);
        assert_eq!(laptop.pointer(), 0.75);
        assert_eq!(laptop.cursor(), 0.75);
        // Higher than the picture: its width is what counts.
        assert_eq!(shown(desktop, (2_560, 1_600), 1.0).pointer(), 1.0);
        assert_eq!(shown(desktop, (5_120, 2_880), 1.0).pointer(), 2.0);
    }

    #[test]
    fn a_pointer_does_not_become_a_speck() {
        let small = shown(Size::new(2_560, 1_440), (640, 360), 1.0);

        assert_eq!(small.picture(), 0.25);
        assert_eq!(small.pointer(), 0.5);
    }

    #[test]
    fn a_system_that_scales_its_desktop_is_told_the_size_before_it_does() {
        let scaled = shown(Size::new(1_000, 1_000), (3_000, 3_000), 1.5);

        assert_eq!(scaled.pointer(), 3.0);
        assert_eq!(scaled.cursor(), 2.0);
    }
}
