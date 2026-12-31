//! The report of the stream, drawn over the picture.
//!
//! It is drawn with each frame, so it costs no picture of its own while
//! frames arrive. When none does, a report that has changed asks for the
//! window to be painted again.

use std::time::{Duration, Instant};

use sdl3::render::WindowCanvas;

use super::text::{self, Spot};
use crate::RenderError;

/// How long a report that has changed waits for a frame to be drawn with.
/// A picture shown for its sake alone may take the refresh of a frame that
/// comes right after it, so it is shown only once frames are rare.
const PATIENCE: Duration = Duration::from_millis(100);

/// A line that says how the stream is doing, and whether it is shown.
#[derive(Debug, Default)]
pub(super) struct Report {
    text: String,
    is_shown: bool,
    /// Since when the window shows something else than what this says.
    outdated: Option<Instant>,
}

impl Report {
    /// A report that says nothing yet.
    pub(super) fn new(is_shown: bool) -> Self {
        Self {
            is_shown,
            ..Self::default()
        }
    }

    /// Says `text` from `now` on.
    pub(super) fn say(&mut self, text: &str, now: Instant) {
        if self.text == text {
            return;
        }
        text.clone_into(&mut self.text);
        if self.is_shown {
            self.outdated.get_or_insert(now);
        }
    }

    /// Shows it from `now` on if it was hidden, and hides it if it was
    /// shown.
    pub(super) fn switch(&mut self, now: Instant) {
        self.is_shown = !self.is_shown;
        self.outdated.get_or_insert(now);
    }

    /// Whether the window shows something else than what this says.
    pub(super) const fn is_outdated(&self) -> bool {
        self.outdated.is_some()
    }

    /// Whether the window has to be painted again for it, since no frame
    /// has come to be drawn with, where nobody knows when one would.
    pub(super) fn is_overdue(&self, now: Instant) -> bool {
        self.outdated
            .is_some_and(|since| now.saturating_duration_since(since) >= PATIENCE)
    }

    /// Takes note that the window shows it as it is.
    pub(super) fn is_drawn(&mut self) {
        self.outdated = None;
    }

    /// Draws it in the top left corner of the window of `canvas`, over what
    /// is drawn there, if it is to be shown.
    pub(super) fn draw(&self, canvas: &mut WindowCanvas) -> Result<(), RenderError> {
        if !self.is_shown || self.text.is_empty() {
            return Ok(());
        }
        text::draw(canvas, &[&self.text], Spot::Corner)
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use cast_frame::{Input, Place, Size};
    use sdl3::keyboard::Scancode;

    use super::super::tests::{InMemory, WHITE, point_at, press, quarters};
    use super::*;
    use crate::Renderer;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_report_that_changes_waits_for_a_frame_and_then_no_longer() {
        let start = Instant::now();
        let mut report = Report::new(true);
        report.say("60 fps", start);

        assert!(!report.is_overdue(start + 99 * MS));
        assert!(report.is_overdue(start + PATIENCE));

        // It waits from the first change the window does not show.
        report.say("59 fps", start + 50 * MS);
        assert!(report.is_overdue(start + PATIENCE));

        report.is_drawn();
        assert!(!report.is_overdue(start + 2 * PATIENCE));
    }

    #[test]
    fn a_report_that_says_the_same_or_is_hidden_asks_for_nothing() {
        let start = Instant::now();
        let later = start + PATIENCE;
        let mut report = Report::new(true);
        report.say("60 fps", start);
        report.is_drawn();
        report.say("60 fps", start);
        assert!(!report.is_overdue(later));

        let mut hidden = Report::new(false);
        hidden.say("60 fps", start);
        assert!(!hidden.is_overdue(later));
    }

    #[test]
    fn a_report_that_is_shown_or_hidden_asks_for_the_window_to_be_painted() {
        let start = Instant::now();
        let mut report = Report::new(false);
        for _ in 0..2 {
            report.switch(start);
            assert!(report.is_overdue(start + PATIENCE));
            report.is_drawn();
        }
    }

    /// A window filled by a white picture, which is all that shows.
    fn white_window() -> InMemory {
        let mut renderer = InMemory::with_window(Size::new(320, 160));
        renderer
            .present(&quarters(Size::new(16, 8), [WHITE; 4], 0))
            .unwrap();
        renderer
    }

    /// How many pixels of the window are as dark as the box, and how many
    /// as light as the text, where a report of one line is.
    fn dark_and_light(renderer: &InMemory) -> (usize, usize) {
        let shown = renderer.shown();
        let pixels = (8..40).flat_map(|y| (8..300).map(move |x| (x, y)));
        pixels.fold((0, 0), |(dark, light), (x, y)| match shown.at(x, y) {
            WHITE => (dark, light + 1),
            [0..=100, ..] => (dark + 1, light),
            _ => (dark, light),
        })
    }

    #[test]
    fn a_report_is_drawn_over_the_picture_when_it_is_asked_for() {
        let mut renderer = white_window();
        renderer.caption("60 fps \u{b7} 12.3").unwrap();
        renderer.draw().unwrap();
        assert_eq!(dark_and_light(&renderer).0, 0, "nobody asked for it");

        press(&mut renderer, Scancode::S, false);
        renderer
            .present(&quarters(Size::new(16, 8), [WHITE; 4], 0))
            .unwrap();

        let (dark, light) = dark_and_light(&renderer);
        assert!(dark > 1_000, "{dark} pixels of the box are seen");
        assert!(light > 1_000, "{light} pixels of text and picture are seen");
        // Drawn with the frame, it asks for no picture of its own.
        assert!(!renderer.report.is_overdue(Instant::now() + PATIENCE));
        // The rest of the picture is as it was.
        assert_eq!(renderer.shown().at(310, 150), WHITE);
    }

    #[test]
    fn a_report_that_changes_appears_though_no_frame_arrives() {
        let mut renderer = white_window();
        renderer.caption("60 fps").unwrap();

        press(&mut renderer, Scancode::S, false);
        thread::sleep(PATIENCE);
        renderer.attend().unwrap();
        let (narrow, _) = dark_and_light(&renderer);
        assert!(narrow > 0);

        renderer.caption("60 fps and more").unwrap();
        thread::sleep(PATIENCE);
        renderer.attend().unwrap();
        assert!(dark_and_light(&renderer).0 > narrow);

        press(&mut renderer, Scancode::S, false);
        thread::sleep(PATIENCE);
        renderer.attend().unwrap();
        assert_eq!(dark_and_light(&renderer).0, 0);
        assert_eq!(renderer.presented, 1, "no frame but the first");
    }

    #[test]
    fn a_report_does_not_move_the_picture_under_the_pointer() {
        let mut renderer = white_window();
        renderer.caption("60 fps").unwrap();
        press(&mut renderer, Scancode::S, false);
        renderer.draw().unwrap();
        assert!(dark_and_light(&renderer).0 > 0);

        // The picture is shown at 20 times its size.
        point_at(&mut renderer, 30.0, 50.0);

        let place = Place::at(1.5, 2.5, Size::new(16, 8)).map(Input::Pointer);
        assert_eq!(renderer.input(), place);
    }
}
