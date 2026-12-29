//! Which of the displays of a machine is shown.

use cast_core::displays::Display;

/// The display that somebody chose, if anybody did, by its id.
#[derive(Debug, Clone)]
pub(super) struct Choice(Option<String>);

impl Choice {
    pub(super) const fn of(id: Option<String>) -> Self {
        Self(id)
    }

    /// Which of `displays` it is, by its place among them. While the one that
    /// was chosen is not there it is the main one, so that a computer that was
    /// taken off its desk can still be seen.
    pub(super) fn among(&self, displays: &[Display]) -> Option<usize> {
        let chosen = self.0.as_deref();
        let chosen = displays.iter().position(|d| Some(d.id.as_str()) == chosen);
        chosen.or_else(|| displays.iter().position(|display| display.is_main))
    }

    /// Goes on to the one of `displays` after the one that it is, and says
    /// whether that is another.
    pub(super) fn go_on(&mut self, displays: &[Display]) -> bool {
        let Some(shown) = self.among(displays) else {
            return false;
        };
        let next = (shown + 1) % displays.len();
        self.0 = Some(displays[next].id.clone());
        next != shown
    }
}

/// The part of the `path` of a monitor that stays the same: which model it
/// is, and where it is plugged in. Windows says all of it as
/// `\\?\DISPLAY#<model>#<where>#{<what kind of thing it is>}`.
pub(super) fn id_in(path: &str) -> Option<String> {
    let mut parts = path.split('#').skip(1);
    let (model, place) = (parts.next()?, parts.next()?);
    Some(format!("{model}#{place}"))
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
        assert_eq!(chosen("right").among(&three()), Some(2));
        assert_eq!(chosen("left").among(&three()), Some(0));
        assert_eq!(Choice::of(None).among(&three()), Some(1));
    }

    #[test]
    fn the_main_display_stands_in_for_one_that_is_not_there_until_it_is_back() {
        let choice = chosen("right");
        let without_it = &three()[..2];

        assert_eq!(choice.among(without_it), Some(1));
        assert_eq!(choice.among(&three()), Some(2));
        assert_eq!(choice.among(&[]), None);
    }

    #[test]
    fn after_the_last_display_comes_the_first() {
        let mut choice = Choice::of(None);

        let shown: Vec<_> = (0..3)
            .map(|_| {
                assert!(choice.go_on(&three()));
                choice.among(&three()).unwrap()
            })
            .collect();

        assert_eq!(shown, [2, 0, 1]);
    }

    #[test]
    fn there_is_no_other_display_where_there_is_one_or_none() {
        let mut choice = Choice::of(None);

        assert!(!choice.go_on(&three()[1..2]));
        assert!(!choice.go_on(&[]));
    }

    #[test]
    fn a_monitor_is_known_by_its_model_and_where_it_is_plugged_in() {
        let path =
            r"\\?\DISPLAY#ABC1234#5&1a2b3c4d&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

        assert_eq!(id_in(path).as_deref(), Some("ABC1234#5&1a2b3c4d&0&UID4353"));
        for nothing in ["", r"\\.\DISPLAY1", r"\\?\DISPLAY#ABC1234"] {
            assert_eq!(id_in(nothing), None, "{nothing:?}");
        }
    }
}
