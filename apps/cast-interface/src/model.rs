//! What the interface shows, and when: apart from how it is drawn, so that it
//! is tested without a display.

pub(crate) mod address;
pub(crate) mod computers;
pub(crate) mod login;
pub(crate) mod preferences;
pub(crate) mod screen;
pub(crate) mod this_computer;
mod updates;

use cast_identity::KnownClient;
use cast_updates::Version;

use self::computers::Computers;
use self::login::Login;
use self::preferences::Preferences;
use self::screen::Screen;
use self::this_computer::ThisComputer;
use self::updates::Updates;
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
    pub(crate) screen: Screen,
    pub(crate) login: Login,
    pub(crate) preferences: Preferences,
    updates: Updates,
}

impl Model {
    /// What there is to show of `machine`.
    pub(crate) fn of(machine: &dyn Machine) -> Self {
        Self {
            page: Page::Computers,
            computers: Computers::of(machine),
            this_computer: ThisComputer::of(machine),
            screen: Screen::default(),
            login: Login::default(),
            preferences: Preferences::of(machine),
            updates: Updates::of(machine),
        }
    }

    /// The version that is newer than this one, for a user who wants to hear
    /// of it.
    pub(crate) fn newer_version(&self) -> Option<Version> {
        let wants = self.preferences.settings().look_for_updates;
        self.updates.newer(wants)
    }

    /// Lets others come in from now on, at a port that can be used instead of
    /// the one that cannot.
    pub(crate) fn start_on_another_port(&mut self, machine: &dyn Machine) {
        let listen = self.preferences.settings().listen;
        if let Some(address) = machine.another_port(listen) {
            self.preferences.listen_on(address, machine);
        }
        self.this_computer
            .start(machine, self.preferences.settings());
    }

    /// Has the user say where `client` is, which may come in to this computer,
    /// so that this one can show it too.
    pub(crate) fn begin_seeing(&mut self, client: &KnownClient) {
        self.computers.begin_adding_known(client);
        self.page = Page::Computers;
    }

    /// Looks what has changed, which it may at any time and by the doing of
    /// other programs.
    pub(crate) fn refresh(&mut self, machine: &dyn Machine) {
        self.computers.refresh(machine);
        if let Some(server) = self.computers.take_server() {
            self.preferences.take_server(&server, machine);
        }
        if self.page == Page::Settings {
            self.preferences.has_a_new_server = false;
        }
        self.this_computer
            .refresh(machine, self.preferences.settings());
        self.computers
            .hear_of_the_leave(machine, &mut self.this_computer);
        let is_seen = self.page == Page::ThisComputer;
        self.screen.refresh(machine, is_seen);
        self.login.refresh(machine, is_seen);
        self.preferences.refresh();
        let wants_updates = self.preferences.settings().look_for_updates;
        self.updates.refresh(machine, wants_updates);
    }
}

/// `text` as the name of something, or none if there is nothing in it.
fn name_in(text: &str) -> Option<String> {
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{OTHER_PORT, Pretended};

    #[test]
    fn a_port_that_was_free_once_is_used_from_then_on() {
        let machine = Pretended::default();
        let mut model = Model::of(&machine);

        model.start_on_another_port(&machine);

        let started_on = machine.host_orders.borrow()[0].listen;
        assert_eq!(started_on.port(), OTHER_PORT);
        // Where the others find it has to stay the same.
        let kept = Preferences::of(&machine);
        assert_eq!(kept.settings().listen, started_on);
        assert_eq!(kept.draft.listen, started_on.to_string());
    }
}
