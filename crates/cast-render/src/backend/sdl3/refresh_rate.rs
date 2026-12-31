//! How often the display that a window is on refreshes.

use std::num::NonZeroU16;

use sdl3::video::Window;

/// Refreshes a second of the display that `window` is on, or most of it, if
/// the system says.
///
/// It is that of the mode of the desktop, which a window that covers the
/// display does not change.
pub(super) fn of(window: &Window) -> Option<NonZeroU16> {
    let mode = window.get_display().ok()?.get_mode().ok()?;
    whole(mode.refresh_rate)
}

/// `rate` as a whole number of times a second: a display of 59.94 Hz shows a
/// stream of 60 frames a second, less one of them every quarter of a minute.
/// None for what is no rate, as of a display that does not say.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "what does not fit becomes the nearest number that does"
)]
fn whole(rate: f32) -> Option<NonZeroU16> {
    NonZeroU16::new(rate.round() as u16)
}

#[cfg(test)]
mod tests {
    use cast_frame::Size;

    use super::super::tests::InMemory;
    use super::*;
    use crate::Renderer;

    #[test]
    fn a_rate_is_told_as_the_nearest_whole_number() {
        let whole = |rate| whole(rate).map(NonZeroU16::get);

        assert_eq!(whole(59.94), Some(60));
        assert_eq!(whole(164.997), Some(165));
        assert_eq!(whole(143.86), Some(144));
        assert_eq!(whole(1e9), Some(u16::MAX));
        for none in [0.0, -60.0, f32::NAN] {
            assert_eq!(whole(none), None, "of {none}");
        }
    }

    /// The driver of SDL that keeps windows in memory has a display that says
    /// nothing of its refreshes.
    #[test]
    fn a_window_whose_display_does_not_say_knows_no_rate() {
        let renderer = InMemory::with_window(Size::new(64, 36));

        assert_eq!(renderer.refresh_rate(), None);
    }
}
