//! A Windows played for tests.

use std::sync::{Arc, Mutex, MutexGuard};

use cast_frame::Size;

use super::desktop::WholeDesktop;
use super::event::Event;
use super::hand::{Refused, Windows};

/// More events than any test makes: one that never ends runs into it.
const MOST_TAKEN: usize = 1_000;

/// Remembers what it was told. A clone is the same.
#[derive(Debug, Clone)]
pub(super) struct PlayedWindows(Arc<Mutex<Played>>);

#[derive(Debug)]
struct Played {
    taken: Vec<Event>,
    refuses: bool,
    has_swapped_buttons: bool,
    desktop: WholeDesktop,
}

impl Default for PlayedWindows {
    /// One display, of 1,920 by 1,080, that takes everything.
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Played {
            taken: Vec::new(),
            refuses: false,
            has_swapped_buttons: false,
            desktop: WholeDesktop {
                x: 0,
                y: 0,
                size: Size::new(1_920, 1_080),
            },
        })))
    }
}

impl PlayedWindows {
    /// What it took, in order.
    pub(super) fn taken(&self) -> Vec<Event> {
        self.played().taken.clone()
    }

    /// Has it refuse everything from now on, or take it again.
    pub(super) fn refuse(&self, refuses: bool) {
        self.played().refuses = refuses;
    }

    pub(super) fn swap_buttons(&self, swapped: bool) {
        self.played().has_swapped_buttons = swapped;
    }

    pub(super) fn arrange(&self, desktop: WholeDesktop) {
        self.played().desktop = desktop;
    }

    /// Whether only the test has it any more.
    pub(super) fn is_let_go_of(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }

    fn played(&self) -> MutexGuard<'_, Played> {
        self.0.lock().unwrap()
    }
}

impl Windows for PlayedWindows {
    fn desktop(&self) -> WholeDesktop {
        self.played().desktop
    }

    fn has_swapped_buttons(&self) -> bool {
        self.played().has_swapped_buttons
    }

    fn take(&mut self, event: Event) -> Result<(), Refused> {
        let mut played = self.played();
        if played.refuses {
            return Err(Refused("not now".to_owned()));
        }
        assert!(played.taken.len() < MOST_TAKEN, "the test never ends");
        played.taken.push(event);
        Ok(())
    }
}
