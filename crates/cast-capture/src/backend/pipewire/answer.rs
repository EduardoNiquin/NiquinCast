//! What the user of the desktop answered, and when it is remembered.
//!
//! A desktop takes back the answer it is shown and gives another one for it,
//! so that one is kept at once: without it the user would be asked again. An
//! answer to a question may be to a screen that then shows nothing, and it
//! takes the place of one that did. It is kept once a picture has come.

use std::path::PathBuf;

use cast_core::answers;

use crate::Captured;
use crate::backend::Wanted;

/// The answer a desktop is shown, so that it need not ask, and the one it
/// gives for it.
#[derive(Debug)]
pub(super) struct Answer {
    memory: PathBuf,
    /// The one the desktop is shown.
    shown: Option<String>,
    /// The one it gave, until it is kept.
    given: Option<String>,
}

impl Answer {
    /// That of a capturer of what is `wanted`: the one from before, unless
    /// the user is to be asked anew.
    pub(super) fn to(wanted: &Wanted) -> Self {
        let remembered = || answers::remembered_in(&wanted.memory);
        Self {
            memory: wanted.memory.clone(),
            shown: (!wanted.asks_anew).then(remembered).flatten(),
            given: None,
        }
    }

    /// What the desktop is shown, if anything.
    pub(super) fn shown(&self) -> Option<&str> {
        self.shown.as_deref()
    }

    /// Takes the answer that the desktop `gives`, if it lets one be kept.
    pub(super) fn take(&mut self, gives: Option<&str>) {
        self.given = gives.map(str::to_owned);
        if self.shown.is_some() {
            self.keep();
        }
    }

    /// Hears what was `captured` of the screen that was chosen.
    pub(super) fn hear(&mut self, captured: &Captured) {
        if matches!(captured, Captured::Frame(_)) {
            self.keep();
        }
    }

    fn keep(&mut self) {
        if let Some(token) = self.given.take() {
            answers::remember_in(&self.memory, &token);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use cast_frame::{Frame, PixelFormat, Place, PointerNews, Size};

    use super::*;

    const SCREEN: Size = Size::new(2, 2);

    fn a_picture() -> Captured {
        let format = PixelFormat::Bgra8;
        let frame = Frame::from_cpu(SCREEN, format, 8, vec![0; 16], Duration::ZERO);
        Captured::Frame(frame.unwrap())
    }

    /// The answer of a user who answered "the left one" before.
    fn after_another(directory: &tempfile::TempDir, asks_anew: bool) -> Answer {
        let memory = directory.path().join("screen");
        answers::remember_in(&memory, "the left one");
        Answer::to(&Wanted {
            display: None,
            memory,
            asks_anew,
        })
    }

    fn kept(directory: &tempfile::TempDir) -> Option<String> {
        answers::remembered_in(&directory.path().join("screen"))
    }

    #[test]
    fn the_desktop_asks_anew_only_when_it_is_to_and_the_answer_before_is_kept() {
        let directory = tempfile::tempdir().unwrap();

        assert_eq!(after_another(&directory, true).shown(), None);
        let shown = after_another(&directory, false);
        assert_eq!(shown.shown(), Some("the left one"));

        assert_eq!(kept(&directory).as_deref(), Some("the left one"));
    }

    #[test]
    fn a_new_choice_is_kept_once_it_shows_a_picture_and_not_before() {
        let directory = tempfile::tempdir().unwrap();
        let mut answer = after_another(&directory, true);
        answer.take(Some("the right one"));

        let pointer = PointerNews::At(Place::at(1.0, 1.0, SCREEN).unwrap());
        for nothing in [
            Captured::TimedOut,
            Captured::Pointer(pointer),
            Captured::Ended,
        ] {
            answer.hear(&nothing);
            assert_eq!(kept(&directory).as_deref(), Some("the left one"));
        }

        answer.hear(&a_picture());
        assert_eq!(kept(&directory).as_deref(), Some("the right one"));
    }

    #[test]
    fn the_answer_that_takes_the_place_of_a_spent_one_is_kept_at_once() {
        let directory = tempfile::tempdir().unwrap();
        let mut answer = after_another(&directory, false);

        answer.take(Some("the left one, once more"));

        let kept = kept(&directory);
        assert_eq!(kept.as_deref(), Some("the left one, once more"));
    }

    #[test]
    fn an_answer_that_is_not_to_be_kept_leaves_the_one_before() {
        let directory = tempfile::tempdir().unwrap();
        let mut answer = after_another(&directory, true);

        answer.take(None);
        answer.hear(&a_picture());

        assert_eq!(kept(&directory).as_deref(), Some("the left one"));
    }
}
