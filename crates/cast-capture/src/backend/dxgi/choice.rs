//! Which of the displays of a machine is shown.

use cast_core::displays::Display;

/// The display that somebody chose, and the one that is shown.
#[derive(Debug, Clone)]
pub(super) struct Choice {
    /// The id of the one that was chosen, if anybody chose.
    chosen: Option<String>,
    /// The id of the one that was last asked for. It is another than the
    /// chosen one while that is not there, and goes on being shown when that
    /// comes back.
    shown: Option<String>,
}

impl Choice {
    pub(super) const fn of(id: Option<String>) -> Self {
        Self {
            chosen: id,
            shown: None,
        }
    }

    /// Which of `displays` is to be shown now, by its place among them. While
    /// the one that was chosen is not there it is the main one, so that a
    /// computer that was taken off its desk can still be seen.
    pub(super) fn show(&mut self, displays: &[Display]) -> Option<usize> {
        let chosen = place_of(self.chosen.as_deref(), displays);
        let shown = chosen.or_else(|| displays.iter().position(|display| display.is_main))?;
        self.shown = Some(displays[shown].id.clone());
        Some(shown)
    }

    /// Goes on to the one of `displays` after the one that is shown, and says
    /// whether that is another. After one that is gone comes the one that is
    /// shown in its place.
    pub(super) fn go_on(&mut self, displays: &[Display]) -> bool {
        let before = self.shown.clone();
        let next = match place_of(before.as_deref(), displays) {
            Some(shown) => Some((shown + 1) % displays.len()),
            None => self.show(displays),
        };
        let Some(next) = next else {
            return false;
        };
        let next = Some(displays[next].id.clone());
        self.chosen.clone_from(&next);
        self.shown = next;
        self.shown != before
    }

    /// The id of the display that is shown, once one was.
    pub(super) fn shown(&self) -> Option<&str> {
        self.shown.as_deref()
    }

    /// Turns to the one of `displays` with this `id`, as if somebody had chosen
    /// it, and says whether another is shown then.
    pub(super) fn turn_to(&mut self, id: &str, displays: &[Display]) -> bool {
        let before = self.shown.take();
        self.chosen = Some(id.to_owned());
        self.show(displays);
        self.shown != before
    }
}

/// Where the display called `id` is among `displays`.
fn place_of(id: Option<&str>, displays: &[Display]) -> Option<usize> {
    displays.iter().position(|d| Some(d.id.as_str()) == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Displays beside each other, of which the second is the main one.
    fn three() -> Vec<Display> {
        let display = |(id, x): (&str, i32)| Display {
            id: id.to_owned(),
            is_main: x == 0,
            x,
            y: 0,
            width: 1_920,
            height: 1_080,
        };
        let all = [("left", -1_920), ("middle", 0), ("right", 1_920)];
        all.map(display).to_vec()
    }

    fn chosen(id: &str) -> Choice {
        Choice::of(Some(id.to_owned()))
    }

    #[test]
    fn the_chosen_display_is_shown_and_the_main_one_without_a_choice() {
        assert_eq!(chosen("right").show(&three()), Some(2));
        assert_eq!(chosen("left").show(&three()), Some(0));
        assert_eq!(Choice::of(None).show(&three()), Some(1));
    }

    #[test]
    fn the_main_display_stands_in_for_one_that_is_not_there_until_it_is_back() {
        let mut choice = chosen("right");
        let without_it = &three()[..2];

        assert_eq!(choice.show(without_it), Some(1));
        assert_eq!(choice.show(&three()), Some(2));
        assert_eq!(choice.show(&[]), None);
    }

    #[test]
    fn after_the_last_display_comes_the_first() {
        let mut choice = Choice::of(None);
        assert_eq!(choice.show(&three()), Some(1));

        let shown: Vec<_> = (0..3)
            .map(|_| {
                assert!(choice.go_on(&three()));
                choice.show(&three()).unwrap()
            })
            .collect();

        assert_eq!(shown, [2, 0, 1]);
    }

    #[test]
    fn the_next_display_is_the_one_after_what_is_shown_and_not_after_the_chosen_one() {
        let mut choice = chosen("left");
        // The middle one stands in for it, and goes on when it is back.
        assert_eq!(choice.show(&three()[1..]), Some(0));

        assert!(choice.go_on(&three()));

        assert_eq!(choice.show(&three()), Some(2));
    }

    #[test]
    fn the_next_after_a_display_that_is_gone_is_the_one_that_stands_in_for_it() {
        let mut choice = chosen("right");
        choice.show(&three());

        assert!(choice.go_on(&three()[..2]));

        // It was gone on to, so it stays when the other is back.
        assert_eq!(choice.show(&three()), Some(1));
    }

    #[test]
    fn a_second_step_goes_on_from_the_first_though_nothing_was_shown_between() {
        let mut choice = chosen("left");
        choice.show(&three());

        assert!(choice.go_on(&three()) && choice.go_on(&three()));

        assert_eq!(choice.show(&three()), Some(2));
    }

    #[test]
    fn a_display_that_was_shown_before_is_turned_to_by_its_id() {
        let mut choice = Choice::of(None);
        assert_eq!(choice.shown(), None);
        choice.show(&three());
        assert_eq!(choice.shown(), Some("middle"));

        assert!(choice.turn_to("right", &three()));
        assert_eq!(choice.show(&three()), Some(2));
        assert!(!choice.turn_to("right", &three()));

        // Not there for a moment, as when its card starts anew.
        assert!(choice.turn_to("left", &three()[1..]));
        assert_eq!(choice.shown(), Some("middle"));
        assert_eq!(choice.show(&three()), Some(0));
    }

    #[test]
    fn there_is_no_other_display_where_there_is_one_or_none() {
        let mut choice = Choice::of(None);
        choice.show(&three()[1..2]);

        assert!(!choice.go_on(&three()[1..2]));
        assert!(!choice.go_on(&[]));
    }
}
