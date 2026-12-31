//! The machine this program runs on.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::SystemTime;

use cast_core::displays::Displays;
use cast_core::trouble::Trouble;
use cast_core::{app, paths};
use cast_identity::{
    Code, Fingerprint, Identity, KnownClient, KnownClients, KnownHost, KnownHosts, private,
};
use cast_local::desk::{Ask, AskId, DeskError, Status, Visitor};
use cast_local::login::AtLogin;
use cast_local::{ClientOrder, HostOrder, Program, asked, firewall, login};
use cast_session::ClientPipeline;
use cast_transport::backend::{pipe, quic};
use cast_updates::Known;

use super::{Checked, Machine, Newest, Running, Whom};
use crate::settings::Settings;

/// The program that shows another computer.
const CLIENT: &str = "cast-client";
/// The program that lets others into this one.
pub(crate) const HOST: &str = "cast-host";
/// File, inside the application's data directory, of the settings.
const SETTINGS: &str = "settings.json";
/// The same, of what is known of newer versions.
const VERSIONS: &str = "versions.json";

/// The ports to listen on where the usual one cannot be used. Windows keeps
/// some for itself in blocks of a hundred, on each machine others and mostly
/// above 49,152, so they are below that and far from each other.
const OTHER_PORTS: [u16; 6] = [28_800, 26_800, 23_800, 21_800, 19_800, 17_800];

/// This machine, for the user who sits at it.
pub(crate) struct ThisMachine {
    paired: PathBuf,
    identity: PathBuf,
    settings: PathBuf,
    versions: PathBuf,
    desk: Visitor,
}

impl ThisMachine {
    pub(crate) fn of_this_user() -> Result<Self, paths::NoHomeDirectory> {
        Ok(Self {
            paired: paths::paired_dir()?,
            identity: paths::identity_dir()?,
            settings: paths::data_dir()?.join(SETTINGS),
            versions: paths::data_dir()?.join(VERSIONS),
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

    fn pair(&self, whom: &Whom, code: &Code) -> Receiver<Result<String, Trouble>> {
        let (whom, code) = (whom.clone(), code.clone());
        let (identity, known) = (self.identity.clone(), self.known_hosts());
        in_the_background("cast-pair", move || {
            let identity = Identity::load_or_generate(&identity).map_err(files)?;
            let paired = match whom {
                Whom::At(address) => {
                    // Asked here, because a name may take seconds to be found.
                    let addresses: Vec<_> = address
                        .to_socket_addrs()
                        .map_err(|error| told(&error, Trouble::BadAddress))?
                        .collect();
                    cast_session::pair_with(&address, &code, &identity, &known, || {
                        quic::meet(addresses, &identity, ClientPipeline::RECEIVE_LIMITS)
                    })
                    .map(|_| address)
                }
                Whom::Named(name, server) => {
                    let speak = |found| pipe::connect(found, &identity);
                    cast_session::pair_through(&server, name, &code, &identity, &known, speak)
                        .map(|host| host.address)
                }
            };
            paired.map_err(|error| told(&error, Trouble::from(&error)))
        })
    }

    fn know_host(&self, address: &str, fingerprint: Fingerprint) -> Result<(), Trouble> {
        self.known_hosts()
            .remember(address, fingerprint, None)
            .map_err(files)
    }

    fn connect(&self, order: &ClientOrder) -> Result<Box<dyn Running>, Trouble> {
        tracing::info!(name = CLIENT, "starting a program");
        let program = Program::start_to_watch(CLIENT, &order.arguments());
        Ok(Box::new(program.map_err(not_started)?))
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

    fn let_in(&self, client: &KnownClient) -> Result<(), Trouble> {
        self.known_clients().add(client.clone()).map_err(files)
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

    fn another_port(&self, listen: SocketAddr) -> Option<SocketAddr> {
        let others = OTHER_PORTS
            .into_iter()
            .filter(|&port| port != listen.port());
        // And if none of them will do, the one that the system picks.
        let mut others = others.chain([0]);
        others.find_map(|port| {
            let tried = UdpSocket::bind((listen.ip(), port)).ok()?;
            Some(SocketAddr::new(
                listen.ip(),
                tried.local_addr().ok()?.port(),
            ))
        })
    }

    fn remedy_for_the_firewall(&self) -> Receiver<Option<String>> {
        in_the_background("cast-firewall", || {
            firewall::remedy_for(HOST).unwrap_or_else(|error| {
                tracing::debug!(%error, "it is not known what the firewall does");
                None
            })
        })
    }

    fn displays(&self) -> Receiver<Result<Displays, Trouble>> {
        in_the_background("cast-displays", || {
            asked::displays_of(HOST).map_err(not_started)
        })
    }

    fn choose_screen(&self) -> Result<Box<dyn Running>, Trouble> {
        started(HOST, &asked::CHOOSE_SCREEN.map(str::to_owned))
    }

    fn at_login(&self) -> Receiver<Result<AtLogin, Trouble>> {
        in_the_background("cast-login", || login::state().map_err(other))
    }

    fn set_at_login(&self, is_to_start: bool) -> Receiver<Result<AtLogin, Trouble>> {
        tracing::info!(is_to_start, "whether a host starts at login is changed");
        in_the_background("cast-login", move || login::set(is_to_start).map_err(other))
    }

    fn known_versions(&self) -> Option<Known> {
        // One that is not understood is as good as none: it is written anew.
        serde_json::from_slice(&std::fs::read(&self.versions).ok()?).ok()
    }

    fn keep_known_versions(&self, known: &Known) -> Result<(), Trouble> {
        let text = serde_json::to_vec(known).map_err(files)?;
        kept(&self.versions, &text).map_err(files)
    }

    fn newest_version(&self) -> Receiver<Newest> {
        in_the_background("cast-updates", || {
            let newest = cast_updates::newest().map_err(|error| {
                // As on a computer without a network: no trouble of the user.
                tracing::info!(error = app::chain(&error), "newer versions are not known");
                Trouble::Other
            })?;
            tracing::info!(
                newest = newest.map(tracing::field::display),
                "asked for updates"
            );
            Ok(newest)
        })
    }

    fn check(&self) -> Receiver<Checked> {
        let tried = |program| asked::abilities_of(program).map_err(not_started);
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
        let written = settings
            .written()
            .and_then(|text| Ok(kept(&self.settings, &text)?));
        written.map_err(|error| told(&*error, Trouble::Files))
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// Writes `text` into the file at `path`, for its user alone.
fn kept(path: &Path, text: &[u8]) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        private::make_dir(directory)?;
    }
    private::write(path, text)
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

#[allow(
    clippy::needless_pass_by_value,
    reason = "it is given to `map_err` as it is"
)]
fn other(error: io::Error) -> Trouble {
    told(&error, Trouble::Other)
}

/// Writes `error` to the log and returns `trouble`, which is all that the
/// user is told.
fn told(error: &(dyn std::error::Error + 'static), trouble: Trouble) -> Trouble {
    tracing::warn!(error = app::chain(error), %trouble, "the user is told of a trouble");
    trouble
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_port_is_one_that_can_be_listened_on() {
        let machine = ThisMachine {
            paired: PathBuf::new(),
            identity: PathBuf::new(),
            settings: PathBuf::new(),
            versions: PathBuf::new(),
            desk: Visitor::of(std::path::Path::new("")),
        };
        let held = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken = held.local_addr().unwrap();

        let other = machine.another_port(taken).unwrap();

        assert_eq!(other.ip(), taken.ip());
        assert_ne!(other.port(), taken.port());
        assert_ne!(other.port(), 0);
    }
}
