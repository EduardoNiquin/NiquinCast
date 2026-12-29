//! The settings while the user changes them, and what this computer can do.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::sync::mpsc::{Receiver, TryRecvError};

use cast_core::trouble::Trouble;
use cast_rendezvous::{InvalidServerAddress, ServerAddress};

use super::address;
use crate::machine::{Checked, Machine};
use crate::settings::Settings;

/// The settings. What the user changes counts and is kept at once.
pub(crate) struct Preferences {
    /// Those that count.
    settings: Settings,
    /// As they are ticked and typed. What is typed may be nonsense, and does
    /// not count then.
    pub(crate) draft: Draft,
    /// Why they could not be read or kept.
    pub(crate) trouble: Option<Trouble>,
    pub(crate) check: Check,
    /// Whether there is a server that another computer named, and the user has
    /// not been where it is to be seen.
    pub(crate) has_a_new_server: bool,
    /// Whether the user wants to see what the programs say of it themselves.
    pub(crate) shows_details: bool,
}

/// The settings as the user sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is a setting of its own"
)]
pub(crate) struct Draft {
    pub(crate) listen: String,
    pub(crate) megabits: String,
    pub(crate) direct_path: bool,
    /// Empty if there is none.
    pub(crate) server: String,
    pub(crate) sound: bool,
    pub(crate) vsync: bool,
    pub(crate) keep_awake: bool,
    /// The display that others see, by its id. None is the main one.
    pub(crate) display: Option<String>,
    pub(crate) look_for_updates: bool,
}

/// What is known of what this computer can do.
pub(crate) enum Check {
    /// Nobody has asked.
    NotAsked,
    /// The programs are trying it.
    Trying(Receiver<Checked>),
    Done(Checked),
}

impl Draft {
    fn of(settings: &Settings) -> Self {
        Self {
            listen: settings.listen.to_string(),
            megabits: settings.megabits.to_string(),
            direct_path: settings.direct_path,
            server: settings
                .server
                .as_ref()
                .map_or_else(String::new, ToString::to_string),
            sound: settings.sound,
            vsync: settings.vsync,
            keep_awake: settings.keep_awake,
            display: settings.display.clone(),
            look_for_updates: settings.look_for_updates,
        }
    }

    /// The settings that it stands for, with those of `before` where what is
    /// typed is nonsense.
    fn settings(&self, before: &Settings) -> Settings {
        Settings {
            listen: address::to_listen_on(&self.listen).unwrap_or(before.listen),
            megabits: megabits(&self.megabits).unwrap_or(before.megabits),
            direct_path: self.direct_path,
            server: server(&self.server).unwrap_or_else(|_| before.server.clone()),
            sound: self.sound,
            vsync: self.vsync,
            keep_awake: self.keep_awake,
            display: self.display.clone(),
            look_for_updates: self.look_for_updates,
        }
    }

    pub(crate) fn has_an_address(&self) -> bool {
        address::to_listen_on(&self.listen).is_some()
    }

    /// Whether it names a server, or none on purpose.
    pub(crate) fn has_a_server_or_none(&self) -> bool {
        server(&self.server).is_ok()
    }

    pub(crate) fn has_a_rate(&self) -> bool {
        megabits(&self.megabits).is_some()
    }
}

/// The server that `text` means, or none if there is nothing in it. A line
/// that was copied out of a window may have been broken there.
fn server(text: &str) -> Result<Option<ServerAddress>, InvalidServerAddress> {
    let text: String = text.split_whitespace().collect();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse().map(Some)
}

/// The rate that `text` means. A host takes them in bits, of which it counts
/// no more than 32 of its own.
fn megabits(text: &str) -> Option<NonZeroU32> {
    const BITS_IN_ONE: NonZeroU32 = NonZeroU32::new(1_000_000).unwrap();
    let megabits: NonZeroU32 = text.trim().parse().ok()?;
    megabits.checked_mul(BITS_IN_ONE).map(|_| megabits)
}

impl Preferences {
    pub(crate) fn of(machine: &dyn Machine) -> Self {
        let read = machine.settings();
        let trouble = read.as_ref().err().copied();
        let settings = read.unwrap_or_default();
        Self {
            draft: Draft::of(&settings),
            settings,
            trouble,
            check: Check::NotAsked,
            has_a_new_server: false,
            shows_details: false,
        }
    }

    /// Those that count.
    pub(crate) fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Has this computer listen on `address` from the next time on.
    pub(crate) fn listen_on(&mut self, address: SocketAddr, machine: &dyn Machine) {
        self.draft.listen = address.to_string();
        self.changed(machine);
    }

    /// Takes `server`, which a computer handed over that was added, unless the
    /// user has named one.
    pub(crate) fn take_server(&mut self, server: &ServerAddress, machine: &dyn Machine) {
        if self.settings.server.is_none() && self.draft.server.trim().is_empty() {
            self.draft.server = server.to_string();
            self.changed(machine);
            self.has_a_new_server = true;
        }
    }

    /// Has count what the user has changed, and keeps it.
    pub(crate) fn changed(&mut self, machine: &dyn Machine) {
        let settings = self.draft.settings(&self.settings);
        if settings != self.settings {
            self.trouble = machine.keep_settings(&settings).err();
            self.settings = settings;
        }
    }

    /// Has the programs try what this computer can do.
    pub(crate) fn try_everything(&mut self, machine: &dyn Machine) {
        self.check = Check::Trying(machine.check());
    }

    /// Looks what has become of that.
    pub(crate) fn refresh(&mut self) {
        if let Check::Trying(trying) = &self.check {
            match trying.try_recv() {
                Ok(checked) => self.check = Check::Done(checked),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.check = Check::NotAsked,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Pretended, SERVER};

    #[test]
    fn what_is_changed_counts_and_is_kept_at_once() {
        let machine = Pretended::default();
        let mut preferences = Preferences::of(&machine);

        preferences.draft.sound = false;
        preferences.draft.listen = "192.0.2.1".to_owned();
        preferences.changed(&machine);

        assert!(!preferences.settings().sound);
        let listen = preferences.settings().listen.to_string();
        assert_eq!(listen, "192.0.2.1:47800");
        let kept = Preferences::of(&machine);
        assert_eq!(kept.settings(), preferences.settings());
    }

    #[test]
    fn nonsense_does_not_count_while_it_is_typed() {
        let machine = Pretended::default();
        let mut preferences = Preferences::of(&machine);
        let before = preferences.settings().clone();

        for typed in ["", "0", "-3", "many", "4295"] {
            preferences.draft.megabits = typed.to_owned();
            preferences.draft.listen = typed.to_owned();
            preferences.changed(&machine);

            assert!(!preferences.draft.has_a_rate(), "{typed:?}");
            assert!(!preferences.draft.has_an_address(), "{typed:?}");
            assert_eq!(preferences.settings(), &before);
        }
        preferences.draft.megabits = " 4294 ".to_owned();
        preferences.changed(&machine);
        assert_eq!(preferences.settings().megabits.get(), 4294);
    }

    #[test]
    fn a_server_counts_once_all_of_its_line_is_there_and_until_it_is_taken_out() {
        let machine = Pretended::default();
        let mut preferences = Preferences::of(&machine);
        let mut typed = |text: &str| {
            preferences.draft.server = text.to_owned();
            preferences.changed(&machine);
            let named = preferences.settings().server.as_ref();
            let is_right = preferences.draft.has_a_server_or_none();
            (named.map(ToString::to_string), is_right)
        };

        assert_eq!(typed("find.example:443/5d0c"), (None, false));
        let whole = Some(SERVER.to_owned());
        assert_eq!(
            typed(&format!(" {}\n{}\n", &SERVER[..50], &SERVER[50..])),
            (whole.clone(), true)
        );
        assert_eq!(typed("find.example"), (whole, false));
        assert_eq!(typed(" "), (None, true));
    }

    #[test]
    fn settings_that_cannot_be_read_are_those_of_a_first_start_and_the_user_hears_of_it() {
        let machine = Pretended::default();
        machine.breaks_its_files();

        let preferences = Preferences::of(&machine);

        assert_eq!(preferences.trouble, Some(Trouble::Files));
        assert_eq!(preferences.settings(), &Settings::default());
    }

    #[test]
    fn what_this_computer_can_do_is_shown_once_the_programs_have_tried_it() {
        let machine = Pretended::default();
        let mut preferences = Preferences::of(&machine);

        preferences.try_everything(&machine);
        preferences.refresh();
        assert!(matches!(preferences.check, Check::Trying(_)));

        machine.finishes_the_check();
        preferences.refresh();
        assert!(matches!(preferences.check, Check::Done(_)));
    }
}
