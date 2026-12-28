//! Text over what the window shows, on a box that keeps it legible.

use sdl3::pixels::Color;
use sdl3::render::{BlendMode, FRect, WindowCanvas};
use sdl3::sys::render::SDL_LOGICAL_PRESENTATION_DISABLED;

use super::backend;
use crate::RenderError;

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

/// Where in the window a text stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    /// In the top left corner, out of the way.
    Corner,
    /// In the middle, where it is seen first.
    Middle,
}

/// Draws `paragraphs` at `spot` in the window of `canvas`, over what is
/// drawn there, each from a line of its own on.
pub(super) fn draw(
    canvas: &mut WindowCanvas,
    paragraphs: &[&str],
    spot: Spot,
) -> Result<(), RenderError> {
    // The picture is drawn in its own pixels, wherever they fall on the
    // screen. Text is legible in those of the screen, each dot of it a
    // whole number of them.
    let (width, height, scaled) = canvas.logical_size();
    canvas
        .set_logical_size(0, 0, SDL_LOGICAL_PRESENTATION_DISABLED)
        .map_err(backend)?;
    let drawn = draw_on_the_screen(canvas, paragraphs, spot);
    // Back as it was, whatever came of it: where the pointer is in the
    // picture goes by it too.
    canvas.set_scale(1.0, 1.0).map_err(backend)?;
    canvas
        .set_logical_size(width, height, scaled)
        .map_err(backend)?;
    drawn
}

fn draw_on_the_screen(
    canvas: &mut WindowCanvas,
    paragraphs: &[&str],
    spot: Spot,
) -> Result<(), RenderError> {
    let dot = (canvas.window().display_scale() * MAGNIFIED)
        .round()
        .max(1.0);
    canvas.set_scale(dot, dot).map_err(backend)?;

    let (width, height) = canvas.window().size_in_pixels();
    let columns = columns(width, dot);
    let lines: Vec<String> = paragraphs
        .iter()
        .flat_map(|paragraph| wrapped(paragraph, columns))
        .collect();
    let longest = lines.iter().map(|line| line.chars().count()).max();
    let around = f32::from(2 * PADDING);
    let box_width = f32::from(CHARACTER) * short(longest.unwrap_or_default()) + around;
    let box_height = f32::from(LINE) * short(lines.len()) + around;
    let (left, top) = match spot {
        Spot::Corner => (f32::from(MARGIN), f32::from(MARGIN)),
        Spot::Middle => (
            in_the_middle(width, dot, box_width),
            in_the_middle(height, dot, box_height),
        ),
    };

    canvas.set_blend_mode(BlendMode::Blend);
    canvas.set_draw_color(BOX);
    canvas
        .fill_rect(FRect::new(left, top, box_width, box_height))
        .map_err(backend)?;
    canvas.set_draw_color(TEXT);
    let inside = f32::from(PADDING);
    for (index, line) in lines.iter().enumerate() {
        let below = f32::from(LINE) * short(index);
        canvas
            .draw_debug_text(line, (left + inside, top + inside + below))
            .map_err(backend)?;
    }
    Ok(())
}

/// Where a box `length` dots long begins, for it to stand in the middle of
/// a window `pixels` long with `dot` pixels to a dot. Never outside of it,
/// and on a whole dot, so that the text is sharp.
#[allow(
    clippy::cast_precision_loss,
    reason = "a window is some thousands of pixels wide"
)]
fn in_the_middle(pixels: u32, dot: f32, length: f32) -> f32 {
    ((pixels as f32 / dot - length) / 2.0).floor().max(0.0)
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
    use super::*;

    #[test]
    fn a_text_wider_than_the_window_is_broken_between_words() {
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

    #[test]
    fn a_box_in_the_middle_has_as_much_room_on_either_side_and_begins_in_the_window() {
        assert_eq!(in_the_middle(400, 2.0, 100.0), 50.0);
        assert_eq!(in_the_middle(401, 2.0, 100.0), 50.0);
        assert_eq!(in_the_middle(100, 2.0, 100.0), 0.0);
    }
}
