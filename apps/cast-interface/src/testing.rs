//! A machine for the tests: it has no programs, no network and no files, and
//! does what a test says.

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "a picture is some thousand pixels wide, and what lies on a line lies exactly on it"
)]
pub(crate) mod canvas;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime};

use cast_core::ability::{Ability, Way};
use cast_core::displays::{Display, Displays};
use cast_core::trouble::Trouble;
use cast_identity::{Code, Fingerprint, KnownClient, KnownHost, Rights};
use cast_local::desk::{Answer, Ask, AskId, Invitation, Served, Status};
use cast_local::login::AtLogin;
use cast_local::{ClientOrder, HostOrder, Watched};
use cast_updates::{Known, Version};

use crate::machine::{Checked, Machine, Newest, Running, Whom};
use crate::settings::Settings;

/// The code that its host shows.
pub(crate) const CODE: &str = "4821-7730";

/// What a host is asked for by on other networks.
pub(crate) const SHORT_NAME: &str = "012-345-678";

/// The port that is free on it, whichever is not.
pub(crate) const OTHER_PORT: u16 = 28_800;

/// A server that finds computers, as it prints itself.
pub(crate) const SERVER: &str =
    "find.example:443/5d0c1f7a9be24c638f1072ab4cd935e60f8b7a214ce35d9618a2f07be46c93d1";

/// By which it knows the program that has its desktop ask for a screen.
const CHOOSING: &str = "a screen";

/// See the module.
pub(crate) struct Pretended {
    pub(crate) hosts: RefCell<Vec<KnownHost>>,
    pub(crate) clients: RefCell<Vec<KnownClient>>,
    pub(crate) host: RefCell<Option<Status>>,
    /// What the server calls its host while that shows a code, if there is one.
    pub(crate) short_name: Cell<Option<&'static str>>,
    pub(crate) now: Cell<SystemTime>,
    /// What was asked of its host.
    pub(crate) asked: RefCell<Vec<Ask>>,
    /// How its host was started.
    pub(crate) host_orders: RefCell<Vec<HostOrder>>,
    /// The clients that were started.
    pub(crate) client_orders: RefCell<Vec<ClientOrder>>,
    /// How each program ended that it started, by what it shows. The host has
    /// no name.
    ends: Rc<RefCell<BTreeMap<String, Result<(), Trouble>>>>,
    /// What each client says of its stream.
    pub(crate) watched: Rc<Cell<Option<Watched>>>,
    /// Why no program can be started, if none can.
    pub(crate) starts_nothing: Cell<Option<Trouble>>,
    settings: RefCell<Settings>,
    has_broken_files: Cell<bool>,
    pairing: RefCell<Option<Pairing>>,
    checking: RefCell<Option<Sender<Checked>>>,
    /// What helps against its firewall, if that keeps others out.
    pub(crate) remedy: RefCell<Option<String>>,
    /// The displays that a host on it could show.
    displays: RefCell<Displays>,
    /// Whether its system starts a host at login.
    pub(crate) at_login: Cell<AtLogin>,
    keeps_login: Cell<bool>,
    versions: Cell<Option<Known>>,
    /// Who waits to hear of the newest version, one for each time it was asked
    /// for.
    asked_for_versions: RefCell<Vec<Sender<Newest>>>,
}

impl Default for Pretended {
    fn default() -> Self {
        Self {
            hosts: RefCell::default(),
            clients: RefCell::default(),
            host: RefCell::default(),
            short_name: Cell::default(),
            now: Cell::new(SystemTime::UNIX_EPOCH + Duration::from_hours(500_000)),
            asked: RefCell::default(),
            host_orders: RefCell::default(),
            client_orders: RefCell::default(),
            ends: Rc::default(),
            watched: Rc::default(),
            starts_nothing: Cell::default(),
            settings: RefCell::new(Settings::default()),
            has_broken_files: Cell::default(),
            pairing: RefCell::default(),
            checking: RefCell::default(),
            remedy: RefCell::default(),
            displays: RefCell::new(Displays::OneOf(vec![a_display("a", 0, 0)])),
            at_login: Cell::new(AtLogin {
                is_on: false,
                obstacle: None,
            }),
            keeps_login: Cell::default(),
            versions: Cell::default(),
            asked_for_versions: RefCell::default(),
        }
    }
}

pub(crate) fn fingerprint(number: u8) -> Fingerprint {
    Fingerprint::from([number; 32])
}

/// A host that is known at `address`.
pub(crate) fn a_host(address: &str, name: Option<&str>) -> KnownHost {
    KnownHost {
        address: address.to_owned(),
        fingerprint: fingerprint(1),
        name: name.map(str::to_owned),
        server: None,
    }
}

/// A display that is known by `id`, with its corner at `x`, `y`.
pub(crate) fn a_display(id: &str, x: i32, y: i32) -> Display {
    Display {
        id: id.to_owned(),
        is_main: (x, y) == (0, 0),
        x,
        y,
        width: 1_920,
        height: 1_080,
    }
}

/// A version that is newer than the one that runs, whichever that is.
pub(crate) fn a_newer_version() -> Version {
    serde_json::from_str(r#""99.2.0""#).unwrap()
}

/// The client numbered `number`.
pub(crate) fn a_client(number: u8, name: Option<&str>, may: Rights) -> KnownClient {
    KnownClient {
        fingerprint: fingerprint(number),
        may,
        name: name.map(str::to_owned),
    }
}

impl Pretended {
    /// Has a host run on it that listens on the network.
    pub(crate) fn runs_a_host(&self) {
        *self.host.borrow_mut() = Some(Status {
            address: Some("0.0.0.0:47800".parse().unwrap()),
            ..Status::default()
        });
    }

    /// Changes what its host says.
    pub(crate) fn host_says(&self, change: impl FnOnce(&mut Status)) {
        change(self.host.borrow_mut().as_mut().unwrap());
    }

    /// Has its host answer the last thing it was asked, with a code if that
    /// is what it was.
    pub(crate) fn host_answers(&self, trouble: Option<Trouble>) {
        let asked = self.asked.borrow();
        let to = ask_id(asked.len());
        let until = self.now.get() + Duration::from_mins(5);
        self.host_says(|status| {
            status.answer = Some(Answer { to, trouble });
            match asked.last() {
                Some(Ask::Invite { may, .. }) if trouble.is_none() => {
                    status.invitation = Some(Invitation {
                        code: CODE.to_owned(),
                        short_name: self.short_name.get().map(str::to_owned),
                        may: *may,
                        until,
                    });
                }
                Some(Ask::Uninvite) => status.invitation = None,
                _ => {}
            }
        });
    }

    /// Has its host stream to `client`.
    pub(crate) fn host_streams_to(&self, client: &KnownClient) {
        self.host_says(|status| {
            status.client = Some(Served {
                fingerprint: client.fingerprint,
                may: client.may,
            });
        });
    }

    /// Ends the program that shows `address`.
    pub(crate) fn client_ends(&self, address: &str, how: Result<(), Trouble>) {
        self.ends.borrow_mut().insert(address.to_owned(), how);
    }

    /// Ends the host that it started.
    pub(crate) fn host_ends(&self, how: Result<(), Trouble>) {
        *self.host.borrow_mut() = None;
        self.client_ends("", how);
    }

    /// Has the pairing that is under way come to `outcome`: a host that names
    /// no server.
    pub(crate) fn pairing_ends(&self, outcome: Result<(), Trouble>) {
        self.pairing_ends_with(outcome.map(|()| None));
    }

    /// Has the pairing that is under way succeed, with a host that is found
    /// through `server`.
    pub(crate) fn pairing_names(&self, server: &str) {
        self.pairing_ends_with(Ok(Some(server.to_owned())));
    }

    fn pairing_ends_with(&self, outcome: Result<Option<String>, Trouble>) {
        let Pairing {
            whom,
            outcome: sender,
        } = self.pairing.borrow_mut().take().unwrap();
        let outcome = outcome.map(|server| {
            let (address, server) = match whom {
                Whom::At(address) => (address, server),
                Whom::Named(_, through) => {
                    (fingerprint(1).first_digits(), Some(through.to_string()))
                }
            };
            self.remembers(&address, fingerprint(1), server);
            address
        });
        sender.send(outcome).unwrap();
    }

    /// Knows who proves `fingerprint` as the host at `address`, in place of any
    /// other there, whose name it keeps: as [`KnownHosts::remember`] does.
    ///
    /// [`KnownHosts::remember`]: cast_identity::KnownHosts::remember
    fn remembers(&self, address: &str, fingerprint: Fingerprint, server: Option<String>) {
        let mut hosts = self.hosts.borrow_mut();
        let before = hosts.extract_if(.., |host| host.is_at(address));
        let name = before.filter_map(|host| host.name).last();
        hosts.push(KnownHost {
            address: address.to_owned(),
            fingerprint,
            name,
            server,
        });
    }

    pub(crate) fn finishes_the_check(&self) {
        let way = |backend: &'static str, outcome: Result<&str, &str>| Way {
            backend: backend.into(),
            outcome: outcome.map(str::to_owned).map_err(str::to_owned),
        };
        let ability = |what: &str, ways: Vec<Way>| Ability {
            what: what.to_owned(),
            ways,
        };
        let checked = Checked {
            as_client: Ok(vec![
                ability(
                    "show the stream in a window",
                    vec![way("sdl3", Ok("OpenGL"))],
                ),
                ability(
                    "decode HEVC",
                    vec![
                        way("nvdec", Err("no NVIDIA driver is installed")),
                        way("ffmpeg", Ok("on the processor")),
                    ],
                ),
                ability("play sound", vec![way("sdl3", Ok("the default output"))]),
            ]),
            as_host: Ok(vec![
                ability("capture the screen", vec![way("pipewire", Ok("offered"))]),
                ability(
                    "encode H.264",
                    vec![way("nvenc", Err("no NVIDIA driver is installed"))],
                ),
            ]),
        };
        let checking = self.checking.borrow_mut().take().unwrap();
        checking.send(checked).unwrap();
    }

    pub(crate) fn has_displays(&self, displays: Vec<Display>) {
        *self.displays.borrow_mut() = Displays::OneOf(displays);
    }

    /// Has its desktop ask which screen is shared, as on Linux.
    pub(crate) fn asks_for_its_screen(&self) {
        *self.displays.borrow_mut() = Displays::AskedByTheDesktop;
    }

    /// Has the user whom its desktop asks for a screen come to `outcome`.
    pub(crate) fn user_answers_the_desktop(&self, outcome: Result<(), Trouble>) {
        self.client_ends(CHOOSING, outcome);
    }

    /// Has `time` pass on it.
    pub(crate) fn passes(&self, time: Duration) {
        self.now.set(self.now.get() + time);
    }

    /// Has its system change nothing of what starts at login.
    pub(crate) fn keeps_login_as_it_is(&self) {
        self.keeps_login.set(true);
    }

    pub(crate) fn times_asked_for_versions(&self) -> usize {
        self.asked_for_versions.borrow().len()
    }

    /// Has whoever was asked last for the newest version answer.
    pub(crate) fn is_told_of_versions(&self, newest: Newest) {
        let asked = self.asked_for_versions.borrow();
        asked.last().unwrap().send(newest).unwrap();
    }

    /// Has it neither read nor write a file from now on.
    pub(crate) fn breaks_its_files(&self) {
        self.has_broken_files.set(true);
    }

    fn files(&self) -> Result<(), Trouble> {
        if self.has_broken_files.get() {
            return Err(Trouble::Files);
        }
        Ok(())
    }

    fn started(&self, name: &str) -> Result<Box<dyn Running>, Trouble> {
        if let Some(trouble) = self.starts_nothing.get() {
            return Err(trouble);
        }
        self.ends.borrow_mut().remove(name);
        Ok(Box::new(Started {
            name: name.to_owned(),
            watched: Rc::clone(&self.watched),
            ends: Rc::clone(&self.ends),
        }))
    }
}

/// The id of the `number`th thing that was asked.
fn ask_id(number: usize) -> AskId {
    serde_json::from_value(serde_json::json!(number.to_string())).unwrap()
}

/// A pairing that a test has yet to end.
struct Pairing {
    whom: Whom,
    outcome: Sender<Result<String, Trouble>>,
}

struct Started {
    name: String,
    watched: Rc<Cell<Option<Watched>>>,
    ends: Rc<RefCell<BTreeMap<String, Result<(), Trouble>>>>,
}

impl Running for Started {
    fn ended(&mut self) -> Option<Result<(), Trouble>> {
        self.ends.borrow().get(&self.name).copied()
    }

    fn watched(&self) -> Option<Watched> {
        self.watched.get()
    }
}

impl Machine for Pretended {
    fn hosts(&self) -> Result<Vec<KnownHost>, Trouble> {
        self.files()?;
        Ok(self.hosts.borrow().clone())
    }

    fn rename_host(&self, address: &str, name: Option<String>) -> Result<(), Trouble> {
        self.files()?;
        for host in self.hosts.borrow_mut().iter_mut() {
            if host.is_at(address) {
                host.name.clone_from(&name);
            }
        }
        Ok(())
    }

    fn forget_host(&self, address: &str) -> Result<(), Trouble> {
        self.files()?;
        self.hosts.borrow_mut().retain(|host| !host.is_at(address));
        Ok(())
    }

    fn pair(&self, whom: &Whom, _code: &Code) -> Receiver<Result<String, Trouble>> {
        let (sender, receiver) = mpsc::channel();
        *self.pairing.borrow_mut() = Some(Pairing {
            whom: whom.clone(),
            outcome: sender,
        });
        receiver
    }

    fn know_host(&self, address: &str, fingerprint: Fingerprint) -> Result<(), Trouble> {
        self.files()?;
        self.remembers(address, fingerprint, None);
        Ok(())
    }

    fn connect(&self, order: &ClientOrder) -> Result<Box<dyn Running>, Trouble> {
        self.client_orders.borrow_mut().push(order.clone());
        self.started(&order.address)
    }

    fn start_host(&self, order: &HostOrder) -> Result<Box<dyn Running>, Trouble> {
        self.host_orders.borrow_mut().push(order.clone());
        self.started("")
    }

    fn host(&self) -> Result<Option<Status>, Trouble> {
        Ok(self.host.borrow().clone())
    }

    fn ask_host(&self, ask: &Ask) -> Result<AskId, Trouble> {
        let mut asked = self.asked.borrow_mut();
        asked.push(ask.clone());
        Ok(ask_id(asked.len()))
    }

    fn clients(&self) -> Result<Vec<KnownClient>, Trouble> {
        self.files()?;
        Ok(self.clients.borrow().clone())
    }

    fn let_in(&self, client: &KnownClient) -> Result<(), Trouble> {
        self.forget_client(client.fingerprint)?;
        self.clients.borrow_mut().push(client.clone());
        Ok(())
    }

    fn forget_client(&self, client: Fingerprint) -> Result<(), Trouble> {
        self.files()?;
        let mut clients = self.clients.borrow_mut();
        clients.retain(|known| known.fingerprint != client);
        Ok(())
    }

    fn network_address(&self) -> Option<IpAddr> {
        Some(Ipv4Addr::new(192, 0, 2, 7).into())
    }

    fn another_port(&self, listen: SocketAddr) -> Option<SocketAddr> {
        Some(SocketAddr::new(listen.ip(), OTHER_PORT))
    }

    fn remedy_for_the_firewall(&self) -> Receiver<Option<String>> {
        let (sender, receiver) = mpsc::channel();
        sender.send(self.remedy.borrow().clone()).unwrap();
        receiver
    }

    fn displays(&self) -> Receiver<Result<Displays, Trouble>> {
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(self.displays.borrow().clone())).unwrap();
        receiver
    }

    fn choose_screen(&self) -> Result<Box<dyn Running>, Trouble> {
        self.started(CHOOSING)
    }

    fn at_login(&self) -> Receiver<Result<AtLogin, Trouble>> {
        let (sender, receiver) = mpsc::channel();
        let state = self.files().map(|()| self.at_login.get());
        sender.send(state).unwrap();
        receiver
    }

    fn set_at_login(&self, is_to_start: bool) -> Receiver<Result<AtLogin, Trouble>> {
        if !self.keeps_login.get() {
            self.at_login.update(|state| AtLogin {
                is_on: is_to_start,
                ..state
            });
        }
        self.at_login()
    }

    fn known_versions(&self) -> Option<Known> {
        self.versions.get()
    }

    fn keep_known_versions(&self, known: &Known) -> Result<(), Trouble> {
        self.files()?;
        self.versions.set(Some(*known));
        Ok(())
    }

    fn newest_version(&self) -> Receiver<Newest> {
        let (sender, receiver) = mpsc::channel();
        self.asked_for_versions.borrow_mut().push(sender);
        receiver
    }

    fn check(&self) -> Receiver<Checked> {
        let (sender, receiver) = mpsc::channel();
        *self.checking.borrow_mut() = Some(sender);
        receiver
    }

    fn settings(&self) -> Result<Settings, Trouble> {
        self.files()?;
        Ok(self.settings.borrow().clone())
    }

    fn keep_settings(&self, settings: &Settings) -> Result<(), Trouble> {
        self.files()?;
        *self.settings.borrow_mut() = settings.clone();
        Ok(())
    }

    fn now(&self) -> SystemTime {
        self.now.get()
    }
}
