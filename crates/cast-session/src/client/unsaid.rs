//! What the user of a client did and its host was not told yet.

use std::collections::VecDeque;

use cast_frame::{Input, Pad, PadSlot};

/// The most that waits. A user does this much in a second or more, with a
/// mouse that reports its place 1,000 times a second and a wheel that turns
/// all the while; a connection that takes nothing for so long has stalled.
const MOST: usize = 1_024;

/// Waits to be told to the host, in the order it was done.
///
/// Nothing is left out but the way to where things are: of places of the
/// pointer that follow one another with nothing done between them only the
/// newest counts, since a pointer is wanted where it is and not where it
/// was. Motions of the mouse that follow one another so are one, as far as
/// all of them together. Of the sticks and triggers of a gamepad the newest
/// counts too, for as long as the same buttons are down on it: one that is
/// pressed and let go of is told as both. The pointer and the gamepads do
/// not count as something done in between for one another: they have no part
/// in each other.
///
/// When more would wait than may, all of it is given up, and the host is
/// told to let go of what it holds down instead: keys that are pressed long
/// after they were typed do harm, and one whose release was lost would stay
/// down. What is kept is how the gamepads are held by then, which is not
/// late: it is how they are.
#[derive(Debug, Default)]
pub(super) struct Unsaid(VecDeque<Input>);

impl Unsaid {
    /// Adds that the user did `input`.
    pub(super) fn add(&mut self, input: Input) {
        if let Some(waiting) = self.one_with(input) {
            *waiting = match (*waiting, input) {
                (Input::Motion(before), Input::Motion(next)) => Input::Motion(before.and(next)),
                _ => input,
            };
            return;
        }
        if self.0.len() == MOST {
            let pads = self.pads();
            self.0.clear();
            self.0.push_back(Input::LetGo);
            self.0.extend(pads);
        }
        self.0.push_back(input);
    }

    /// What waits and is told as one with `input`.
    fn one_with(&mut self, input: Input) -> Option<&mut Input> {
        let of_the_same = |waiting: &Input| match (waiting, input) {
            (Input::Pad(waiting, _), Input::Pad(slot, _)) => *waiting == slot,
            (Input::Pointer(_) | Input::Motion(_), Input::Pointer(_) | Input::Motion(_)) => true,
            _ => false,
        };
        self.0
            .iter_mut()
            .rev()
            .take_while(|waiting| {
                matches!(
                    waiting,
                    Input::Pointer(_) | Input::Motion(_) | Input::Pad(..)
                )
            })
            .find(|waiting| of_the_same(waiting))
            .filter(|waiting| match (waiting, input) {
                (Input::Pad(_, before), Input::Pad(_, now)) => {
                    let buttons = |held: &Option<Pad>| held.map(|pad| pad.buttons);
                    buttons(before) == buttons(&now)
                }
                // A motion starts at the place before it, and ends at the
                // one after it.
                (Input::Pointer(_), Input::Motion(_)) | (Input::Motion(_), Input::Pointer(_)) => {
                    false
                }
                _ => true,
            })
    }

    /// How each gamepad of which something waits is held after all of it.
    fn pads(&self) -> impl Iterator<Item = Input> + use<> {
        let mut pads = [None; PadSlot::COUNT];
        for input in &self.0 {
            match *input {
                Input::Pad(slot, held) => pads[slot.index()] = Some(held),
                Input::LetGo => {
                    for pad in pads.iter_mut().flatten().flatten() {
                        *pad = Pad::default();
                    }
                }
                Input::Pointer(_)
                | Input::Motion(_)
                | Input::Wheel(_)
                | Input::Down(_)
                | Input::Up(_)
                | Input::NextDisplay => {}
            }
        }
        let known = PadSlot::ALL.into_iter().zip(pads);
        known.filter_map(|(slot, held)| Some(Input::Pad(slot, held?)))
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
    use cast_frame::{Button, Key, Motion, PadButton, PadButtons, Place, Stick, Switch, Wheel};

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

    const FIRST: PadSlot = PadSlot::ALL[0];
    const SECOND: PadSlot = PadSlot::ALL[1];

    /// The gamepad at `slot`, with its left stick at `x`, and its lowest
    /// button `down` or not.
    fn pad(slot: PadSlot, x: i16, down: bool) -> Input {
        let pad = Pad {
            buttons: PadButtons::default().with(PadButton::South, down),
            left: Stick { x, y: 0 },
            ..Pad::default()
        };
        Input::Pad(slot, Some(pad))
    }

    #[test]
    fn of_a_stick_only_the_newest_place_counts_and_of_a_button_every_press() {
        let mut unsaid = Unsaid::default();

        for x in 1..=3 {
            unsaid.add(pad(FIRST, x, false));
        }
        unsaid.add(pad(FIRST, 4, true));
        unsaid.add(pad(FIRST, 5, true));
        unsaid.add(pad(FIRST, 6, false));
        unsaid.add(pad(FIRST, 7, false));

        let expected = [(3, false), (5, true), (7, false)];
        assert_eq!(
            all_of(unsaid),
            expected.map(|(x, down)| pad(FIRST, x, down))
        );
    }

    #[test]
    fn pads_and_the_pointer_are_told_as_they_are_however_they_take_turns() {
        let mut unsaid = Unsaid::default();

        for x in 0..100 {
            unsaid.add(pad(FIRST, x, false));
            unsaid.add(at(x.unsigned_abs()));
            unsaid.add(pad(SECOND, -x, false));
        }

        let expected = [pad(FIRST, 99, false), at(99), pad(SECOND, -99, false)];
        assert_eq!(all_of(unsaid), expected);
    }

    #[test]
    fn a_motion_and_a_place_keep_their_order_whatever_a_pad_does_between() {
        let by = |right| Input::Motion(Motion { right, down: 0 });
        let mut unsaid = Unsaid::default();

        // Moved from the first place, and then put at the second.
        for input in [at(1), pad(PadSlot::ALL[0], 1, false), by(2), at(3)] {
            unsaid.add(input);
        }
        // Moved from there, with the stick still on its way.
        for input in [by(4), pad(PadSlot::ALL[0], 5, false), by(6)] {
            unsaid.add(input);
        }

        let expected = [at(1), pad(PadSlot::ALL[0], 5, false), by(2), at(3), by(10)];
        assert_eq!(all_of(unsaid), expected);
    }

    #[test]
    fn a_pad_does_not_overtake_what_was_done_before_it() {
        let key = Input::Down(Switch::Key(Key(4)));
        let done = [
            pad(FIRST, 1, false),
            key,
            pad(FIRST, 2, false),
            Input::LetGo,
            pad(FIRST, 3, false),
        ];
        let mut unsaid = Unsaid::default();

        for input in done {
            unsaid.add(input);
        }

        assert_eq!(all_of(unsaid), done);
    }

    #[test]
    fn a_pad_that_is_unplugged_and_back_is_told_as_that() {
        let gone = Input::Pad(FIRST, None);
        let done = [pad(FIRST, 1, false), gone, pad(FIRST, 0, false)];
        let mut unsaid = Unsaid::default();

        for input in done {
            unsaid.add(input);
        }

        assert_eq!(all_of(unsaid), done);
    }

    #[test]
    fn when_too_much_waits_the_pads_are_told_as_they_are_by_then() {
        let mut unsaid = Unsaid::default();
        let gone = Input::Pad(PadSlot::ALL[2], None);
        // The first is held when the window loses the focus, and the second
        // after it is back.
        for input in [
            pad(FIRST, 5, true),
            gone,
            Input::LetGo,
            pad(SECOND, 9, true),
        ] {
            unsaid.add(input);
        }
        while unsaid.0.len() < MOST {
            unsaid.add(Input::Down(LEFT));
        }

        unsaid.add(Input::Up(LEFT));

        let expected = [
            Input::LetGo,
            pad(FIRST, 0, false),
            pad(SECOND, 9, true),
            gone,
            Input::Up(LEFT),
        ];
        assert_eq!(all_of(unsaid), expected);
    }
}
