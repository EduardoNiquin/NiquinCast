//! Injector and gamepads that do nothing and remember what they were told.
//!
//! They stand in for a real machine in tests and CI.

mod gamepads;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

pub use self::gamepads::SyntheticGamepads;
use crate::{Action, Injector, InputError};

/// How much each of them remembers: the newest of what it was told.
const MOST_REMEMBERED: usize = 1_024;

/// Remembers what it is told to do. A clone remembers the same, so that a
/// test can keep one and give the other away.
#[derive(Debug, Clone, Default)]
pub struct SyntheticInjector {
    actions: Arc<Mutex<VecDeque<Action>>>,
}

impl SyntheticInjector {
    /// What it was told to do, oldest first: the newest 1,024 actions.
    #[must_use]
    pub fn actions(&self) -> Vec<Action> {
        let actions = self.actions.lock().unwrap_or_else(PoisonError::into_inner);
        actions.iter().copied().collect()
    }
}

impl Injector for SyntheticInjector {
    fn inject(&mut self, action: Action) -> Result<bool, InputError> {
        let mut actions = self.actions.lock().unwrap_or_else(PoisonError::into_inner);
        if actions.len() == MOST_REMEMBERED {
            actions.pop_front();
        }
        actions.push_back(action);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Button, Key, Switch, Wheel};

    use super::*;
    use crate::Point;

    #[test]
    fn a_clone_remembers_what_was_done_in_order() {
        let kept = SyntheticInjector::default();
        let mut given: Box<dyn Injector> = Box::new(kept.clone());
        let button = Switch::Button(Button::Left);
        let actions = [
            Action::MoveTo(Point { x: 1.0, y: 2.0 }),
            Action::Press(button),
            Action::Release(button),
            Action::Scroll(Wheel { right: 0, down: 40 }),
            Action::Press(Switch::Key(Key(0x04))),
        ];

        for action in actions {
            assert!(given.inject(action).unwrap());
        }

        assert_eq!(kept.actions(), actions);
    }

    #[test]
    fn the_oldest_actions_are_forgotten() {
        let mut injector = SyntheticInjector::default();
        let place = |x: u16| {
            Action::MoveTo(Point {
                x: x.into(),
                y: 0.0,
            })
        };

        for x in 0..1_030 {
            injector.inject(place(x)).unwrap();
        }

        let actions = injector.actions();
        assert_eq!(actions.len(), MOST_REMEMBERED);
        assert_eq!(actions[0], place(6));
    }
}
