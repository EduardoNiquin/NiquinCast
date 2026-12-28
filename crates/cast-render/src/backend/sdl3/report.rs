//! The report of the stream, drawn over the picture.
//!
//! It is drawn with each frame, so it costs no picture of its own while
//! frames arrive. When none does, a report that has changed asks for the
//! window to be painted again.

use std::time::{Duration, Instant};

use sdl3::pixels::Color;
use sdl3::render::{BlendMode, FRect, WindowCanvas};
use sdl3::sys::render::SDL_LOGICAL_PRESENTATION_DISABLED;

use super::backend;
use crate::RenderError;

/// How long a report that has changed waits for a frame to be drawn with.
/// A picture shown for its sake alone may take the refresh of a frame that
/// comes right after it, so it is shown only once frames are rare.
const PATIENCE: Duration = Duration::from_millis(100);

/// How many times as large as its dots the font is drawn on a desktop that
/// is not scaled, before rounding: its characters are 8 dots high, and
/// text of a desktop is about half as high again.
const MAGNIFIED: f32 = 1.5;

/// The sides of a character, and from one line of text to the next, in
/// dots of the font.
const CHARACTER: u16 = 8;
const LINE: u16 = 10;

/// From the edges of the window to the box, and from those of the box to
/// the text, in dots of the font.
const MARGIN: u16 = 4;
const PADDING: u16 = 4;

/// White on a black that lets a third of the picture through: legible also
/// where the picture is white.
const TEXT: Color = Color::RGB(255, 255, 255);
const BOX: Color = Color::RGBA(0, 0, 0, 176);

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

    /// Whether the window has to be painted again for it, since no frame
    /// has come to be drawn with.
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
        // The picture is drawn in its own pixels, wherever they fall on the
        // screen. Text is legible in those of the screen, each dot of it a
        // whole number of them.
        let (width, height, scaled) = canvas.logical_size();
        canvas
            .set_logical_size(0, 0, SDL_LOGICAL_PRESENTATION_DISABLED)
            .map_err(backend)?;
        let drawn = self.draw_on_the_screen(canvas);
        // Back as it was, whatever came of it: where the pointer is in the
        // picture goes by it too.
        canvas.set_scale(1.0, 1.0).map_err(backend)?;
        canvas
            .set_logical_size(width, height, scaled)
            .map_err(backend)?;
        drawn
    }

    fn draw_on_the_screen(&self, canvas: &mut WindowCanvas) -> Result<(), RenderError> {
        let dot = (canvas.window().display_scale() * MAGNIFIED)
            .round()
            .max(1.0);
        canvas.set_scale(dot, dot).map_err(backend)?;

        let (width, _) = canvas.window().size_in_pixels();
        let lines = wrapped(&self.text, columns(width, dot));
        let longest = lines.iter().map(|line| line.chars().count()).max();
        let text_width = f32::from(CHARACTER) * short(longest.unwrap_or_default());
        let text_height = f32::from(LINE) * short(lines.len());
        let around = f32::from(2 * PADDING);

        canvas.set_blend_mode(BlendMode::Blend);
        canvas.set_draw_color(BOX);
        canvas
            .fill_rect(FRect::new(
                f32::from(MARGIN),
                f32::from(MARGIN),
                text_width + around,
                text_height + around,
            ))
            .map_err(backend)?;
        canvas.set_draw_color(TEXT);
        let corner = f32::from(MARGIN + PADDING);
        for (index, line) in lines.iter().enumerate() {
            let below = f32::from(LINE) * short(index);
            canvas
                .draw_debug_text(line, (corner, corner + below))
                .map_err(backend)?;
        }
        Ok(())
    }
}

/// How many characters fit beside one another in a window `width` pixels
/// wide, with `dot` pixels to a dot of the font. One at least.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a window is some thousands of pixels wide, and what is left of it is not negative"
)]
fn columns(width: u32, dot: f32) -> usize {
    let dots = width as f32 / dot - f32::from(2 * (MARGIN + PADDING));
    (dots / f32::from(CHARACTER)).max(1.0) as usize
}

/// A count of lines or characters, which are few, as a length.
fn short(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

/// `text` in lines of `columns` characters at most, broken between words.
/// A word longer than that has a line of its own, and is cut off.
fn wrapped(text: &str, columns: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= columns => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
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

    #[test]
    fn a_report_wider_than_the_window_is_broken_between_words() {
        assert_eq!(wrapped("60 fps \u{b7} 20 ms", 100), ["60 fps \u{b7} 20 ms"]);
        // The dot between them is one character, though two bytes.
        assert_eq!(
            wrapped("60 fps \u{b7} 20 ms", 8),
            ["60 fps \u{b7}", "20 ms"]
        );
        assert_eq!(wrapped("a longer word", 3), ["a", "longer", "word"]);
        // The space between two words takes a place too.
        assert_eq!(wrapped("60 fps", 6), ["60 fps"]);
        assert_eq!(wrapped("60 fps", 5), ["60", "fps"]);
    }

    #[test]
    fn as_many_characters_stand_in_a_line_as_the_window_has_room_for() {
        // 8 dots on either side and 8 a character, each of 2 pixels.
        assert_eq!(columns(1920, 2.0), 118);
        assert_eq!(columns(48, 2.0), 1);
        assert_eq!(columns(10, 2.0), 1);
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
        renderer.repaint().unwrap();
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
        renderer.repaint().unwrap();
        assert!(dark_and_light(&renderer).0 > 0);

        // The picture is shown at 20 times its size.
        point_at(&mut renderer, 30.0, 50.0);

        let place = Place::at(1.5, 2.5, Size::new(16, 8)).map(Input::Pointer);
        assert_eq!(renderer.input(), place);
    }
}
