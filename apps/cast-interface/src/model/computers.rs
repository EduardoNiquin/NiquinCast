//! The computers that this one can show.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, TryRecvError};

use cast_core::trouble::Trouble;
use cast_identity::{Code, KnownHost};
use cast_local::Watched;

use super::{address, name_in};
use crate::machine::{Machine, Running};
use crate::settings::Settings;

/// The computers that this one was paired with, and what goes on with each.
pub(crate) struct Computers {
    known: Result<Vec<KnownHost>, Trouble>,
    /// The clients that run, by the address of what they show.
    streams: BTreeMap<String, Box<dyn Running>>,
    /// Why the last client of an address ended, or what else went wrong.
    troubles: BTreeMap<String, Trouble>,
    pub(crate) form: Form,
}

/// What the user is filling in. One thing at a time.
pub(crate) enum Form {
    None,
    Adding(Adding),
    Editing(Editing),
}

/// A computer that is to be added.
#[derive(Default)]
pub(crate) struct Adding {
    /// Its address, as it is typed.
    pub(crate) address: String,
    /// The code that it shows, as it is typed.
    pub(crate) code: String,
    /// What to call it, as it is typed.
    pub(crate) name: String,
    /// What keeps it from being added.
    pub(crate) wrong: Option<Wrong>,
    pairing: Option<Pairing>,
}

/// A pairing that is under way.
struct Pairing {
    /// The address in full.
    address: String,
    outcome: Receiver<Result<(), Trouble>>,
}

/// What is wrong with a computer that is to be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wrong {
    /// What was typed is no address.
    Address,
    /// What was typed is no code.
    Code,
    /// It could not be paired with.
    Trouble(Trouble),
}

/// A computer that is to be called something else, or forgotten.
pub(crate) struct Editing {
    pub(crate) address: String,
    /// Its name, as it is typed.
    pub(crate) name: String,
    /// Whether the user is asked if they mean to forget it.
    pub(crate) is_forgetting: bool,
}

/// One computer, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) address: String,
    pub(crate) name: Option<String>,
    /// Whether it is being shown, or is about to be.
    pub(crate) is_running: bool,
    /// How that goes, once its client has said so.
    pub(crate) watched: Option<Watched>,
    /// Why it is not shown any more.
    pub(crate) trouble: Option<Trouble>,
}

impl Entry {
    /// What the user knows it by.
    pub(crate) fn title(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.address)
    }
}

impl Adding {
    /// Whether the two are pairing just now.
    pub(crate) fn is_pairing(&self) -> bool {
        self.pairing.is_some()
    }
}

impl Computers {
    pub(crate) fn of(machine: &dyn Machine) -> Self {
        Self {
            known: machine.hosts(),
            streams: BTreeMap::new(),
            troubles: BTreeMap::new(),
            form: Form::None,
        }
    }

    /// The computers to list.
    ///
    /// # Errors
    ///
    /// Returns the [`Trouble`] when it is not known which there are.
    pub(crate) fn entries(&self) -> Result<Vec<Entry>, Trouble> {
        let known = self.known.as_ref().map_err(|&trouble| trouble)?;
        let entry = |host: &KnownHost| Entry {
            address: host.address.clone(),
            name: host.name.clone(),
            is_running: self.streams.contains_key(&host.address),
            watched: self
                .streams
                .get(&host.address)
                .and_then(|stream| stream.watched()),
            trouble: self.troubles.get(&host.address).copied(),
        };
        Ok(known.iter().map(entry).collect())
    }

    /// Shows the computer at `address`, unless it is shown already.
    pub(crate) fn connect(
        &mut self,
        machine: &dyn Machine,
        settings: &Settings,
        address: &str,
        full_screen: bool,
    ) {
        if self.streams.contains_key(address) {
            return;
        }
        self.troubles.remove(address);
        match machine.connect(&settings.client_order(address, full_screen)) {
            Ok(stream) => {
                self.streams.insert(address.to_owned(), stream);
            }
            Err(trouble) => {
                self.troubles.insert(address.to_owned(), trouble);
            }
        }
    }

    /// Lets the user fill in a computer to add.
    pub(crate) fn begin_adding(&mut self) {
        self.form = Form::Adding(Adding::default());
    }

    /// Lets the user call the computer of `entry` something else.
    pub(crate) fn begin_editing(&mut self, entry: &Entry) {
        self.form = Form::Editing(Editing {
            address: entry.address.clone(),
            name: entry.name.clone().unwrap_or_default(),
            is_forgetting: false,
        });
    }

    /// Goes back to the list and changes nothing. A pairing that is under way
    /// may still come to a good end, and then the computer is in the list.
    pub(crate) fn cancel(&mut self) {
        self.form = Form::None;
    }

    /// Pairs with the computer that was filled in, or says what is wrong with
    /// it.
    pub(crate) fn add(&mut self, machine: &dyn Machine) {
        let Form::Adding(adding) = &mut self.form else {
            return;
        };
        if adding.is_pairing() {
            return;
        }
        let Some(address) = address::of_a_host(&adding.address) else {
            adding.wrong = Some(Wrong::Address);
            return;
        };
        let Ok(code) = adding.code.parse::<Code>() else {
            adding.wrong = Some(Wrong::Code);
            return;
        };
        adding.wrong = None;
        adding.pairing = Some(Pairing {
            outcome: machine.pair(&address, &code),
            address,
        });
    }

    /// Keeps the name that was typed.
    pub(crate) fn rename(&mut self, machine: &dyn Machine) {
        if let Form::Editing(Editing { address, name, .. }) = &self.form {
            let outcome = machine.rename_host(address, name_in(name));
            let address = address.clone();
            self.settled(machine, address, outcome);
        }
    }

    /// Forgets the computer that is edited.
    pub(crate) fn forget(&mut self, machine: &dyn Machine) {
        if let Form::Editing(Editing { address, .. }) = &self.form {
            let outcome = machine.forget_host(address);
            let address = address.clone();
            self.settled(machine, address, outcome);
        }
    }

    /// Goes back to the list, which says so if something went wrong with the
    /// computer at `address`.
    fn settled(&mut self, machine: &dyn Machine, address: String, outcome: Result<(), Trouble>) {
        match outcome {
            Ok(()) => self.troubles.remove(&address),
            Err(trouble) => self.troubles.insert(address, trouble),
        };
        self.form = Form::None;
        self.known = machine.hosts();
    }

    /// Looks what has become of everything.
    pub(crate) fn refresh(&mut self, machine: &dyn Machine) {
        let troubles = &mut self.troubles;
        self.streams.retain(|address, stream| {
            let ended = stream.ended();
            if let Some(Err(trouble)) = ended {
                troubles.insert(address.clone(), trouble);
            }
            ended.is_none()
        });
        self.look_after_the_pairing(machine);
        self.known = machine.hosts();
    }

    fn look_after_the_pairing(&mut self, machine: &dyn Machine) {
        let Form::Adding(adding) = &mut self.form else {
            return;
        };
        let Some(Pairing { address, outcome }) = &adding.pairing else {
            return;
        };
        let outcome = match outcome.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Trouble::Other),
        };
        match outcome {
            Ok(()) => {
                let address = address.clone();
                // One that has a name keeps it if the user typed no other.
                let named = match name_in(&adding.name) {
                    Some(name) => machine.rename_host(&address, Some(name)),
                    None => Ok(()),
                };
                self.settled(machine, address, named);
            }
            Err(trouble) => {
                adding.wrong = Some(Wrong::Trouble(trouble));
                adding.pairing = None;
                // Each code is good for some tries, and what was wrong with
                // this one is for the other computer to say.
                adding.code.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests;
