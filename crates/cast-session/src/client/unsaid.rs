//! What the user of a client did and its host was not told yet.

use std::collections::VecDeque;

use cast_frame::Input;

/// The most that waits. A user does this much in a second or more, with a
/// mouse that reports its place 1,000 times a second and a wheel that turns
/// all the while; a connection that takes nothing for so long has stalled.
const MOST: usize = 1_024;

/// Waits to be told to the host, in the order it was done.
///
/// Nothing is left out but the way of the pointer: of places that follow
/// one another with nothing done between them only the newest counts, since
/// a pointer is wanted where it is and not where it was. Motions that follow
/// one another so are one, as far as all of them together. When more would
/// wait than may, all of it is given up, and the host is told to let go of
/// what it holds down instead: keys that are pressed long after they were
/// typed do harm, and one whose release was lost would stay down.
#[derive(Debug, Default)]
pub(super) struct Unsaid(VecDeque<Input>);

impl Unsaid {
    /// Adds that the user did `input`.
    pub(super) fn add(&mut self, input: Input) {
        match (self.0.back_mut(), input) {
            (Some(newest @ Input::Pointer(_)), Input::Pointer(_)) => {
                *newest = input;
                return;
            }
            (Some(Input::Motion(motion)), Input::Motion(next)) => {
                *motion = motion.and(next);
                return;
            }
            _ => {}
        }
        if self.0.len() == MOST {
            self.0.clear();
            self.0.push_back(Input::LetGo);
        }
        self.0.push_back(input);
    }

    /// Takes what was done first.
    pub(super) fn next(&mut self) -> Option<Input> {
        self.0.pop_front()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Button, Key, Motion, Place, Switch, Wheel};

    use super::*;

    const LEFT: Switch = Switch::Button(Button::Left);

    fn at(x: u16) -> Input {
        Input::Pointer(Place { x, y: 0 })
    }

    fn all_of(mut unsaid: Unsaid) -> Vec<Input> {
        std::iter::from_fn(|| unsaid.next()).collect()
    }

    #[test]
    fn a_button_goes_down_and_comes_up_where_the_pointer_was() {
        let mut unsaid = Unsaid::default();

        for input in [at(1), at(2), Input::Down(LEFT), at(3), at(4), at(5)] {
            unsaid.add(input);
        }
        for input in [Input::Up(LEFT), at(6), at(7)] {
            unsaid.add(input);
        }

        let expected = [at(2), Input::Down(LEFT), at(5), Input::Up(LEFT), at(7)];
        assert_eq!(all_of(unsaid), expected);
    }

    #[test]
    fn motions_add_up_between_what_else_is_done_and_none_is_lost() {
        let by = |right| Input::Motion(Motion { right, down: 1 });
        let twice = |right| Input::Motion(Motion { right, down: 2 });
        let mut unsaid = Unsaid::default();

        for input in [by(300), by(-1), Input::Down(LEFT), by(5), by(6)] {
            unsaid.add(input);
        }
        // Where the pointer is once it is let go, and what comes after.
        for input in [Input::Up(LEFT), at(9), by(7)] {
            unsaid.add(input);
        }

        let expected = [
            twice(299),
            Input::Down(LEFT),
            twice(11),
            Input::Up(LEFT),
            at(9),
            by(7),
        ];
        assert_eq!(all_of(unsaid), expected);
    }

    #[test]
    fn only_the_way_of_the_pointer_is_merged() {
        let turned = Input::Wheel(Wheel { right: 0, down: 5 });
        let key = Switch::Key(Key(4));
        let mut unsaid = Unsaid::default();
        let done = [
            turned,
            turned,
            Input::Down(key),
            Input::Up(key),
            Input::Down(key),
            Input::Up(key),
            Input::LetGo,
        ];

        for input in done {
            unsaid.add(input);
        }

        assert_eq!(all_of(unsaid), done);
    }

    #[test]
    fn when_too_much_waits_the_host_lets_go_and_goes_on_from_there() {
        let mut unsaid = Unsaid::default();
        for key in 0..MOST {
            let key = Switch::Key(Key(u8::try_from(key % 200).unwrap()));
            unsaid.add(Input::Down(key));
        }
        assert_eq!(unsaid.0.len(), MOST);

        unsaid.add(at(9));
        unsaid.add(Input::Down(LEFT));

        assert_eq!(all_of(unsaid), [Input::LetGo, at(9), Input::Down(LEFT)]);
    }
}
