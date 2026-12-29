use cast_frame::{Key, Place, Size};

use super::super::testing::PlayedWindows;
use super::*;
use crate::Point;

const MS: Duration = Duration::from_millis(1);
const LEFT: Switch = Switch::Button(Button::Left);
const CONTROL_KEY: Switch = Switch::Key(Key(0xE0));
const A: Switch = Switch::Key(Key(0x04));
const PAUSE: Switch = Switch::Key(Key(0x48));

const fn scan(code: u8, extended: bool) -> Contact {
    Contact::Key(Stroke::Scan { code, extended })
}

/// The contacts of [`A`] and [`CONTROL_KEY`].
const A_CONTACT: Contact = scan(0x1E, false);
const CONTROL_CONTACT: Contact = scan(0x1D, false);

/// A hand whose keys repeat after 250 ms, every 400 ms.
fn hand_on(windows: &PlayedWindows) -> Hand<PlayedWindows> {
    Hand::on(windows.clone(), Rhythm::of(0, 0))
}

/// What Windows is told of a hand that does `actions`, all of which it
/// takes.
fn told_of(windows: &PlayedWindows, actions: &[Action]) -> Vec<Event> {
    let mut hand = hand_on(windows);
    for &action in actions {
        assert!(hand.act(action, Instant::now()), "{action:?} was left out");
    }
    windows.taken()
}

#[test]
fn places_are_shares_of_the_desktop_as_it_is_by_then() {
    let windows = PlayedWindows::default();
    let mut hand = hand_on(&windows);
    let middle = Action::MoveTo(Point { x: 960.0, y: 540.0 });

    assert!(hand.act(middle, Instant::now()));
    // Another display was put to the left of it.
    windows.arrange(WholeDesktop {
        x: -1_920,
        y: 0,
        size: Size::new(3_840, 1_080),
    });
    assert!(hand.act(middle, Instant::now()));

    let half = 0x8000;
    let place = |x| Event::Place(Place { x, y: half });
    assert_eq!(windows.taken(), [place(half), place(0xC000)]);
}

#[test]
fn motion_is_told_in_whole_counts_and_nothing_of_it_is_lost() {
    let part = Action::MoveBy(Motion {
        right: 100,
        down: -300,
    });

    let told = told_of(&PlayedWindows::default(), &[part, part, part]);

    // 300 and -900 parts of 256 in all.
    let motion = |right, down| Event::Motion { right, down };
    assert_eq!(told, [motion(0, -1), motion(0, -1), motion(1, -1)]);
}

#[test]
fn motion_of_less_than_a_count_waits_for_more() {
    let part = Action::MoveBy(Motion { right: 9, down: 0 });

    assert_eq!(told_of(&PlayedWindows::default(), &[part]), []);
}

#[test]
fn the_wheel_is_turned_in_parts_of_a_notch_and_down_is_towards_the_user() {
    let turned = |right, down| Action::Scroll(Wheel { right, down });

    let told = told_of(
        &PlayedWindows::default(),
        &[turned(0, 40), turned(-7, 0), turned(3, -120)],
    );

    let expected = [
        Event::WheelUp(-40),
        Event::WheelRight(-7),
        Event::WheelUp(120),
        Event::WheelRight(3),
    ];
    assert_eq!(told, expected);
}

#[test]
fn a_button_does_what_it_is_for_though_the_user_has_swapped_two() {
    let windows = PlayedWindows::default();
    windows.swap_buttons(true);
    let mut hand = hand_on(&windows);
    let now = Instant::now();

    hand.act(Action::Press(LEFT), now);
    // What went down comes up.
    windows.swap_buttons(false);
    hand.act(Action::Release(LEFT), now);
    hand.act(Action::Press(LEFT), now);

    let [left, right] = [Button::Left, Button::Right].map(Contact::Button);
    let expected = [Event::Down(right), Event::Up(right), Event::Down(left)];
    assert_eq!(windows.taken(), expected);
}

#[test]
fn pause_with_control_held_is_break_until_it_comes_up() {
    let windows = PlayedWindows::default();

    let told = told_of(
        &windows,
        &[
            Action::Press(PAUSE),
            Action::Release(PAUSE),
            Action::Press(CONTROL_KEY),
            Action::Press(PAUSE),
            Action::Release(CONTROL_KEY),
            Action::Release(PAUSE),
        ],
    );

    let pause = Contact::Key(Stroke::Pause);
    let expected = [
        Event::Down(pause),
        Event::Up(pause),
        Event::Down(CONTROL_CONTACT),
        Event::Down(scan(0x46, true)),
        Event::Up(CONTROL_CONTACT),
        Event::Up(scan(0x46, true)),
    ];
    assert_eq!(told, expected);
}

#[test]
fn what_is_no_key_of_windows_and_what_is_not_down_are_left_out() {
    let windows = PlayedWindows::default();
    let mut hand = hand_on(&windows);
    let power = Switch::Key(Key(0x66));

    assert!(!hand.act(Action::Press(power), Instant::now()));
    assert!(!hand.act(Action::Release(A), Instant::now()));

    assert_eq!(windows.taken(), []);
    assert_eq!(hand.due(Instant::now()), None);
}

#[test]
fn the_key_that_went_down_last_is_repeated_until_it_comes_up() {
    let windows = PlayedWindows::default();
    let mut hand = hand_on(&windows);
    let start = Instant::now();
    hand.act(Action::Press(CONTROL_KEY), start);
    hand.act(Action::Press(A), start);
    // A button is no key.
    hand.act(Action::Press(LEFT), start);
    let pressed = windows.taken().len();

    hand.tend(start + 249 * MS);
    assert_eq!(windows.taken().len(), pressed);
    assert_eq!(hand.due(start), Some(start + 250 * MS));
    hand.tend(start + 250 * MS);
    assert_eq!(windows.taken()[pressed..], [Event::Down(A_CONTACT)]);

    hand.act(Action::Release(CONTROL_KEY), start);
    assert_eq!(hand.due(start), Some(start + 650 * MS));
    hand.act(Action::Release(A), start);
    assert_eq!(hand.due(start), None);
}

#[test]
fn what_windows_refuses_is_left_out_and_not_done_later() {
    let windows = PlayedWindows::default();
    let mut hand = hand_on(&windows);
    let now = Instant::now();
    windows.refuse(true);

    let place = Action::MoveTo(Point { x: 1.0, y: 1.0 });
    for action in [place, Action::Press(A), Action::Release(A)] {
        assert!(!hand.act(action, now), "{action:?}");
    }

    windows.refuse(false);
    hand.tend(now + 5_000 * MS);
    assert_eq!(windows.taken(), []);
}

#[test]
fn a_key_that_windows_refuses_to_repeat_is_not_repeated_any_more() {
    let windows = PlayedWindows::default();
    let mut hand = hand_on(&windows);
    let start = Instant::now();
    hand.act(Action::Press(A), start);

    windows.refuse(true);
    hand.tend(start + 250 * MS);
    windows.refuse(false);
    hand.tend(start + 5_000 * MS);

    assert_eq!(windows.taken(), [Event::Down(A_CONTACT)]);
    // It is held all the same.
    assert!(hand.act(Action::Release(A), start));
}

#[test]
fn what_windows_refused_to_let_go_of_comes_up_before_anything_else() {
    let windows = PlayedWindows::default();
    let mut hand = hand_on(&windows);
    let now = Instant::now();
    hand.act(Action::Press(A), now);
    windows.refuse(true);
    assert!(!hand.act(Action::Release(A), now));
    // It is tried again by itself too.
    assert_eq!(hand.due(now), Some(now + RETRY_AFTER));
    windows.refuse(false);

    assert!(hand.act(Action::Press(A), now));

    let expected = [
        Event::Down(A_CONTACT),
        Event::Up(A_CONTACT),
        Event::Down(A_CONTACT),
    ];
    assert_eq!(windows.taken(), expected);
}

#[test]
fn a_hand_that_lets_go_holds_nothing() {
    let windows = PlayedWindows::default();
    let mut hand = hand_on(&windows);
    let now = Instant::now();
    hand.act(Action::Press(A), now);
    hand.act(Action::Press(LEFT), now);

    hand.let_go();
    // What came up is not let go of again.
    hand.let_go();

    let left = Contact::Button(Button::Left);
    let expected = [Event::Up(left), Event::Up(A_CONTACT)];
    assert_eq!(windows.taken()[2..], expected);
    assert_eq!(hand.due(now), None);
}
