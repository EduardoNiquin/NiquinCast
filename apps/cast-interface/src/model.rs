//! What the interface shows, and when: apart from how it is drawn, so that it
//! is tested without a display.

pub(crate) mod address;
pub(crate) mod computers;
pub(crate) mod preferences;
pub(crate) mod this_computer;

use self::computers::Computers;
use self::preferences::Preferences;
use self::this_computer::ThisComputer;
use crate::machine::Machine;

/// One of the pages, of which one is seen at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// The computers that this one can show.
    Computers,
    /// Who comes in to this one.
    ThisComputer,
    Settings,
}

impl Page {
    pub(crate) const ALL: [Self; 3] = [Self::Computers, Self::ThisComputer, Self::Settings];
}

/// All that the interface knows.
pub(crate) struct Model {
    pub(crate) page: Page,
    pub(crate) computers: Computers,
    pub(crate) this_computer: ThisComputer,
    pub(crate) preferences: Preferences,
}

impl Model {
    /// What there is to show of `machine`.
    pub(crate) fn of(machine: &dyn Machine) -> Self {
        Self {
            page: Page::Computers,
            computers: Computers::of(machine),
            this_computer: ThisComputer::of(machine),
            preferences: Preferences::of(machine),
        }
    }

    /// Looks what has changed, which it may at any time and by the doing of
    /// other programs.
    pub(crate) fn refresh(&mut self, machine: &dyn Machine) {
        self.computers.refresh(machine);
        self.this_computer.refresh(machine);
        self.preferences.refresh();
    }
}

/// `text` as the name of something, or none if there is nothing in it.
fn name_in(text: &str) -> Option<String> {
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_owned())
}
