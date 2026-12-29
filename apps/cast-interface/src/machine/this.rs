//! The machine this program runs on.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::SystemTime;

use cast_core::trouble::Trouble;
use cast_core::{app, paths};
use cast_identity::{
    Code, Fingerprint, Identity, KnownClient, KnownClients, KnownHost, KnownHosts,
};
use cast_local::desk::{Ask, AskId, DeskError, Status, Visitor};
use cast_local::{ClientOrder, HostOrder, Program, check};
use cast_session::ClientPipeline;
use cast_transport::backend::quic;

use super::{Checked, Machine, Running};
use crate::settings::Settings;

/// The program that shows another computer.
const CLIENT: &str = "cast-client";
/// The program that lets others into this one.
const HOST: &str = "cast-host";
/// File, inside the application's data directory, of the settings.
const SETTINGS: &str = "settings.json";

/// This machine, for the user who sits at it.
pub(crate) struct ThisMachine {
    paired: PathBuf,
    identity: PathBuf,
    settings: PathBuf,
    desk: Visitor,
}

impl ThisMachine {
    pub(crate) fn of_this_user() -> Result<Self, paths::NoHomeDirectory> {
        Ok(Self {
            paired: paths::paired_dir()?,
            identity: paths::identity_dir()?,
            settings: paths::data_dir()?.join(SETTINGS),
            desk: Visitor::of(&paths::desk_dir()?),
        })
    }

    fn known_hosts(&self) -> KnownHosts {
        KnownHosts::in_directory(&self.paired)
    }

    fn known_clients(&self) -> KnownClients {
        KnownClients::in_directory(&self.paired)
    }
}

impl Machine for ThisMachine {
    fn hosts(&self) -> Result<Vec<KnownHost>, Trouble> {
        self.known_hosts().all().map_err(files)
    }

    fn rename_host(&self, address: &str, name: Option<String>) -> Result<(), Trouble> {
        self.known_hosts().rename(address, name).map_err(files)
    }

    fn forget_host(&self, address: &str) -> Result<(), Trouble> {
        self.known_hosts().forget(address).map(drop).map_err(files)
    }

    fn pair(&self, address: &str, code: &Code) -> Receiver<Result<(), Trouble>> {
        let (address, code) = (address.to_owned(), code.clone());
        let (identity, known) = (self.identity.clone(), self.known_hosts());
        in_the_background("cast-pair", move || {
            let identity = Identity::load_or_generate(&identity).map_err(files)?;
            // Asked here, because a name may take seconds to be found.
            let addresses: Vec<_> = address
                .to_socket_addrs()
                .map_err(|error| told(&error, Trouble::BadAddress))?
                .collect();
            cast_session::pair_with(&address, &code, &identity, &known, || {
                quic::meet(addresses, &identity, ClientPipeline::RECEIVE_LIMITS)
            })
            .map(drop)
            .map_err(|error| told(&error, Trouble::from(&error)))
        })
    }

    fn connect(&self, order: &ClientOrder) -> Result<Box<dyn Running>, Trouble> {
        started(CLIENT, &order.arguments())
    }

    fn start_host(&self, order: &HostOrder) -> Result<Box<dyn Running>, Trouble> {
        started(HOST, &order.arguments())
    }

    fn host(&self) -> Result<Option<Status>, Trouble> {
        self.desk.look().map_err(|error| {
            // Looked at twice a second: it would fill the log.
            tracing::debug!(error = app::chain(&error), "the host cannot be understood");
            match error {
                DeskError::Io { .. } => Trouble::Files,
                DeskError::NotUnderstood { .. } => Trouble::Other,
            }
        })
    }

    fn ask_host(&self, ask: &Ask) -> Result<AskId, Trouble> {
        self.desk.ask(ask).map_err(files)
    }

    fn clients(&self) -> Result<Vec<KnownClient>, Trouble> {
        self.known_clients().all().map_err(files)
    }

    fn forget_client(&self, client: Fingerprint) -> Result<(), Trouble> {
        self.known_clients()
            .forget(&client.to_string())
            .map(drop)
            .map_err(files)
    }

    fn network_address(&self) -> Option<IpAddr> {
        // Nothing is sent: the system only says which of its addresses it
        // would send from. The other one is of those for documentation.
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
        let own = socket.local_addr().ok()?.ip();
        (!own.is_unspecified()).then_some(own)
    }

    fn check(&self) -> Receiver<Checked> {
        let tried = |program| check::abilities_of(program).map_err(not_started);
        in_the_background("cast-check", move || Checked {
            as_client: tried(CLIENT),
            as_host: tried(HOST),
        })
    }

    fn settings(&self) -> Result<Settings, Trouble> {
        match std::fs::read(&self.settings) {
            Ok(text) => Settings::read(&text).map_err(|error| told(&error, Trouble::Files)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Settings::default()),
            Err(error) => Err(told(&error, Trouble::Files)),
        }
    }

    fn keep_settings(&self, settings: &Settings) -> Result<(), Trouble> {
        let kept = settings.written().and_then(|text| {
            if let Some(directory) = self.settings.parent() {
                cast_identity::private::make_dir(directory)?;
            }
            Ok(cast_identity::private::write(&self.settings, &text)?)
        });
        kept.map_err(|error| told(&*error, Trouble::Files))
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// Starts the program called `name`.
fn started(name: &str, arguments: &[String]) -> Result<Box<dyn Running>, Trouble> {
    tracing::info!(name, "starting a program");
    let program = Program::start(name, arguments).map_err(not_started)?;
    Ok(Box::new(program))
}

/// Does `work` on a thread of its own. If there is none to be had, nothing
/// comes of it, which whoever waits is told by the channel.
fn in_the_background<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (sender, receiver) = mpsc::channel();
    let working = thread::Builder::new().name(name.to_owned()).spawn(move || {
        // Nobody may wait for it any more.
        let _ = sender.send(work());
    });
    if let Err(error) = working {
        tracing::warn!(%error, "something could not be done in the background");
    }
    receiver
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "it is given to `map_err` as it is"
)]
fn not_started(error: io::Error) -> Trouble {
    let trouble = match error.kind() {
        ErrorKind::NotFound => Trouble::NotInstalled,
        _ => Trouble::Crashed,
    };
    told(&error, trouble)
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "it is given to `map_err` as it is"
)]
fn files(error: impl std::error::Error + 'static) -> Trouble {
    told(&error, Trouble::Files)
}

/// Writes `error` to the log and returns `trouble`, which is all that the
/// user is told.
fn told(error: &(dyn std::error::Error + 'static), trouble: Trouble) -> Trouble {
    tracing::warn!(error = app::chain(error), %trouble, "the user is told of a trouble");
    trouble
}
