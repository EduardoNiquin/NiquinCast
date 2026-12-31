//! Who comes in to this computer.

mod firewall;

use std::net::SocketAddr;
use std::time::{Duration, SystemTime};

use cast_core::going::Going;
use cast_core::trouble::Trouble;
use cast_identity::{Fingerprint, KnownClient, Rights};
use cast_local::desk::{Ask, AskId, Status};

use self::firewall::Firewall;
use super::name_in;
use crate::machine::{Machine, Running};
use crate::settings::Settings;

/// How long a host may take to connect to its server before the user is told
/// that it has not.
const CONNECTING: Duration = Duration::from_secs(5);

/// The host of this computer, and those it lets in.
pub(crate) struct ThisComputer {
    /// What the host says that runs, if one does.
    status: Result<Option<Status>, Trouble>,
    clients: Result<Vec<KnownClient>, Trouble>,
    /// The host that this interface started, until it ended.
    program: Option<Box<dyn Running>>,
    /// Whether the host was asked to end.
    is_stopping: bool,
    /// Whether it is to be started again once it has.
    is_restarting: bool,
    /// What went wrong last.
    pub(crate) trouble: Option<Trouble>,
    /// The code to be asked for, while the user fills in for whom.
    pub(crate) inviting: Option<Inviting>,
    /// The code that is shown, or was until now.
    shown: Option<Shown>,
    /// What came of the last code.
    pub(crate) outcome: Option<Outcome>,
    /// The client that the user is asked about, if they mean to forget it.
    pub(crate) forgetting: Option<Fingerprint>,
    /// Where others on the network reach this computer.
    reached_at: Option<std::net::IpAddr>,
    firewall: Firewall,
    /// Since when the host has been without its server, if it is.
    without_server_since: Option<SystemTime>,
}

/// Whether others may come in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Off,
    /// It may wait for the user to answer the desktop.
    Starting,
    On(On),
    Stopping,
}

/// What is to be seen of a host that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct On {
    /// What the others are told to connect to.
    pub(crate) address: SocketAddr,
    /// Whether only programs on this very computer reach it there.
    pub(crate) is_only_here: bool,
    /// Whether the server is there through which the others find it on any
    /// network, if there is to be one and it is known by now.
    pub(crate) is_findable: Option<bool>,
    /// Whether an icon on the desktop says so, if that is known by now.
    pub(crate) has_icon: Option<bool>,
    /// What an administrator can do against the firewall, if that keeps the
    /// others from the address.
    pub(crate) remedy: Option<String>,
    /// The client that is connected, by its name, and what it may do.
    pub(crate) client: Option<(String, Rights)>,
    /// How the stream gets to it.
    pub(crate) going: Option<Going>,
    /// The code to give to the next one.
    pub(crate) code: Option<ShownCode>,
}

/// A code that is good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShownCode {
    pub(crate) code: String,
    /// What to type on another network in the place of the address, if a
    /// server finds this computer.
    pub(crate) short_name: Option<String>,
    pub(crate) may: Rights,
    /// How long it is good for yet.
    pub(crate) left: Duration,
}

/// Somebody who is to be let in.
pub(crate) struct Inviting {
    pub(crate) may: Rights,
    /// What to call them, as it is typed.
    pub(crate) name: String,
    /// What the host was asked, once it was.
    asked: Option<AskId>,
}

/// A code that is shown, and whom the host knew before.
struct Shown {
    code: String,
    knew: Vec<KnownClient>,
    /// Whether the user took it back, and the host has yet to do so.
    is_taken_back: bool,
}

/// What came of a code that is good no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Somebody came in with it, by this name.
    Paired(String),
    /// Nobody did before its time ran out, or it was typed wrong too often.
    Unused,
}

impl Inviting {
    /// Whether the host was asked for the code and has yet to show it.
    pub(crate) fn is_waiting(&self) -> bool {
        self.asked.is_some()
    }
}

impl ThisComputer {
    pub(crate) fn of(machine: &dyn Machine) -> Self {
        Self {
            status: machine.host(),
            clients: machine.clients(),
            program: None,
            is_stopping: false,
            is_restarting: false,
            trouble: None,
            inviting: None,
            shown: None,
            outcome: None,
            forgetting: None,
            reached_at: machine.network_address(),
            firewall: Firewall::default(),
            without_server_since: None,
        }
    }

    /// Whether others may come in, by the clock of `machine`.
    ///
    /// # Errors
    ///
    /// Returns the [`Trouble`] when a host runs that cannot be understood.
    pub(crate) fn state(&self, machine: &dyn Machine) -> Result<State, Trouble> {
        let status = self.status.as_ref().map_err(|&trouble| trouble)?;
        Ok(match status {
            Some(_) if self.is_stopping => State::Stopping,
            Some(status) => match status.address {
                Some(address) => State::On(self.on(status, address, machine)),
                None => State::Starting,
            },
            // It has yet to say a word.
            None if self.program.is_some() => State::Starting,
            None => State::Off,
        })
    }

    fn on(&self, status: &Status, listens: SocketAddr, machine: &dyn Machine) -> On {
        let mut address = listens;
        if let Some(own) = self.reached_at.filter(|_| listens.ip().is_unspecified()) {
            address.set_ip(own);
        }
        let client = status.client.as_ref();
        let is_taken_back = self.shown.as_ref().is_some_and(|shown| shown.is_taken_back);
        let open = status.invitation.as_ref().filter(|_| !is_taken_back);
        On {
            address,
            is_only_here: listens.ip().is_loopback(),
            is_findable: status
                .is_findable
                .filter(|&is| is || self.is_long_without_server(machine)),
            has_icon: status.has_icon,
            remedy: self.firewall.remedy.clone(),
            client: client.map(|client| (self.name_of(client.fingerprint), client.may)),
            going: status.going,
            code: open.map(|open| ShownCode {
                code: open.code.clone(),
                short_name: open.short_name.clone(),
                may: open.may,
                left: open.until.duration_since(machine.now()).unwrap_or_default(),
            }),
        }
    }

    /// Whether a host lets others in that runs by other settings than
    /// `settings`.
    pub(crate) fn runs_otherwise(&self, settings: &Settings) -> bool {
        let order = self.running().and_then(|status| status.order.as_ref());
        !self.is_stopping && order.is_some_and(|order| *order != settings.host_order())
    }

    /// Whether somebody is connected, whom a stop would cut off.
    pub(crate) fn has_somebody(&self) -> bool {
        self.running().is_some_and(|status| status.client.is_some())
    }

    fn is_long_without_server(&self, machine: &dyn Machine) -> bool {
        let since = self.without_server_since;
        let since = since.and_then(|since| machine.now().duration_since(since).ok());
        since.is_some_and(|since| since >= CONNECTING)
    }

    /// The clients that are let in, whether others may come in now or not.
    ///
    /// # Errors
    ///
    /// Returns the [`Trouble`] when it is not known which there are.
    pub(crate) fn clients(&self) -> Result<&[KnownClient], Trouble> {
        self.clients.as_deref().map_err(|&trouble| trouble)
    }

    /// What the computer that proves `fingerprint` may do at this one, if it
    /// may come in.
    pub(crate) fn rights_of(&self, fingerprint: Fingerprint) -> Option<Rights> {
        self.known(fingerprint).map(|client| client.may)
    }

    /// Whether the computer that proves `fingerprint` is connected, whom a
    /// change of what it may do would cut off.
    pub(crate) fn is_connected(&self, fingerprint: Fingerprint) -> bool {
        let client = self.running().and_then(|status| status.client.as_ref());
        client.is_some_and(|client| client.fingerprint == fingerprint)
    }

    /// Has the host that runs ask the desktop for the leave to have somebody
    /// control this computer. There is nothing to ask for if none runs: one
    /// that starts later asks by itself.
    ///
    /// # Errors
    ///
    /// Returns the [`Trouble`] when it cannot be asked.
    pub(crate) fn ask_for_leave(&self, machine: &dyn Machine) -> Result<Option<AskId>, Trouble> {
        let asked = self.running().map(|_| machine.ask_host(&Ask::AllowControl));
        asked.transpose()
    }

    /// What came of `asked`, once it is known. If the host is gone that is no
    /// trouble: there is nobody to ask then.
    pub(crate) fn leave(&self, asked: &AskId) -> Option<Result<(), Trouble>> {
        let Some(status) = self.running() else {
            return Some(Ok(()));
        };
        let answer = status.answer_to(asked)?;
        Some(answer.trouble.map_or(Ok(()), Err))
    }

    /// What the host says that runs, if one does and is understood.
    fn running(&self) -> Option<&Status> {
        self.status.as_ref().ok().and_then(Option::as_ref)
    }

    /// Lets the computer that proves `fingerprint` do what `may` says at this
    /// one from now on, or lets it in no more. If it is connected, the host
    /// cuts it off. The two know each other, so no code is needed. It is called
    /// `name` here, unless it has a name.
    ///
    /// # Errors
    ///
    /// Returns the [`Trouble`] when that is not kept.
    pub(crate) fn let_in(
        &mut self,
        machine: &dyn Machine,
        fingerprint: Fingerprint,
        name: Option<String>,
        may: Option<Rights>,
    ) -> Result<(), Trouble> {
        self.clients()?;
        if self.rights_of(fingerprint) == may {
            return Ok(());
        }
        let called = self.known(fingerprint).and_then(|known| known.name.clone());
        let Some(may) = may else {
            machine.forget_client(fingerprint)?;
            self.clients = machine.clients();
            return Ok(());
        };
        machine.let_in(&KnownClient {
            fingerprint,
            may,
            name: called.or(name),
        })?;
        self.clients = machine.clients();
        Ok(())
    }

    fn known(&self, client: Fingerprint) -> Option<&KnownClient> {
        let known = self.clients.as_deref().unwrap_or_default();
        known.iter().find(|known| known.fingerprint == client)
    }

    /// Lets others come in from now on.
    pub(crate) fn start(&mut self, machine: &dyn Machine, settings: &Settings) {
        self.outcome = None;
        match machine.start_host(&settings.host_order()) {
            Ok(program) => {
                self.program = Some(program);
                self.trouble = None;
            }
            Err(trouble) => self.trouble = Some(trouble),
        }
    }

    /// Lets nobody in any more.
    pub(crate) fn stop(&mut self, machine: &dyn Machine) {
        self.inviting = None;
        self.outcome = None;
        // What became of the code is of no interest then.
        self.shown = None;
        match machine.ask_host(&Ask::Stop) {
            Ok(_) => self.is_stopping = true,
            Err(trouble) => self.trouble = Some(trouble),
        }
    }

    /// Has the host start again, by the settings that count by then.
    pub(crate) fn restart(&mut self, machine: &dyn Machine) {
        self.stop(machine);
        self.is_restarting = self.is_stopping;
    }

    /// Lets the user say whom they want to let in.
    pub(crate) fn begin_inviting(&mut self) {
        self.trouble = None;
        self.outcome = None;
        self.inviting = Some(Inviting {
            may: Rights::Watch,
            name: String::new(),
            asked: None,
        });
    }

    /// Asks the host for a code for whom the user filled in.
    pub(crate) fn invite(&mut self, machine: &dyn Machine) {
        let Some(inviting) = &mut self.inviting else {
            return;
        };
        if inviting.is_waiting() {
            return;
        }
        let ask = Ask::Invite {
            may: inviting.may,
            name: name_in(&inviting.name),
        };
        self.trouble = None;
        match machine.ask_host(&ask) {
            Ok(id) => inviting.asked = Some(id),
            Err(trouble) => self.trouble = Some(trouble),
        }
    }

    /// Takes the code back, or what was filled in for one.
    pub(crate) fn uninvite(&mut self, machine: &dyn Machine) {
        let was_asked = self.inviting.take().is_none_or(|i| i.is_waiting());
        if let Some(shown) = &mut self.shown {
            shown.is_taken_back = true;
        }
        if was_asked && let Err(trouble) = machine.ask_host(&Ask::Uninvite) {
            self.trouble = Some(trouble);
        }
    }

    /// Forgets the client that the user was asked about. If it is connected,
    /// the host sends it away.
    pub(crate) fn forget(&mut self, machine: &dyn Machine) {
        if let Some(client) = self.forgetting.take() {
            self.trouble = machine.forget_client(client).err();
            self.clients = machine.clients();
        }
    }

    /// Looks what has become of everything. A host that is to start again does
    /// so by `settings`.
    pub(crate) fn refresh(&mut self, machine: &dyn Machine, settings: &Settings) {
        // The clients after the host: who came in by a code that is gone is
        // in the list by then.
        self.status = machine.host();
        self.clients = machine.clients();
        self.reached_at = machine.network_address();

        if let Some(ended) = self.program.as_mut().and_then(|program| program.ended()) {
            self.program = None;
            self.trouble = ended.err().or(self.trouble);
        }
        if matches!(self.status, Ok(None)) {
            self.is_stopping = false;
            self.inviting = None;
            self.shown = None;
            if std::mem::take(&mut self.is_restarting) {
                self.start(machine, settings);
            }
        }
        let status = self.status.as_ref().ok().and_then(Option::as_ref);
        let is_without = status.is_some_and(|status| status.is_findable == Some(false));
        let since = self.without_server_since.unwrap_or_else(|| machine.now());
        self.without_server_since = is_without.then_some(since);
        // Who is connected got through it.
        let is_reached_for = status.is_some_and(|status| {
            let is_open = |address: SocketAddr| !address.ip().is_loopback();
            status.address.is_some_and(is_open) && status.client.is_none()
        });
        self.firewall.refresh(machine, is_reached_for);
        self.hear_the_answer();
        self.look_after_the_code();
    }

    /// Goes from what was filled in to the code, once the host has answered.
    fn hear_the_answer(&mut self) {
        let status = self.status.as_ref().ok().and_then(Option::as_ref);
        if let Some(inviting) = &mut self.inviting
            && let Some(asked) = &inviting.asked
            && let Some(answer) = status.and_then(|status| status.answer_to(asked))
        {
            self.trouble = answer.trouble;
            if answer.trouble.is_some() {
                // Perhaps they want to let them watch.
                inviting.asked = None;
            } else {
                self.inviting = None;
            }
        }
    }

    /// Says what came of a code once it is good no more.
    fn look_after_the_code(&mut self) {
        let status = self.status.as_ref().ok().and_then(Option::as_ref);
        let open = status.and_then(|status| status.invitation.as_ref());
        let knows = self.clients.as_deref().unwrap_or_default();
        let is_shown = |shown: &Shown| open.is_some_and(|open| open.code == shown.code);
        if self.shown.as_ref().is_some_and(is_shown) {
            return;
        }
        if let Some(Shown { knew, .. }) = self.shown.take_if(|shown| !shown.is_taken_back) {
            let new = knows.iter().find(|client| !knew.contains(client));
            self.outcome = Some(new.map_or(Outcome::Unused, |new| {
                Outcome::Paired(called(new.name.as_deref(), new.fingerprint))
            }));
        }
        self.shown = open.map(|open| Shown {
            code: open.code.clone(),
            knew: knows.to_vec(),
            is_taken_back: false,
        });
        if self.shown.is_some() {
            self.outcome = None;
        }
    }

    fn name_of(&self, client: Fingerprint) -> String {
        let known = self.known(client);
        called(known.and_then(|known| known.name.as_deref()), client)
    }
}

/// What the user knows a client by: its name, or else how the fingerprint
/// begins that it shows when it starts.
pub(crate) fn called(name: Option<&str>, client: Fingerprint) -> String {
    name.map_or_else(|| client.first_digits(), str::to_owned)
}

#[cfg(test)]
mod tests;
