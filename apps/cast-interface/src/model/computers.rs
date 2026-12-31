//! The computers that this one can show.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, TryRecvError};

use cast_core::trouble::Trouble;
use cast_identity::{Code, Fingerprint, KnownClient, KnownHost, Rights};
use cast_local::Watched;
use cast_local::desk::AskId;
use cast_rendezvous::{ServerAddress, ShortName};

use super::this_computer::ThisComputer;
use super::{address, name_in};
use crate::machine::{Machine, Running, Whom};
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
    /// Its address, or the name that it shows for other networks, as it is
    /// typed.
    pub(crate) address: String,
    /// What it proves, if the two know each other because it was let in to
    /// this one. No code is needed then.
    pub(crate) known: Option<Fingerprint>,
    /// The code that it shows, as it is typed.
    pub(crate) code: String,
    /// What to call it, as it is typed.
    pub(crate) name: String,
    /// What keeps it from being added.
    pub(crate) wrong: Option<Wrong>,
    /// What comes of the pairing that is under way, if one is: the address at
    /// which the computer is known then.
    pairing: Option<Receiver<Result<String, Trouble>>>,
}

/// What is wrong with a computer that is to be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wrong {
    /// What was typed is no address.
    Address,
    /// What was typed is no code.
    Code,
    /// What was typed is the name that a computer shows for other networks, and
    /// this one has no server that could find it.
    NoServer,
    /// Another computer is known there, by this name. The user would take
    /// whatever answers there for that one.
    TakenBy(String),
    /// It could not be paired with.
    Trouble(Trouble),
}

/// A computer that is to be called something else, let in to this one, or
/// forgotten.
pub(crate) struct Editing {
    pub(crate) address: String,
    pub(crate) fingerprint: Fingerprint,
    /// What it may do at this computer, if it may come in.
    pub(crate) may: Option<Rights>,
    /// The same when the user began.
    might: Option<Rights>,
    /// Its name, as it is typed.
    pub(crate) name: String,
    /// The same when the user began.
    was_called: Option<String>,
    /// What the host was asked before it lets this one control the computer,
    /// until the desktop has answered.
    asked: Option<AskId>,
    /// Why the desktop does not let it.
    pub(crate) wrong: Option<Trouble>,
    /// Whether the user is asked if they mean to forget it.
    pub(crate) is_forgetting: bool,
}

/// One computer, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) address: String,
    /// Whether it may answer there, or its server alone finds it.
    pub(crate) has_address: bool,
    pub(crate) fingerprint: Fingerprint,
    pub(crate) name: Option<String>,
    /// The server through which it is found from other networks, as it said
    /// itself.
    pub(crate) server: Option<String>,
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

    /// The name and port of its server, without what that proves.
    pub(crate) fn server_at(&self) -> Option<&str> {
        self.server.as_deref()?.split('/').next()
    }
}

impl Editing {
    /// Whether the user has chosen that it may do something else here.
    pub(crate) fn has_other_rights(&self) -> bool {
        self.may != self.might
    }

    /// Whether the desktop has yet to answer.
    pub(crate) fn is_waiting(&self) -> bool {
        self.asked.is_some()
    }
}

impl Adding {
    /// Which computer the user means, which `server` finds if it is on another
    /// network.
    fn whom(&self, server: Option<&ServerAddress>) -> Result<Whom, Wrong> {
        if let Ok(name) = self.address.parse::<ShortName>() {
            // Without a code there is nothing that it is for, and it would be
            // kept as the name of a machine that no network has.
            if self.known.is_some() {
                return Err(Wrong::Address);
            }
            let server = server.ok_or(Wrong::NoServer)?;
            return Ok(Whom::Named(name, server.clone()));
        }
        let address = address::of_a_host(&self.address);
        address.map(Whom::At).ok_or(Wrong::Address)
    }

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
            has_address: host.has_address(),
            fingerprint: host.fingerprint,
            name: host.name.clone(),
            server: host.server.clone(),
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
        let known = self.known.as_deref().unwrap_or_default();
        let Some(host) = known.iter().find(|host| host.address == address) else {
            return;
        };
        if self.streams.contains_key(address) {
            return;
        }
        self.troubles.remove(address);
        match machine.connect(&settings.client_order(host, full_screen)) {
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

    /// Lets the user fill in where `client` is, which was let in to this
    /// computer, so that this one can show it too.
    pub(crate) fn begin_adding_known(&mut self, client: &KnownClient) {
        self.form = Form::Adding(Adding {
            known: Some(client.fingerprint),
            name: client.name.clone().unwrap_or_default(),
            ..Adding::default()
        });
    }

    /// Whether the computer that proves `fingerprint` is one of these.
    pub(crate) fn has(&self, fingerprint: Fingerprint) -> bool {
        let known = self.known.as_deref().unwrap_or_default();
        known.iter().any(|host| host.fingerprint == fingerprint)
    }

    /// Lets the user change what the computer of `entry` is called, and what
    /// it may do at this one, which is `may` until now.
    pub(crate) fn begin_editing(&mut self, entry: &Entry, may: Option<Rights>) {
        self.form = Form::Editing(Editing {
            address: entry.address.clone(),
            fingerprint: entry.fingerprint,
            may,
            might: may,
            name: entry.name.clone().unwrap_or_default(),
            was_called: entry.name.clone(),
            asked: None,
            wrong: None,
            is_forgetting: false,
        });
    }

    /// Goes back to the list and changes nothing. A pairing that is under way
    /// may still come to a good end, and then the computer is in the list.
    pub(crate) fn cancel(&mut self) {
        self.form = Form::None;
    }

    /// Pairs with the computer that was filled in, or says what is wrong with
    /// it. One on another network is found through `server`.
    pub(crate) fn add(&mut self, machine: &dyn Machine, server: Option<&ServerAddress>) {
        let Form::Adding(adding) = &mut self.form else {
            return;
        };
        if adding.is_pairing() {
            return;
        }
        let whom = match adding.whom(server) {
            Ok(whom) => whom,
            Err(wrong) => {
                adding.wrong = Some(wrong);
                return;
            }
        };
        if let (Some(fingerprint), Whom::At(address)) = (adding.known, &whom) {
            let known = self.known.as_deref().unwrap_or_default();
            let there = known.iter().find(|host| host.is_at(address));
            if let Some(other) = there.filter(|host| host.fingerprint != fingerprint) {
                let title = other.name.as_ref().unwrap_or(&other.address);
                adding.wrong = Some(Wrong::TakenBy(title.clone()));
                return;
            }
            let kept = machine.know_host(address, fingerprint);
            let named = kept.and_then(|()| named(machine, address, adding));
            return self.settled(machine, address.clone(), named);
        }
        let Ok(code) = adding.code.parse::<Code>() else {
            adding.wrong = Some(Wrong::Code);
            return;
        };
        adding.wrong = None;
        adding.pairing = Some(machine.pair(&whom, &code));
    }

    /// Keeps what was changed of a computer, and nothing else: what the user
    /// left as it was may be another by now. `this` is told what it may do at
    /// this one. Before it may control it the desktop is asked, if a host runs,
    /// and until that says yes it may do what it could before.
    pub(crate) fn keep(&mut self, machine: &dyn Machine, this: &mut ThisComputer) {
        let Form::Editing(editing) = &mut self.form else {
            return;
        };
        if editing.is_waiting() {
            return;
        }
        editing.wrong = None;
        let address = editing.address.clone();
        let name = name_in(&editing.name);
        if name != editing.was_called {
            if let Err(trouble) = machine.rename_host(&address, name.clone()) {
                return self.settled(machine, address, Err(trouble));
            }
            editing.was_called = name;
        }
        if editing.has_other_rights() && editing.may == Some(Rights::Control) {
            match this.ask_for_leave(machine) {
                Ok(None) => {}
                Ok(asked) => {
                    editing.asked = asked;
                    return;
                }
                Err(trouble) => return self.settled(machine, address, Err(trouble)),
            }
        }
        self.let_in(machine, this);
    }

    /// Lets the computer that is edited do what was chosen, if that is
    /// something else than before, and is done with it.
    fn let_in(&mut self, machine: &dyn Machine, this: &mut ThisComputer) {
        if let Form::Editing(editing) = &self.form {
            let outcome = if editing.has_other_rights() {
                let name = editing.was_called.clone();
                this.let_in(machine, editing.fingerprint, name, editing.may)
            } else {
                Ok(())
            };
            let address = editing.address.clone();
            self.settled(machine, address, outcome);
        }
    }

    /// Goes on with the computer that waits for the desktop to say that it may
    /// control this one, once `this` has heard.
    pub(crate) fn hear_of_the_leave(&mut self, machine: &dyn Machine, this: &mut ThisComputer) {
        let Form::Editing(editing) = &mut self.form else {
            return;
        };
        let Some(leave) = editing.asked.as_ref().and_then(|asked| this.leave(asked)) else {
            return;
        };
        editing.asked = None;
        match leave {
            Ok(()) => self.let_in(machine, this),
            Err(trouble) => editing.wrong = Some(trouble),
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
        let Some(outcome) = &adding.pairing else {
            return;
        };
        let outcome = match outcome.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Trouble::Other),
        };
        match outcome {
            Ok(address) => {
                let named = named(machine, &address, adding);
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

/// Gives the computer at `address`, which was just added, the name that was
/// typed for it. One that has a name keeps it if there is no other.
fn named(machine: &dyn Machine, address: &str, adding: &Adding) -> Result<(), Trouble> {
    match name_in(&adding.name) {
        Some(name) => machine.rename_host(address, Some(name)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
