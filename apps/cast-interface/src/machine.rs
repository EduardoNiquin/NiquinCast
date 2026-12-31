//! What the interface wants of the machine it runs on. The tests have one of
//! their own.

mod this;

use std::net::{IpAddr, SocketAddr};
use std::sync::mpsc::Receiver;
use std::time::SystemTime;

use cast_core::ability::Ability;
use cast_core::displays::Displays;
use cast_core::trouble::Trouble;
use cast_identity::{Code, Fingerprint, KnownClient, KnownHost};
use cast_local::desk::{Ask, AskId, Status};
use cast_local::login::AtLogin;
use cast_local::{ClientOrder, HostOrder, Program, Watched};
use cast_rendezvous::{ServerAddress, ShortName};
use cast_updates::{Known, Version};

pub(crate) use self::this::{HOST, ThisMachine};
use crate::settings::Settings;

/// A machine with the programs of NiquinCast on it.
///
/// Nothing here blocks for longer than reading or writing a small file
/// takes. What takes longer is done in the background and says so by what it
/// returns.
pub(crate) trait Machine {
    /// The hosts it is paired with.
    fn hosts(&self) -> Result<Vec<KnownHost>, Trouble>;
    /// Calls the host at `address` by another name, or by none.
    fn rename_host(&self, address: &str, name: Option<String>) -> Result<(), Trouble>;
    /// Forgets the host at `address`.
    fn forget_host(&self, address: &str) -> Result<(), Trouble>;
    /// Pairs with the host that `whom` means, in the background. The host is
    /// known from then on, with the server through which it is found if it named
    /// one, at the address that is returned.
    fn pair(&self, whom: &Whom, code: &Code) -> Receiver<Result<String, Trouble>>;
    /// Knows the one that proves `fingerprint` as the host at `address` from
    /// now on, which it was paired with as a client.
    fn know_host(&self, address: &str, fingerprint: Fingerprint) -> Result<(), Trouble>;
    /// Starts a client, which says how its stream goes.
    fn connect(&self, order: &ClientOrder) -> Result<Box<dyn Running>, Trouble>;

    /// Starts a host.
    fn start_host(&self, order: &HostOrder) -> Result<Box<dyn Running>, Trouble>;
    /// What the host says that runs on this machine, whoever started it.
    fn host(&self) -> Result<Option<Status>, Trouble>;
    /// Asks that host for something.
    fn ask_host(&self, ask: &Ask) -> Result<AskId, Trouble>;
    /// The clients that a host on this machine lets in.
    fn clients(&self) -> Result<Vec<KnownClient>, Trouble>;
    /// Lets `client` in from now on, which it was paired with as a host, or
    /// lets it do something else than before.
    fn let_in(&self, client: &KnownClient) -> Result<(), Trouble>;
    /// Forgets one of them.
    fn forget_client(&self, client: Fingerprint) -> Result<(), Trouble>;
    /// The address by which others on its network reach it, if it has one.
    fn network_address(&self) -> Option<IpAddr>;
    /// An address like `listen` with another port, on which nobody listens
    /// and the system lets a program do so.
    fn another_port(&self, listen: SocketAddr) -> Option<SocketAddr>;
    /// Finds out, in the background, whether the firewall of the system keeps
    /// others from its host. What an administrator can do about it then is
    /// what is returned.
    fn remedy_for_the_firewall(&self) -> Receiver<Option<String>>;

    /// Finds out, in the background, which of its displays a host could show.
    fn displays(&self) -> Receiver<Result<Displays, Trouble>>;
    /// Has the desktop ask its user which screen others see from the next
    /// client on. The program that is returned ends once they have answered.
    fn choose_screen(&self) -> Result<Box<dyn Running>, Trouble>;

    /// Asks the system, in the background, whether a host starts when its user
    /// logs in.
    fn at_login(&self) -> Receiver<Result<AtLogin, Trouble>>;
    /// Has the system do that from now on, or no longer, in the background. How
    /// it is then is what is returned.
    fn set_at_login(&self, is_to_start: bool) -> Receiver<Result<AtLogin, Trouble>>;

    /// What was kept of the versions there are, if anything that can be read.
    fn known_versions(&self) -> Option<Known>;
    /// Keeps `known`.
    fn keep_known_versions(&self, known: &Known) -> Result<(), Trouble>;
    /// Asks, in the background, for the newest version, or for none if there
    /// is none.
    fn newest_version(&self) -> Receiver<Newest>;

    /// Has both programs try what they need, in the background.
    fn check(&self) -> Receiver<Checked>;

    /// The settings that were kept, or those of a first start.
    fn settings(&self) -> Result<Settings, Trouble>;
    /// Keeps `settings`.
    fn keep_settings(&self, settings: &Settings) -> Result<(), Trouble>;

    /// What its clock reads.
    fn now(&self) -> SystemTime;
}

/// A host that is to be paired with, as its user says which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Whom {
    /// The one at this address.
    At(String),
    /// The one, on whichever network, that shows this name and is found through
    /// this server.
    Named(ShortName, ServerAddress),
}

/// The newest version, or none if there is none.
pub(crate) type Newest = Result<Option<Version>, Trouble>;

/// A program that was started.
pub(crate) trait Running {
    /// Whether it has ended, and what trouble stopped it if any did.
    fn ended(&mut self) -> Option<Result<(), Trouble>>;
    /// What it said last of the stream that it shows, if it shows one.
    fn watched(&self) -> Option<Watched>;
}

impl Running for Program {
    fn ended(&mut self) -> Option<Result<(), Trouble>> {
        Program::ended(self)
    }

    fn watched(&self) -> Option<Watched> {
        Program::watched(self)
    }
}

/// What the machine can do, by the programs that tried it.
#[derive(Debug, Clone)]
pub(crate) struct Checked {
    /// To see other computers.
    pub(crate) as_client: Result<Vec<Ability>, Trouble>,
    /// To be seen.
    pub(crate) as_host: Result<Vec<Ability>, Trouble>,
}
