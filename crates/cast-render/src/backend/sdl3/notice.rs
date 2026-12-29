//! What the user has to know while there is no picture to look at.

use sdl3::render::WindowCanvas;

use super::text::{self, Spot};
use crate::RenderError;

/// A text in the middle of the window, over what it showed last.
#[derive(Debug)]
pub(super) struct Notice {
    text: String,
    /// How to get rid of the window.
    way_out: &'static str,
}

impl Notice {
    pub(super) fn saying(text: &str, way_out: &'static str) -> Self {
        Self {
            text: text.to_owned(),
            way_out,
        }
    }

    pub(super) fn draw(&self, canvas: &mut WindowCanvas) -> Result<(), RenderError> {
        text::draw(canvas, &[&self.text, self.way_out], Spot::Middle)
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::Size;

    use super::super::tests::{InMemory, RED, WHITE, quarters};
    use crate::Renderer;

    /// How many pixels of the text are seen in the middle half of the
    /// window, which is black or red but for it.
    fn text_in_the_middle(renderer: &InMemory) -> usize {
        let shown = renderer.shown();
        let pixels = (50..150).flat_map(|y| (100..300).map(move |x| (x, y)));
        pixels.filter(|&(x, y)| shown.at(x, y) == WHITE).count()
    }

    #[test]
    fn a_notice_is_seen_at_once_before_there_is_any_picture() {
        let mut renderer = InMemory::with_window(Size::new(400, 200));
        assert_eq!(text_in_the_middle(&renderer), 0);

        let is_seen = renderer.notice("nobody is there").unwrap();

        assert!(is_seen);
        let text = text_in_the_middle(&renderer);
        assert!(text > 100, "{text} pixels of the text are seen");
        // Also once the window was painted again for a reason of its own.
        renderer.repaint().unwrap();
        assert_eq!(text_in_the_middle(&renderer), text);
        assert_eq!(renderer.presented, 0, "a notice is no frame");
    }

    #[test]
    fn a_notice_stands_over_the_last_picture_and_goes_with_the_next() {
        let mut renderer = InMemory::with_window(Size::new(400, 200));
        let red = quarters(Size::new(16, 8), [RED; 4], 0);
        renderer.present(&red).unwrap();

        renderer.notice("it is over").unwrap();
        assert!(text_in_the_middle(&renderer) > 100);
        assert_eq!(renderer.shown().at(5, 5), RED);

        renderer.present(&red).unwrap();
        assert_eq!(text_in_the_middle(&renderer), 0);
        assert_eq!(renderer.shown().at(200, 100), RED);
    }
}
